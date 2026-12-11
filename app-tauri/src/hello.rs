//! Windows Hello : rouvrir un coffre (ou un compte verrouillé) par empreinte,
//! visage ou code PIN de Windows, au lieu du mot de passe maître
//! (`docs/APP.md`, « Windows Hello »). Le pendant de `BiometricPlugin.kt`,
//! derrière le même pont (`web/app/src/biometricBridge.ts`) : l'interface
//! confie un secret (la user key), on le lui rend après le geste.
//!
//! Ce qui est gardé, et où — **rien sur le disque n'ouvre le coffre** :
//!
//! - sur le disque (`hello.json`), par coffre : une paire de clés X25519,
//!   dont la privée est scellée sous une clé tirée d'une **signature** de
//!   Windows Hello (`KeyCredentialManager`, RSA, dans le TPM quand il y en a
//!   un) — que Windows ne donne qu'après le geste ;
//! - dans une clé de registre **volatile** (en mémoire, jetée par Windows à
//!   la fermeture de session) : le secret, scellé vers la clé publique.
//!
//! D'où le mot de passe redemandé après un redémarrage, sans qu'il y ait à
//! s'en remettre à une règle ; et, rouvrant le coffre, il repose le secret
//! sans geste de plus (la clé publique suffit). Au bout de 14 jours sans
//! lui, il est redemandé aussi.

use guivault_crypto as gc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Au-delà, le mot de passe maître est redemandé (comme sous Android).
const MAX_AGE_SECS: u64 = 14 * 24 * 3600;

/// Pourquoi le geste n'a rien rendu.
#[derive(Debug, Clone, PartialEq)]
// Certaines raisons ne viennent que de Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Fail {
    /// On a refermé l'invite.
    Cancel,
    /// Trop d'essais : Windows Hello est bloqué.
    Lockout,
    /// Le mot de passe d'abord : `reboot` ou `age`.
    Password(&'static str),
    /// Windows Hello a été réinitialisé : la clé n'est plus la même.
    Invalidated,
    /// Pas activé pour ce coffre.
    Unknown,
    Error(String),
}

impl Fail {
    fn reason(&self) -> &'static str {
        match self {
            Fail::Cancel => "cancel",
            Fail::Lockout => "lockout",
            Fail::Password(_) => "password",
            Fail::Invalidated => "invalidated",
            Fail::Unknown => "none",
            Fail::Error(_) => "error",
        }
    }
}

impl From<gc::CryptoError> for Fail {
    fn from(e: gc::CryptoError) -> Self {
        Fail::Error(e.to_string())
    }
}

/// Ce que l'interface attend d'une invite (`BiometricOutcome`).
#[derive(Serialize)]
pub struct Outcome {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

impl Outcome {
    fn of(r: Result<Option<String>, Fail>) -> Self {
        match r {
            Ok(secret) => Outcome {
                ok: true,
                secret,
                reason: None,
                message: None,
            },
            Err(e) => Outcome {
                ok: false,
                secret: None,
                reason: Some(e.reason()),
                message: match e {
                    Fail::Password(why) => Some(why.to_string()),
                    Fail::Error(m) => Some(m),
                    _ => None,
                },
            },
        }
    }
}

#[derive(Serialize)]
pub struct State {
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<&'static str>,
}

/// Le geste : la signature d'un défi, toujours la même pour le même défi.
trait Gesture {
    /// `create` : crée la clé de Windows Hello si elle n'existe pas encore.
    fn sign(&self, challenge: &[u8], create: bool) -> Result<Zeroizing<Vec<u8>>, Fail>;
    /// Plus aucun coffre ne s'en sert.
    fn forget(&self);
}

/// Ce qui ne doit pas survivre à la session Windows.
trait Session {
    fn read(&self, id: &str) -> Option<Vec<u8>>;
    fn write(&self, id: &str, value: &[u8]) -> Result<(), String>;
    fn remove(&self, id: &str);
}

/// La paire de clés d'un coffre, telle qu'elle est sur le disque.
#[derive(Serialize, Deserialize)]
struct Entry {
    #[serde(with = "b64")]
    challenge: Vec<u8>,
    #[serde(with = "b64")]
    public: Vec<u8>,
    /// Scellée sous la clé tirée de la signature du défi.
    #[serde(with = "b64")]
    private: Vec<u8>,
}

mod b64 {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        STANDARD
            .decode(String::deserialize(d)?)
            .map_err(serde::de::Error::custom)
    }
}

struct Hello<'a> {
    file: PathBuf,
    gesture: &'a dyn Gesture,
    session: &'a dyn Session,
    now: u64,
}

/// La clé qui scelle la clé privée d'un coffre : HKDF-SHA256 de la signature.
fn wrapping_key(signature: &[u8], challenge: &[u8]) -> gc::SymmetricKey {
    let mut k = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<sha2::Sha256>::new(Some(challenge), signature)
        .expand(b"guivault/v1/hello-key", k.as_mut())
        .expect("32 octets : une longueur valide pour HKDF");
    gc::SymmetricKey::from_bytes(*k)
}

fn aad(id: &str) -> Vec<u8> {
    [b"guivault/v1/hello-private\0", id.as_bytes()].concat()
}

impl Hello<'_> {
    fn load(&self) -> BTreeMap<String, Entry> {
        std::fs::read(&self.file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn store(&self, entries: &BTreeMap<String, Entry>) -> Result<(), Fail> {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.file.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(entries)?)?;
            std::fs::rename(&tmp, &self.file)
        };
        write().map_err(|e| Fail::Error(e.to_string()))
    }

    /// Le secret scellé de cette session Windows, ou pourquoi le mot de passe
    /// est demandé d'abord.
    fn sealed(&self, id: &str) -> Result<Vec<u8>, &'static str> {
        let value = self.session.read(id).ok_or("reboot")?;
        let (at, sealed) = value.split_first_chunk::<8>().ok_or("reboot")?;
        if self.now.saturating_sub(u64::from_be_bytes(*at)) > MAX_AGE_SECS {
            return Err("age");
        }
        Ok(sealed.to_vec())
    }

    /// Repose le secret pour cette session Windows : la clé publique suffit.
    fn arm(&self, id: &str, public: &[u8], secret: &[u8]) -> Result<(), Fail> {
        let public = gc::PublicKey::try_from(public).map_err(|_| Fail::Invalidated)?;
        let mut value = self.now.to_be_bytes().to_vec();
        value.extend_from_slice(&gc::seal_for(&public, secret)?);
        self.session.write(id, &value).map_err(Fail::Error)
    }

    fn state(&self, id: &str) -> State {
        let enabled = self.load().contains_key(id);
        State {
            enabled,
            password: if enabled { self.sealed(id).err() } else { None },
        }
    }

    fn enable(&self, id: &str, secret: &[u8]) -> Result<(), Fail> {
        let challenge = gc::random_bytes(32);
        let signature = self.gesture.sign(&challenge, true)?;
        let keys = gc::KeyPair::generate();
        let entry = Entry {
            private: gc::seal(
                &wrapping_key(&signature, &challenge),
                Zeroizing::new(keys.private.to_bytes()).as_slice(),
                &aad(id),
            )?,
            public: keys.public.as_bytes().to_vec(),
            challenge,
        };
        self.arm(id, &entry.public, secret)?;
        let mut entries = self.load();
        entries.insert(id.to_string(), entry);
        self.store(&entries)
    }

    /// Le mot de passe maître vient d'ouvrir ce coffre.
    fn touch(&self, id: &str, secret: &[u8]) -> Result<(), Fail> {
        match self.load().get(id) {
            Some(e) => self.arm(id, &e.public, secret),
            None => Ok(()),
        }
    }

    fn unlock(&self, id: &str) -> Result<Zeroizing<Vec<u8>>, Fail> {
        let entries = self.load();
        let entry = entries.get(id).ok_or(Fail::Unknown)?;
        let sealed = self.sealed(id).map_err(Fail::Password)?;
        let opened = self.gesture.sign(&entry.challenge, false).and_then(|signature| {
            // Une autre signature : Windows Hello a été réinitialisé.
            let private = gc::open(&wrapping_key(&signature, &entry.challenge), &entry.private, &aad(id))
                .map(Zeroizing::new)
                .map_err(|_| Fail::Invalidated)?;
            let private = gc::PrivateKey::from_slice(&private).map_err(|_| Fail::Invalidated)?;
            gc::unseal(&private, &sealed)
                .map(Zeroizing::new)
                .map_err(|_| Fail::Invalidated)
        });
        if opened.as_ref().err() == Some(&Fail::Invalidated) {
            self.disable(id)?;
        }
        opened
    }

    fn disable(&self, id: &str) -> Result<(), Fail> {
        self.session.remove(id);
        let mut entries = self.load();
        if entries.remove(id).is_some() {
            self.store(&entries)?;
            if entries.is_empty() {
                self.gesture.forget();
            }
        }
        Ok(())
    }
}

// ─── Commandes ──────────────────────────────────────────────────────────────

/// Une invite à la fois.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

async fn with<T: Send + 'static>(
    app: tauri::AppHandle,
    f: impl FnOnce(&Hello) -> Result<T, Fail> + Send + 'static,
) -> Result<T, Fail> {
    use tauri::Manager;
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| Fail::Error(e.to_string()))?;
    tauri::async_runtime::spawn_blocking(move || {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (gesture, session) = system().ok_or_else(|| Fail::Error("Windows Hello n'existe pas ici.".into()))?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        f(&Hello {
            file: dir.join("hello.json"),
            gesture: &*gesture,
            session: &*session,
            now: now.as_secs(),
        })
    })
    .await
    .map_err(|e| Fail::Error(e.to_string()))?
}

fn decode(secret: String) -> Result<Zeroizing<Vec<u8>>, Fail> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let secret = Zeroizing::new(secret);
    STANDARD
        .decode(secret.as_bytes())
        .map(Zeroizing::new)
        .map_err(|e| Fail::Error(e.to_string()))
}

/// `null` : pas de Windows Hello ici (autre système). Sinon `ready`, ou
/// `not-enrolled` (rien de configuré dans les paramètres de Windows).
#[tauri::command]
pub async fn hello_status() -> Option<&'static str> {
    tauri::async_runtime::spawn_blocking(status).await.unwrap_or(None)
}

#[tauri::command]
pub async fn hello_state(app: tauri::AppHandle, id: String) -> State {
    with(app, move |h| Ok(h.state(&id))).await.unwrap_or(State {
        enabled: false,
        password: None,
    })
}

#[tauri::command]
pub async fn hello_enable(app: tauri::AppHandle, id: String, secret: String) -> Outcome {
    let r = match decode(secret) {
        Ok(secret) => with(app, move |h| h.enable(&id, &secret)).await,
        Err(e) => Err(e),
    };
    Outcome::of(r.map(|()| None))
}

#[tauri::command]
pub async fn hello_unlock(app: tauri::AppHandle, id: String) -> Outcome {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let r = with(app, move |h| h.unlock(&id)).await;
    Outcome::of(r.map(|secret| Some(STANDARD.encode(secret.as_slice()))))
}

#[tauri::command]
pub async fn hello_touch(app: tauri::AppHandle, id: String, secret: String) -> Outcome {
    let r = match decode(secret) {
        Ok(secret) => with(app, move |h| h.touch(&id, &secret)).await,
        Err(e) => Err(e),
    };
    Outcome::of(r.map(|()| None))
}

#[tauri::command]
pub async fn hello_disable(app: tauri::AppHandle, id: String) -> Outcome {
    Outcome::of(with(app, move |h| h.disable(&id)).await.map(|()| None))
}

// ─── Le système ─────────────────────────────────────────────────────────────

type System = (Box<dyn Gesture>, Box<dyn Session>);

fn system() -> Option<System> {
    #[cfg(debug_assertions)]
    if let Some(s) = fake::system() {
        return Some(s);
    }
    #[cfg(windows)]
    return Some((Box::new(win::KeyCredentials), Box::new(win::VolatileKey(win::KEY))));
    #[cfg(not(windows))]
    None
}

fn status() -> Option<&'static str> {
    #[cfg(debug_assertions)]
    if fake::system().is_some() {
        return Some("ready");
    }
    #[cfg(windows)]
    return Some(if win::supported() { "ready" } else { "not-enrolled" });
    #[cfg(not(windows))]
    None
}

/// Un faux Windows Hello, pour les tests de bout en bout : seulement dans un
/// binaire de développement, et si `GUIVAULT_FAKE_HELLO` nomme un fichier. Ce
/// qu'il contient dit ce qui se passe : `cancel` (invite refermée), `reboot`
/// (session Windows neuve), `reset` (Windows Hello réinitialisé), sinon le
/// geste réussit.
#[cfg(debug_assertions)]
mod fake {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    static VALUES: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);

    struct Fake(String);

    pub fn system() -> Option<System> {
        let file = std::env::var_os("GUIVAULT_FAKE_HELLO")?;
        let says = std::fs::read_to_string(file).unwrap_or_default().trim().to_string();
        Some((Box::new(Fake(says.clone())), Box::new(Fake(says))))
    }

    impl Gesture for Fake {
        fn sign(&self, challenge: &[u8], _create: bool) -> Result<Zeroizing<Vec<u8>>, Fail> {
            if self.0 == "cancel" {
                return Err(Fail::Cancel);
            }
            Ok(Zeroizing::new(
                gc::token_hash(&[challenge, (self.0 == "reset").to_string().as_bytes()].concat()).to_vec(),
            ))
        }

        fn forget(&self) {}
    }

    impl Session for Fake {
        fn read(&self, id: &str) -> Option<Vec<u8>> {
            let values = VALUES.lock().unwrap_or_else(|e| e.into_inner());
            values.as_ref()?.get(id).filter(|_| self.0 != "reboot").cloned()
        }

        fn write(&self, id: &str, value: &[u8]) -> Result<(), String> {
            let mut values = VALUES.lock().unwrap_or_else(|e| e.into_inner());
            values.get_or_insert_default().insert(id.into(), value.to_vec());
            Ok(())
        }

        fn remove(&self, id: &str) {
            let mut values = VALUES.lock().unwrap_or_else(|e| e.into_inner());
            values.get_or_insert_default().remove(id);
        }
    }
}

#[cfg(windows)]
mod win {
    use super::{Fail, Gesture, Session};
    use windows::Security::Credentials::{
        KeyCredential, KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus,
    };
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::core::{Array, HSTRING};
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_BINARY, REG_OPTION_VOLATILE, RegCloseKey, RegCreateKeyExW,
        RegDeleteValueW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow};
    use zeroize::Zeroizing;

    /// Le nom de la clé de Windows Hello, propre à l'utilisateur.
    const NAME: &str = "dev.guivault.client";

    /// Directement sous `Software`, qui existe : un parent que nous créerions
    /// serait volatile lui aussi, et l'installeur ne pourrait rien y garder.
    pub const KEY: &str = "Software\\dev.guivault.client.session";

    impl From<windows::core::Error> for Fail {
        fn from(e: windows::core::Error) -> Self {
            Fail::Error(e.message())
        }
    }

    /// Windows Hello est configuré (au moins un code PIN).
    pub fn supported() -> bool {
        KeyCredentialManager::IsSupportedAsync()
            .and_then(|op| op.join())
            .unwrap_or(false)
    }

    fn check(status: KeyCredentialStatus) -> Result<(), Fail> {
        match status {
            KeyCredentialStatus::Success => Ok(()),
            KeyCredentialStatus::UserCanceled | KeyCredentialStatus::UserPrefersPassword => Err(Fail::Cancel),
            KeyCredentialStatus::SecurityDeviceLocked => Err(Fail::Lockout),
            KeyCredentialStatus::NotFound => Err(Fail::Invalidated),
            other => Err(Fail::Error(format!("Windows Hello : erreur {}", other.0))),
        }
    }

    fn credential(create: bool) -> Result<KeyCredential, Fail> {
        let name = HSTRING::from(NAME);
        let found = KeyCredentialManager::OpenAsync(&name)?.join()?;
        if found.Status()? == KeyCredentialStatus::NotFound && create {
            let made =
                KeyCredentialManager::RequestCreateAsync(&name, KeyCredentialCreationOption::FailIfExists)?.join()?;
            check(made.Status()?)?;
            return Ok(made.Credential()?);
        }
        check(found.Status()?)?;
        Ok(found.Credential()?)
    }

    /// L'invite est une fenêtre du système : lancée par une application de
    /// bureau, elle s'ouvre parfois derrière. On l'amène devant, le temps
    /// qu'elle paraisse.
    fn bring_prompt_forward() {
        std::thread::spawn(|| {
            let class: Vec<u16> = "Credential Dialog Xaml Host\0".encode_utf16().collect();
            for _ in 0..30 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                // SAFETY: chaîne terminée par un zéro, vivante pendant l'appel.
                let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
                if !hwnd.is_null() {
                    // SAFETY: une fenêtre qui aurait disparu entre-temps ne
                    // fait qu'échouer.
                    unsafe { SetForegroundWindow(hwnd) };
                    return;
                }
            }
        });
    }

    pub struct KeyCredentials;

    impl Gesture for KeyCredentials {
        fn sign(&self, challenge: &[u8], create: bool) -> Result<Zeroizing<Vec<u8>>, Fail> {
            bring_prompt_forward();
            let credential = credential(create)?;
            let data = CryptographicBuffer::CreateFromByteArray(challenge)?;
            let signed = credential.RequestSignAsync(&data)?.join()?;
            check(signed.Status()?)?;
            let mut out = Array::<u8>::new();
            CryptographicBuffer::CopyToByteArray(&signed.Result()?, &mut out)?;
            Ok(Zeroizing::new(out.to_vec()))
        }

        fn forget(&self) {
            let _ = KeyCredentialManager::DeleteAsync(&HSTRING::from(NAME)).and_then(|op| op.join());
        }
    }

    /// Une clé de registre de l'utilisateur, en mémoire seulement : elle
    /// disparaît avec la session Windows.
    pub struct VolatileKey(pub &'static str);

    struct Open(HKEY);

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: ouverte par `VolatileKey::open`, fermée une fois.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    impl VolatileKey {
        fn open(&self) -> Option<Open> {
            let mut key: HKEY = std::ptr::null_mut();
            // SAFETY: chaîne terminée par un zéro, pointeurs valides ou nuls
            // là où l'API l'admet.
            let r = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    wide(self.0).as_ptr(),
                    0,
                    std::ptr::null(),
                    REG_OPTION_VOLATILE,
                    KEY_READ | KEY_WRITE,
                    std::ptr::null(),
                    &mut key,
                    std::ptr::null_mut(),
                )
            };
            (r == ERROR_SUCCESS).then_some(Open(key))
        }
    }

    impl Session for VolatileKey {
        fn read(&self, id: &str) -> Option<Vec<u8>> {
            let key = self.open()?;
            let name = wide(id);
            let (mut kind, mut len) = (0u32, 0u32);
            // SAFETY: première lecture, sans tampon : la taille seulement.
            let r = unsafe {
                RegQueryValueExW(
                    key.0,
                    name.as_ptr(),
                    std::ptr::null(),
                    &mut kind,
                    std::ptr::null_mut(),
                    &mut len,
                )
            };
            if r != ERROR_SUCCESS || kind != REG_BINARY {
                return None;
            }
            let mut out = vec![0u8; len as usize];
            // SAFETY: le tampon a la taille annoncée dans `len`.
            let r = unsafe {
                RegQueryValueExW(
                    key.0,
                    name.as_ptr(),
                    std::ptr::null(),
                    &mut kind,
                    out.as_mut_ptr(),
                    &mut len,
                )
            };
            if r != ERROR_SUCCESS {
                return None;
            }
            out.truncate(len as usize);
            Some(out)
        }

        fn write(&self, id: &str, value: &[u8]) -> Result<(), String> {
            let key = self.open().ok_or("clé de registre inaccessible")?;
            // SAFETY: tampon et taille concordent.
            let r = unsafe {
                RegSetValueExW(
                    key.0,
                    wide(id).as_ptr(),
                    0,
                    REG_BINARY,
                    value.as_ptr(),
                    value.len() as u32,
                )
            };
            if r == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("registre : erreur {r}"))
            }
        }

        fn remove(&self, id: &str) {
            if let Some(key) = self.open() {
                // SAFETY: chaîne terminée par un zéro ; absente, rien.
                unsafe { RegDeleteValueW(key.0, wide(id).as_ptr()) };
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// La vraie API répond (les runners n'ont pas de Windows Hello :
        /// `not-enrolled`, sans planter ni ouvrir d'invite).
        #[test]
        fn windows_answers() {
            assert!(super::super::status().is_some());
        }

        /// Le vrai registre, sous une clé à part.
        #[test]
        fn the_volatile_key_keeps_values() {
            let k = VolatileKey("Software\\dev.guivault.client.test");
            let id = "local:C:\\Coffres\\é.guivault";
            k.remove(id);
            assert_eq!(k.read(id), None);
            k.write(id, &[1, 2, 3]).unwrap();
            k.write(id, &[4, 5]).unwrap();
            assert_eq!(k.read(id), Some(vec![4, 5]));
            k.remove(id);
            assert_eq!(k.read(id), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    /// Windows Hello et une session Windows, en mémoire.
    #[derive(Default)]
    struct Pc {
        fail: RefCell<Option<Fail>>,
        /// Change quand Windows Hello est réinitialisé.
        generation: Cell<u8>,
        prompts: Cell<u32>,
        forgotten: Cell<bool>,
        values: RefCell<HashMap<String, Vec<u8>>>,
    }

    impl Gesture for Pc {
        fn sign(&self, challenge: &[u8], _create: bool) -> Result<Zeroizing<Vec<u8>>, Fail> {
            self.prompts.set(self.prompts.get() + 1);
            match &*self.fail.borrow() {
                Some(f) => Err(f.clone()),
                None => Ok(Zeroizing::new(
                    gc::token_hash(&[challenge, &[self.generation.get()]].concat()).to_vec(),
                )),
            }
        }

        fn forget(&self) {
            self.forgotten.set(true);
        }
    }

    impl Session for Pc {
        fn read(&self, id: &str) -> Option<Vec<u8>> {
            self.values.borrow().get(id).cloned()
        }

        fn write(&self, id: &str, value: &[u8]) -> Result<(), String> {
            self.values.borrow_mut().insert(id.into(), value.into());
            Ok(())
        }

        fn remove(&self, id: &str) {
            self.values.borrow_mut().remove(id);
        }
    }

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let name: String = gc::random_bytes(8).iter().map(|b| format!("{b:02x}")).collect();
            Dir(std::env::temp_dir().join(format!("guivault-hello-{name}")))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn hello<'a>(dir: &Dir, pc: &'a Pc, now: u64) -> Hello<'a> {
        Hello {
            file: dir.0.join("hello.json"),
            gesture: pc,
            session: pc,
            now,
        }
    }

    const SECRET: &[u8] = b"la user key";

    #[test]
    fn the_gesture_gives_the_secret_back() {
        let (dir, pc) = (Dir::new(), Pc::default());
        let h = hello(&dir, &pc, 1000);
        assert!(!h.state("a").enabled);
        assert_eq!(h.unlock("a").unwrap_err(), Fail::Unknown);
        h.enable("a", SECRET).unwrap();
        assert!(h.state("a").enabled && h.state("a").password.is_none());
        assert_eq!(h.unlock("a").unwrap().as_slice(), SECRET);
        // Un autre coffre n'en profite pas.
        assert_eq!(h.unlock("b").unwrap_err(), Fail::Unknown);
    }

    #[test]
    fn a_refused_gesture_gives_nothing_and_forgets_nothing() {
        let (dir, pc) = (Dir::new(), Pc::default());
        let h = hello(&dir, &pc, 1000);
        pc.fail.replace(Some(Fail::Cancel));
        assert_eq!(h.enable("a", SECRET).unwrap_err(), Fail::Cancel);
        assert!(!h.state("a").enabled);
        pc.fail.replace(None);
        h.enable("a", SECRET).unwrap();
        for f in [Fail::Cancel, Fail::Lockout, Fail::Error("x".into())] {
            pc.fail.replace(Some(f.clone()));
            assert_eq!(h.unlock("a").unwrap_err(), f);
        }
        pc.fail.replace(None);
        assert_eq!(h.unlock("a").unwrap().as_slice(), SECRET);
    }

    #[test]
    fn a_new_windows_session_asks_for_the_password_which_rearms_without_a_gesture() {
        let (dir, pc) = (Dir::new(), Pc::default());
        let h = hello(&dir, &pc, 1000);
        h.enable("a", SECRET).unwrap();
        pc.values.borrow_mut().clear();
        assert_eq!(h.state("a").password, Some("reboot"));
        let prompts = pc.prompts.get();
        assert_eq!(h.unlock("a").unwrap_err(), Fail::Password("reboot"));
        // Le mot de passe vient d'ouvrir le coffre : sans invite de plus.
        h.touch("a", b"la user key, encore").unwrap();
        assert_eq!(pc.prompts.get(), prompts);
        assert_eq!(h.unlock("a").unwrap().as_slice(), b"la user key, encore");
        // Pas activé pour cet autre coffre : rien n'est gardé.
        h.touch("b", SECRET).unwrap();
        assert!(pc.values.borrow().get("b").is_none());
    }

    #[test]
    fn the_password_is_asked_again_after_fourteen_days() {
        let (dir, pc) = (Dir::new(), Pc::default());
        hello(&dir, &pc, 1000).enable("a", SECRET).unwrap();
        assert!(hello(&dir, &pc, 1000 + MAX_AGE_SECS).unlock("a").is_ok());
        let late = hello(&dir, &pc, 1001 + MAX_AGE_SECS);
        assert_eq!(late.unlock("a").unwrap_err(), Fail::Password("age"));
        late.touch("a", SECRET).unwrap();
        assert!(late.unlock("a").is_ok());
    }

    #[test]
    fn a_reset_windows_hello_forgets_the_vault() {
        let (dir, pc) = (Dir::new(), Pc::default());
        let h = hello(&dir, &pc, 1000);
        h.enable("a", SECRET).unwrap();
        pc.generation.set(1);
        assert_eq!(h.unlock("a").unwrap_err(), Fail::Invalidated);
        assert!(!h.state("a").enabled);
        assert!(pc.values.borrow().is_empty());
    }

    #[test]
    fn disabling_leaves_nothing() {
        let (dir, pc) = (Dir::new(), Pc::default());
        let h = hello(&dir, &pc, 1000);
        h.enable("a", SECRET).unwrap();
        h.enable("b", SECRET).unwrap();
        h.disable("a").unwrap();
        assert!(!h.state("a").enabled && h.state("b").enabled && !pc.forgotten.get());
        h.disable("b").unwrap();
        assert!(pc.forgotten.get() && pc.values.borrow().is_empty());
    }

    /// Ce qu'un disque volé donnerait : rien qui ouvre, même avec la clé de
    /// Windows Hello.
    #[test]
    fn the_disk_alone_never_opens_anything() {
        let (dir, pc) = (Dir::new(), Pc::default());
        let h = hello(&dir, &pc, 1000);
        h.enable("a", SECRET).unwrap();
        let disk = std::fs::read(dir.0.join("hello.json")).unwrap();
        let entry = &h.load()["a"];
        let signature = pc.sign(&entry.challenge, false).unwrap();
        let private = gc::open(&wrapping_key(&signature, &entry.challenge), &entry.private, &aad("a")).unwrap();
        for leaked in [disk, private] {
            assert!(!leaked.windows(SECRET.len()).any(|w| w == SECRET));
        }
        // Et la paire de clés d'un coffre ne se pose pas sur un autre.
        assert!(gc::open(&wrapping_key(&signature, &entry.challenge), &entry.private, &aad("b")).is_err());
    }
}
