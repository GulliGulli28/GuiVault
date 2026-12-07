//! Primitives cryptographiques de GuiVault, partagées entre le serveur et les
//! clients (Guiterm en premier). Tout ce qui touche à un secret en clair vit
//! ici et s'exécute **côté client** ; le serveur n'utilise de ce crate que
//! [`hash_auth_key`]/[`verify_auth_key`], [`token_hash`] et [`random_bytes`].
//!
//! # Hiérarchie de clés (zero-knowledge)
//!
//! ```text
//! mot de passe maître ─Argon2id(sel utilisateur)─▶ master key (32 o)
//!                                                     │
//!                        ┌── HKDF("guivault/v1/enc") ─┴─ HKDF("guivault/v1/auth") ──┐
//!                        ▼                                                          ▼
//!                  stretched key                                              auth key ──▶ envoyée au
//!                        │ enveloppe (XChaCha20-Poly1305)                                serveur, qui la
//!                        ▼                                                                re-hache (Argon2id)
//!                  user key (32 o, aléatoire)                                             avant stockage
//!                        │ enveloppe
//!                        ▼
//!                clé privée X25519  ◀── déscelle ── vault key (32 o, aléatoire, une par vault)
//!                                                      │ enveloppe, AAD = vault_id‖item_id‖type
//!                                                      ▼
//!                                                   items (hôtes, clés SSH, mots de passe…)
//! ```
//!
//! - Changer le mot de passe maître ne ré-enveloppe que la *user key*.
//! - Partager un vault = envelopper sa *vault key* pour la clé publique X25519
//!   du destinataire ([`wrap_vault_key`]) — le serveur ne transporte que des
//!   enveloppes. Elles sont **authentifiées** (format 2) : le destinataire
//!   sait quelle clé les a produites, et le serveur ne peut pas en fabriquer
//!   une au nom d'un membre.
//! - La clé d'authentification est dérivée par HKDF *à côté* de la clé de
//!   chiffrement, jamais à partir d'elle : la connaître ne donne rien sur les
//!   données.
//!
//! # Formats binaires
//!
//! Toutes les enveloppes commencent par un octet de version (`0x01`) pour
//! pouvoir changer d'algorithme sans casser les blobs existants.
//!
//! - Enveloppe symétrique : `0x01 ‖ nonce(24) ‖ ciphertext‖tag(16)`.
//! - Boîte scellée : `0x01 ‖ éphémère_pk(32) ‖ ciphertext‖tag(16)`.
//! - Enveloppe de vault key authentifiée : `0x02 ‖ expéditeur_pk(32) ‖
//!   enveloppe symétrique` ([`wrap_vault_key`]) ; le format 1 (boîte scellée)
//!   reste lisible. Même format sous un autre contexte pour l'accès
//!   d'urgence ([`wrap_emergency_key`]).
//! - Lien de partage : enveloppe symétrique sous une clé tirée du secret du
//!   lien et du mot de passe facultatif ([`send_keys`]).
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use curve25519_dalek::montgomery::MontgomeryPoint;
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop};

pub use crypto_box::{PublicKey, SecretKey as PrivateKey};

pub mod attachment;
pub use attachment::{
    ATTACHMENT_CHUNK, ATTACHMENT_CHUNK_OVERHEAD, attachment_chunk_count, attachment_sealed_size, open_attachment,
    open_attachment_chunk, seal_attachment, seal_attachment_chunk,
};
pub mod key_file;
pub use key_file::{generate_key_file, key_file_key};
pub mod manifest;
pub use manifest::{
    MANIFEST_ID, MANIFEST_TYPE, Manifest, ManifestProblem, Verified, item_digest, open_manifest, seal_manifest,
    verify_manifest, verify_manifest_digests,
};

pub const KEY_LEN: usize = 32;
pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 24;
pub const TAG_LEN: usize = 16;
const FORMAT_V1: u8 = 0x01;

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("paramètres Argon2 invalides : {0}")]
    KdfParams(String),
    #[error("dérivation de clé impossible")]
    Kdf,
    #[error("enveloppe illisible (format ou version inconnus)")]
    Format,
    #[error("déchiffrement refusé : clé ou données incorrectes")]
    Decrypt,
    #[error("chiffrement impossible")]
    Encrypt,
    #[error("hash de mot de passe invalide")]
    PasswordHash,
    #[error("fichier clé illisible : {0}")]
    KeyFile(String),
}

// ─── Aléa ────────────────────────────────────────────────────────────────────

/// `n` octets depuis le CSPRNG de l'OS.
pub fn random_bytes(n: usize) -> Vec<u8> {
    use chacha20poly1305::aead::rand_core::RngCore;
    let mut b = vec![0u8; n];
    OsRng.fill_bytes(&mut b);
    b
}

pub fn random_salt() -> [u8; SALT_LEN] {
    let mut s = [0u8; SALT_LEN];
    s.copy_from_slice(&random_bytes(SALT_LEN));
    s
}

// ─── Clés symétriques ────────────────────────────────────────────────────────

/// Une clé de 32 octets effacée à la destruction.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SymmetricKey([u8; KEY_LEN]);

impl SymmetricKey {
    pub fn random() -> Self {
        let mut k = [0u8; KEY_LEN];
        k.copy_from_slice(&random_bytes(KEY_LEN));
        Self(k)
    }

    pub fn from_bytes(b: [u8; KEY_LEN]) -> Self {
        Self(b)
    }

    pub fn from_slice(b: &[u8]) -> Result<Self, CryptoError> {
        let arr: [u8; KEY_LEN] = b.try_into().map_err(|_| CryptoError::Format)?;
        Ok(Self(arr))
    }

    /// Accès brut — réservé à l'enveloppage d'une clé dans une autre.
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl std::fmt::Debug for SymmetricKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SymmetricKey(…)")
    }
}

/// Chiffre `plaintext` sous `key` en liant `aad` (non chiffré, mais
/// authentifié : un blob déplacé dans un autre contexte ne s'ouvre plus).
pub fn seal(key: &SymmetricKey, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&key.0));
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ct = cipher
        .encrypt(&nonce, Payload { msg: plaintext, aad })
        .map_err(|_| CryptoError::Encrypt)?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + ct.len());
    out.push(FORMAT_V1);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Inverse de [`seal`]. Le déchiffrement échoue sans distinguer « mauvaise
/// clé », « mauvais AAD » et « données altérées » — c'est voulu.
pub fn open(key: &SymmetricKey, blob: &[u8], aad: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let (&version, rest) = blob.split_first().ok_or(CryptoError::Format)?;
    if version != FORMAT_V1 || rest.len() < NONCE_LEN + TAG_LEN {
        return Err(CryptoError::Format);
    }
    let (nonce, ct) = rest.split_at(NONCE_LEN);
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&key.0));
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad })
        .map_err(|_| CryptoError::Decrypt)
}

// ─── Dérivation depuis le mot de passe maître ───────────────────────────────

/// Paramètres Argon2id, stockés côté serveur et renvoyés au client avant la
/// connexion (« prelogin ») pour qu'un même compte se dérive à l'identique
/// depuis n'importe quelle machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for KdfParams {
    /// ~64 MiB, 3 passes : quelques centaines de ms sur un poste de travail,
    /// très coûteux en force brute hors ligne. Mêmes valeurs que le coffre
    /// local de Guiterm.
    fn default() -> Self {
        Self {
            m_cost: 65536,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

impl KdfParams {
    /// Bornes acceptées des deux côtés. Le serveur refuse un client qui
    /// demanderait des paramètres trop faibles (compte cassable) ou absurdes ;
    /// le client refuse de dériver hors de ces bornes ([`MasterKey::derive`]),
    /// parce que c'est le serveur qui lui dicte les paramètres au prelogin :
    /// un serveur compromis qui répondrait `m_cost = 8, t_cost = 1`
    /// obtiendrait une clé d'auth assez bon marché pour casser le mot de passe
    /// maître hors ligne. Le plancher est le minimum de l'OWASP pour Argon2id
    /// (19 MiB, 2 passes) ; le plafond évite qu'on fige le client.
    pub fn is_sane(&self) -> bool {
        (19_456..=1_048_576).contains(&self.m_cost) && (2..=10).contains(&self.t_cost) && (1..=8).contains(&self.p_cost)
    }

    /// Moins coûteux à attaquer que `pinned` : moins de mémoire ou moins de
    /// passes. Un client retient les paramètres de sa dernière connexion
    /// réussie (le déverrouillage de la user key prouve qu'ils sont les
    /// vrais) et refuse qu'un prelogin les fasse baisser — le plancher de
    /// [`is_sane`](Self::is_sane) laisse sinon passer un compte de 64 MiB/3
    /// à 19 MiB/2. Aucun client ne choisit de paramètres plus faibles que
    /// ceux d'avant (création et changement de mot de passe prennent
    /// [`KdfParams::default`]), donc une baisse vient du serveur. `p_cost`
    /// n'entre pas en compte : il répartit le travail sans le réduire.
    pub fn weaker_than(&self, pinned: &KdfParams) -> bool {
        self.m_cost < pinned.m_cost || self.t_cost < pinned.t_cost
    }

    fn argon(&self) -> Result<Argon2<'static>, CryptoError> {
        let p = Params::new(self.m_cost, self.t_cost, self.p_cost, Some(KEY_LEN))
            .map_err(|e| CryptoError::KdfParams(e.to_string()))?;
        Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, p))
    }
}

/// Le contexte HKDF de la clé qui ouvre la *user key* d'un coffre à fichier
/// clé.
const KEY_FILE_CONTEXT: &[u8] = b"guivault/v1/enc+key-file";

/// La clé maître : jamais utilisée directement, seulement via ses deux
/// sous-clés HKDF.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct MasterKey([u8; KEY_LEN]);

impl MasterKey {
    /// Refuse des paramètres hors de [`KdfParams::is_sane`] avant tout calcul :
    /// rien n'est dérivé, donc rien n'est envoyé au serveur.
    pub fn derive(password: &str, salt: &[u8], params: KdfParams) -> Result<Self, CryptoError> {
        if !params.is_sane() {
            return Err(CryptoError::KdfParams(format!(
                "m_cost={}, t_cost={}, p_cost={} hors des bornes acceptées (serveur compromis ou mal configuré ?)",
                params.m_cost, params.t_cost, params.p_cost
            )));
        }
        let argon = params.argon()?;
        let mut key = [0u8; KEY_LEN];
        argon
            .hash_password_into(password.as_bytes(), salt, &mut key)
            .map_err(|_| CryptoError::Kdf)?;
        Ok(Self(key))
    }

    fn expand(&self, info: &[u8]) -> [u8; KEY_LEN] {
        let hk = Hkdf::<Sha256>::new(None, &self.0);
        let mut out = [0u8; KEY_LEN];
        hk.expand(info, &mut out)
            .expect("32 octets est une longueur HKDF valide");
        out
    }

    /// Clé qui enveloppe la *user key*. Ne quitte jamais le client.
    pub fn stretched_key(&self) -> SymmetricKey {
        SymmetricKey(self.expand(b"guivault/v1/enc"))
    }

    /// Celle d'un coffre local à fichier clé (`key_file`) : la clé maître et
    /// les 32 octets du fichier, ensemble — l'un sans l'autre n'ouvre rien.
    pub fn stretched_key_with_key_file(&self, key_file: &[u8; KEY_LEN]) -> SymmetricKey {
        let mut ikm = [0u8; 2 * KEY_LEN];
        ikm[..KEY_LEN].copy_from_slice(&self.0);
        ikm[KEY_LEN..].copy_from_slice(key_file);
        let hk = Hkdf::<Sha256>::new(None, &ikm);
        ikm.zeroize();
        let mut out = [0u8; KEY_LEN];
        hk.expand(KEY_FILE_CONTEXT, &mut out)
            .expect("32 octets est une longueur HKDF valide");
        SymmetricKey(out)
    }

    /// `stretched_key`, ou celle à fichier clé s'il y en a un.
    pub fn stretched_key_for(&self, key_file: Option<&[u8; KEY_LEN]>) -> SymmetricKey {
        match key_file {
            Some(k) => self.stretched_key_with_key_file(k),
            None => self.stretched_key(),
        }
    }

    /// Preuve de possession envoyée au serveur à la place du mot de passe.
    pub fn auth_key(&self) -> AuthKey {
        AuthKey(self.expand(b"guivault/v1/auth"))
    }
}

/// 32 octets présentés au serveur comme « mot de passe ». Le serveur les
/// re-hache avec Argon2id avant stockage ([`hash_auth_key`]) : une fuite de la
/// base ne permet ni de se connecter ni de retrouver la clé maître.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct AuthKey([u8; KEY_LEN]);

impl AuthKey {
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    pub fn from_slice(b: &[u8]) -> Result<Self, CryptoError> {
        let arr: [u8; KEY_LEN] = b.try_into().map_err(|_| CryptoError::Format)?;
        Ok(Self(arr))
    }
}

// ─── Côté serveur : hachage de la clé d'auth et des jetons ──────────────────

/// Paramètres Argon2id côté serveur — plus légers que ceux du client (le
/// serveur les paie à chaque connexion, et l'entrée est déjà 32 octets
/// aléatoires, pas un mot de passe humain). Recommandation OWASP 2023.
fn server_argon() -> Argon2<'static> {
    let p = Params::new(19_456, 2, 1, Some(KEY_LEN)).expect("paramètres constants valides");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, p)
}

/// Chaîne PHC (`$argon2id$v=19$m=…`) à stocker en base.
pub fn hash_auth_key(auth_key: &[u8]) -> Result<String, CryptoError> {
    let salt = SaltString::generate(&mut OsRng);
    server_argon()
        .hash_password(auth_key, &salt)
        .map(|h| h.to_string())
        .map_err(|_| CryptoError::PasswordHash)
}

/// Vérification en temps constant contre une chaîne PHC.
pub fn verify_auth_key(auth_key: &[u8], phc: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc) else {
        return false;
    };
    server_argon().verify_password(auth_key, &parsed).is_ok()
}

/// Empreinte SHA-256 d'un jeton opaque : le serveur ne stocke jamais le jeton
/// lui-même, seulement ceci — une lecture de la base ne donne pas de session.
pub fn token_hash(token: &[u8]) -> [u8; 32] {
    Sha256::digest(token).into()
}

// ─── Clés publiques : partage ───────────────────────────────────────────────

/// Paire X25519 d'un utilisateur. La clé publique est publiée par le serveur ;
/// la clé privée est stockée enveloppée sous la *user key*.
pub struct KeyPair {
    pub public: PublicKey,
    pub private: PrivateKey,
}

impl KeyPair {
    pub fn generate() -> Self {
        let private = PrivateKey::generate(&mut OsRng);
        Self {
            public: private.public_key(),
            private,
        }
    }
}

/// Boîte scellée libsodium vers `recipient` (X25519 éphémère + XSalsa20-
/// Poly1305). Sert à transmettre une *vault key* à un membre.
pub fn seal_for(recipient: &PublicKey, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let sealed = recipient
        .seal(&mut OsRng, plaintext)
        .map_err(|_| CryptoError::Encrypt)?;
    let mut out = Vec::with_capacity(1 + sealed.len());
    out.push(FORMAT_V1);
    out.extend_from_slice(&sealed);
    Ok(out)
}

pub fn unseal(private: &PrivateKey, blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let (&version, rest) = blob.split_first().ok_or(CryptoError::Format)?;
    if version != FORMAT_V1 {
        return Err(CryptoError::Format);
    }
    private.unseal(rest).map_err(|_| CryptoError::Decrypt)
}

/// Empreinte lisible d'une clé publique, à comparer hors bande (voix, chat
/// interne…) avant de partager un vault : c'est la seule défense contre un
/// serveur qui substituerait sa propre clé publique à celle du destinataire.
pub fn fingerprint(public: &PublicKey) -> String {
    let h = Sha256::digest(public.as_bytes());
    h[..16]
        .chunks(2)
        .map(|c| format!("{:02x}{:02x}", c[0], c[1]))
        .collect::<Vec<_>>()
        .join("-")
}

// ─── Compte : création et déverrouillage ────────────────────────────────────

/// Ce que le client envoie au serveur à l'inscription. Aucun champ ne permet
/// de retrouver un secret sans le mot de passe maître.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountMaterial {
    pub kdf: KdfParams,
    pub kdf_salt: Vec<u8>,
    pub auth_key: Vec<u8>,
    /// *user key* enveloppée sous la *stretched key*.
    pub protected_user_key: Vec<u8>,
    pub public_key: Vec<u8>,
    /// Clé privée X25519 enveloppée sous la *user key*.
    pub protected_private_key: Vec<u8>,
}

/// Le compte une fois déverrouillé, en mémoire client seulement.
pub struct UnlockedAccount {
    pub user_key: SymmetricKey,
    pub keypair: KeyPair,
}

const AAD_USER_KEY: &[u8] = b"guivault/v1/user-key";
const AAD_PRIVATE_KEY: &[u8] = b"guivault/v1/private-key";

/// Génère tout le matériel d'un nouveau compte à partir du mot de passe
/// maître. Retourne aussi le compte déverrouillé pour enchaîner sans
/// re-dériver.
pub fn create_account(password: &str) -> Result<(AccountMaterial, UnlockedAccount), CryptoError> {
    create_account_with(password, None)
}

/// `create_account`, la *user key* enveloppée sous le mot de passe **et** un
/// fichier clé (coffre local, `key_file::key_file_key`).
pub fn create_account_with(
    password: &str,
    key_file: Option<&[u8; KEY_LEN]>,
) -> Result<(AccountMaterial, UnlockedAccount), CryptoError> {
    let kdf = KdfParams::default();
    let salt = random_salt();
    let master = MasterKey::derive(password, &salt, kdf)?;
    let user_key = SymmetricKey::random();
    let keypair = KeyPair::generate();

    let protected_user_key = seal(&master.stretched_key_for(key_file), user_key.as_bytes(), AAD_USER_KEY)?;
    let protected_private_key = seal(&user_key, &keypair.private.to_bytes(), AAD_PRIVATE_KEY)?;

    let material = AccountMaterial {
        kdf,
        kdf_salt: salt.to_vec(),
        auth_key: master.auth_key().as_bytes().to_vec(),
        protected_user_key,
        public_key: keypair.public.as_bytes().to_vec(),
        protected_private_key,
    };
    Ok((material, UnlockedAccount { user_key, keypair }))
}

/// Ce qu'il faut pour se connecter : la clé d'auth à présenter au serveur, et
/// la clé qui ouvrira la *user key* une fois le serveur d'accord.
pub struct LoginMaterial {
    pub auth_key: AuthKey,
    pub stretched_key: SymmetricKey,
}

pub fn prepare_login(password: &str, salt: &[u8], kdf: KdfParams) -> Result<LoginMaterial, CryptoError> {
    let master = MasterKey::derive(password, salt, kdf)?;
    Ok(LoginMaterial {
        auth_key: master.auth_key(),
        stretched_key: master.stretched_key(),
    })
}

/// Déverrouille le compte à partir des blobs renvoyés par le serveur après
/// connexion. Un mauvais mot de passe échoue ici (tag AEAD) — le serveur,
/// lui, l'aura déjà refusé sur la clé d'auth.
pub fn unlock_account(
    stretched_key: &SymmetricKey,
    protected_user_key: &[u8],
    protected_private_key: &[u8],
) -> Result<UnlockedAccount, CryptoError> {
    let user_key = SymmetricKey::from_slice(&open(stretched_key, protected_user_key, AAD_USER_KEY)?)?;
    let private_bytes = open(&user_key, protected_private_key, AAD_PRIVATE_KEY)?;
    let private = PrivateKey::try_from(private_bytes.as_slice()).map_err(|_| CryptoError::Format)?;
    let keypair = KeyPair {
        public: private.public_key(),
        private,
    };
    Ok(UnlockedAccount { user_key, keypair })
}

/// Changement de mot de passe maître : seule la *user key* est ré-enveloppée.
/// Retourne le nouveau sel, la nouvelle clé d'auth et la nouvelle enveloppe.
pub struct RekeyMaterial {
    pub kdf: KdfParams,
    pub kdf_salt: Vec<u8>,
    pub auth_key: Vec<u8>,
    pub protected_user_key: Vec<u8>,
}

pub fn rekey_account(account: &UnlockedAccount, new_password: &str) -> Result<RekeyMaterial, CryptoError> {
    rekey_account_with(account, new_password, None)
}

/// `rekey_account` avec (ou sans) fichier clé : ajouter, changer ou retirer
/// le fichier clé d'un coffre local, c'est ré-envelopper la *user key*.
pub fn rekey_account_with(
    account: &UnlockedAccount,
    new_password: &str,
    key_file: Option<&[u8; KEY_LEN]>,
) -> Result<RekeyMaterial, CryptoError> {
    let kdf = KdfParams::default();
    let salt = random_salt();
    let master = MasterKey::derive(new_password, &salt, kdf)?;
    Ok(RekeyMaterial {
        kdf,
        kdf_salt: salt.to_vec(),
        auth_key: master.auth_key().as_bytes().to_vec(),
        protected_user_key: seal(
            &master.stretched_key_for(key_file),
            account.user_key.as_bytes(),
            AAD_USER_KEY,
        )?,
    })
}

// ─── Vaults et items ────────────────────────────────────────────────────────

/// Enveloppe de vault key authentifiée (format 2).
const FORMAT_V2: u8 = 0x02;
const VAULT_KEY_CONTEXT: &[u8] = b"guivault/v2/vault-key";
/// Même enveloppe, remise à un contact d'urgence ([`wrap_emergency_key`]).
const EMERGENCY_KEY_CONTEXT: &[u8] = b"guivault/v2/emergency-key";
/// La clé propre d'un élément à lecture restreinte (`docs/DROITS.md`).
const ITEM_KEY_CONTEXT: &[u8] = b"guivault/v2/item-key";
/// La même, remise à un contact d'urgence ([`wrap_emergency_item_key`]).
const EMERGENCY_ITEM_KEY_CONTEXT: &[u8] = b"guivault/v2/emergency-item-key";

/// Clé symétrique d'une enveloppe de format 2 : X25519 entre la clé privée
/// de l'un et la clé publique de l'autre (le même secret des deux côtés),
/// passé par HKDF avec les deux clés publiques — expéditeur puis
/// destinataire — pour qu'elle soit propre à ce couple et à ce sens.
/// `context` sépare les usages : une enveloppe d'urgence n'ouvre rien comme
/// enveloppe de membre, et inversement.
fn vault_envelope_key(
    context: &[u8],
    own: &PrivateKey,
    other: &PublicKey,
    sender: &PublicKey,
    recipient: &PublicKey,
) -> Result<SymmetricKey, CryptoError> {
    let shared = MontgomeryPoint(*other.as_bytes()).mul_clamped(own.to_bytes());
    // Une clé publique d'ordre faible donne un secret nul, connu de tous.
    if shared.as_bytes() == &[0u8; 32] {
        return Err(CryptoError::Decrypt);
    }
    let mut info = Vec::with_capacity(context.len() + 64);
    info.extend_from_slice(context);
    info.extend_from_slice(sender.as_bytes());
    info.extend_from_slice(recipient.as_bytes());
    let mut out = [0u8; KEY_LEN];
    Hkdf::<Sha256>::new(None, shared.as_bytes())
        .expand(&info, &mut out)
        .expect("32 octets est une longueur HKDF valide");
    Ok(SymmetricKey(out))
}

fn vault_envelope_aad(context: &[u8], vault_id: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(context.len() + 1 + vault_id.len());
    aad.extend_from_slice(context);
    aad.push(0);
    aad.extend_from_slice(vault_id.as_bytes());
    aad
}

fn wrap_format2(
    context: &[u8],
    sender: &KeyPair,
    recipient: &PublicKey,
    vault_id: &str,
    vault_key: &SymmetricKey,
) -> Result<Vec<u8>, CryptoError> {
    let key = vault_envelope_key(context, &sender.private, recipient, &sender.public, recipient)?;
    let sealed = seal(&key, vault_key.as_bytes(), &vault_envelope_aad(context, vault_id))?;
    let mut out = Vec::with_capacity(1 + 32 + sealed.len());
    out.push(FORMAT_V2);
    out.extend_from_slice(sender.public.as_bytes());
    out.extend_from_slice(&sealed);
    Ok(out)
}

fn unwrap_format2(
    context: &[u8],
    account: &UnlockedAccount,
    vault_id: &str,
    wrapped: &[u8],
) -> Result<UnwrappedVaultKey, CryptoError> {
    if wrapped.first() != Some(&FORMAT_V2) || wrapped.len() <= 33 {
        return Err(CryptoError::Format);
    }
    let sender = PublicKey::try_from(&wrapped[1..33]).map_err(|_| CryptoError::Format)?;
    let key = vault_envelope_key(
        context,
        &account.keypair.private,
        &sender,
        &sender,
        &account.keypair.public,
    )?;
    let plain = open(&key, &wrapped[33..], &vault_envelope_aad(context, vault_id))?;
    Ok(UnwrappedVaultKey {
        key: SymmetricKey::from_slice(&plain)?,
        sender: Some(sender),
    })
}

/// Enveloppe une *vault key* pour un membre — c'est ce blob qui est stocké
/// sur son appartenance au vault. Format 2 :
/// `0x02 ‖ clé publique de l'expéditeur (32) ‖ enveloppe symétrique`, où
/// l'enveloppe symétrique est celle de [`seal`] (format 1) sous
/// [`vault_envelope_key`], AAD = `"guivault/v2/vault-key\0" ‖ vault_id`.
///
/// Contrairement à une boîte scellée (format 1, anonyme : n'importe qui
/// connaissant la clé publique du destinataire — le serveur compris — peut
/// en fabriquer une), seul le détenteur de la clé privée de l'expéditeur
/// (ou du destinataire) peut produire cette enveloppe, et elle ne vaut que
/// pour ce vault : le destinataire sait **qui** lui a remis la clé, et le
/// vérifie par l'empreinte de `sender`.
pub fn wrap_vault_key(
    sender: &KeyPair,
    recipient: &PublicKey,
    vault_id: &str,
    vault_key: &SymmetricKey,
) -> Result<Vec<u8>, CryptoError> {
    wrap_format2(VAULT_KEY_CONTEXT, sender, recipient, vault_id, vault_key)
}

/// Une vault key ouverte, et qui l'a enveloppée.
pub struct UnwrappedVaultKey {
    pub key: SymmetricKey,
    /// La clé publique de l'expéditeur (format 2) — la sienne pour un vault
    /// qu'on a créé soi-même. `None` : format 1, boîte scellée anonyme, que
    /// n'importe qui (serveur compris) a pu produire.
    pub sender: Option<PublicKey>,
}

/// Ouvre l'enveloppe de sa vault key, format 1 (anonyme) ou 2 (authentifié,
/// lié à `vault_id`).
pub fn unwrap_vault_key(
    account: &UnlockedAccount,
    vault_id: &str,
    wrapped: &[u8],
) -> Result<UnwrappedVaultKey, CryptoError> {
    match wrapped.first() {
        Some(&FORMAT_V1) => Ok(UnwrappedVaultKey {
            key: SymmetricKey::from_slice(&unseal(&account.keypair.private, wrapped)?)?,
            sender: None,
        }),
        _ => unwrap_format2(VAULT_KEY_CONTEXT, account, vault_id, wrapped),
    }
}

/// Enveloppe une *vault key* pour un contact d'urgence : même format 2 que
/// [`wrap_vault_key`] (`0x02 ‖ clé publique de l'expéditeur ‖ enveloppe
/// symétrique`), sous un autre contexte (`"guivault/v2/emergency-key"`, dans
/// le HKDF et l'AAD). Le serveur la garde sans pouvoir l'ouvrir et ne la
/// remet au contact qu'une fois l'accès accordé ; le contexte l'empêche de
/// la faire passer pour une enveloppe de membre (ce qui ouvrirait le vault
/// sans attendre), et le contact vérifie que l'expéditeur est bien celui
/// qui l'a désigné.
pub fn wrap_emergency_key(
    sender: &KeyPair,
    recipient: &PublicKey,
    vault_id: &str,
    vault_key: &SymmetricKey,
) -> Result<Vec<u8>, CryptoError> {
    wrap_format2(EMERGENCY_KEY_CONTEXT, sender, recipient, vault_id, vault_key)
}

/// Inverse de [`wrap_emergency_key`] — format 2 seulement.
pub fn unwrap_emergency_key(
    account: &UnlockedAccount,
    vault_id: &str,
    wrapped: &[u8],
) -> Result<UnwrappedVaultKey, CryptoError> {
    unwrap_format2(EMERGENCY_KEY_CONTEXT, account, vault_id, wrapped)
}

/// L'identifiant auquel une clé d'élément est liée : le vault **et**
/// l'élément, pour qu'une enveloppe ne se replace pas sur un autre élément.
fn item_key_scope(vault_id: &str, item_id: &str) -> String {
    format!("{vault_id}\0{item_id}")
}

/// Enveloppe la clé propre d'un élément à lecture restreinte
/// (`docs/DROITS.md`) pour un de ses lecteurs : le format 2 de
/// [`wrap_vault_key`] sous le contexte `"guivault/v2/item-key"`, AAD =
/// contexte ‖ `\0` ‖ vault_id ‖ `\0` ‖ item_id. Elle ne s'ouvre ni comme
/// enveloppe de vault, ni pour un autre élément.
pub fn wrap_item_key(
    sender: &KeyPair,
    recipient: &PublicKey,
    vault_id: &str,
    item_id: &str,
    item_key: &SymmetricKey,
) -> Result<Vec<u8>, CryptoError> {
    wrap_format2(
        ITEM_KEY_CONTEXT,
        sender,
        recipient,
        &item_key_scope(vault_id, item_id),
        item_key,
    )
}

/// Inverse de [`wrap_item_key`].
pub fn unwrap_item_key(
    account: &UnlockedAccount,
    vault_id: &str,
    item_id: &str,
    wrapped: &[u8],
) -> Result<UnwrappedVaultKey, CryptoError> {
    unwrap_format2(ITEM_KEY_CONTEXT, account, &item_key_scope(vault_id, item_id), wrapped)
}

/// La clé propre d'un élément à lecture restreinte, remise à un contact
/// d'urgence du propriétaire du vault : le format 2 de [`wrap_item_key`]
/// sous le contexte `"guivault/v2/emergency-item-key"`, AAD = contexte ‖
/// `\0` ‖ vault_id ‖ `\0` ‖ item_id. Comme [`wrap_emergency_key`], elle ne
/// passe pas pour une enveloppe de lecteur (qui l'ouvrirait sans attendre
/// l'accès), ni pour celle d'un autre élément.
pub fn wrap_emergency_item_key(
    sender: &KeyPair,
    recipient: &PublicKey,
    vault_id: &str,
    item_id: &str,
    item_key: &SymmetricKey,
) -> Result<Vec<u8>, CryptoError> {
    wrap_format2(
        EMERGENCY_ITEM_KEY_CONTEXT,
        sender,
        recipient,
        &item_key_scope(vault_id, item_id),
        item_key,
    )
}

/// Inverse de [`wrap_emergency_item_key`].
pub fn unwrap_emergency_item_key(
    account: &UnlockedAccount,
    vault_id: &str,
    item_id: &str,
    wrapped: &[u8],
) -> Result<UnwrappedVaultKey, CryptoError> {
    unwrap_format2(
        EMERGENCY_ITEM_KEY_CONTEXT,
        account,
        &item_key_scope(vault_id, item_id),
        wrapped,
    )
}

/// AAD d'un item : lie le chiffré à son vault, son identifiant et son type.
/// Le serveur ne peut ni déplacer un item d'un vault à l'autre ni le faire
/// passer pour un autre type sans que le client le détecte.
pub fn item_aad(vault_id: &str, item_id: &str, item_type: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(vault_id.len() + item_id.len() + item_type.len() + 20);
    aad.extend_from_slice(b"guivault/v1/item\0");
    aad.extend_from_slice(vault_id.as_bytes());
    aad.push(0);
    aad.extend_from_slice(item_id.as_bytes());
    aad.push(0);
    aad.extend_from_slice(item_type.as_bytes());
    aad
}

pub fn seal_item(
    vault_key: &SymmetricKey,
    vault_id: &str,
    item_id: &str,
    item_type: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    seal(vault_key, plaintext, &item_aad(vault_id, item_id, item_type))
}

pub fn open_item(
    vault_key: &SymmetricKey,
    vault_id: &str,
    item_id: &str,
    item_type: &str,
    blob: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    open(vault_key, blob, &item_aad(vault_id, item_id, item_type))
}

/// Le nom d'un vault est lui aussi chiffré (sous la vault key) : le serveur ne
/// sait pas qu'un vault s'appelle « Prod bancaire ».
/// Le type sous lequel est scellé le nom d'un groupe du vault
/// (`docs/DROITS.md`) : `seal_item(vault_key, vault_id, group_id, GROUP_NAME_TYPE, nom)`.
/// Refusé comme type d'item, pour qu'un nom de groupe ne passe pas pour un
/// item ni l'inverse.
pub const GROUP_NAME_TYPE: &str = "vault-group";

pub fn seal_vault_name(vault_key: &SymmetricKey, vault_id: &str, name: &str) -> Result<Vec<u8>, CryptoError> {
    seal(vault_key, name.as_bytes(), &item_aad(vault_id, "", "vault-name"))
}

pub fn open_vault_name(vault_key: &SymmetricKey, vault_id: &str, blob: &[u8]) -> Result<String, CryptoError> {
    let bytes = open(vault_key, blob, &item_aad(vault_id, "", "vault-name"))?;
    String::from_utf8(bytes).map_err(|_| CryptoError::Format)
}

/// Les réglages synchronisés d'un utilisateur (JSON choisi par les
/// clients) : scellés sous sa *user key*, que lui seul peut ouvrir.
const AAD_USER_SETTINGS: &[u8] = b"guivault/v1/user-settings";

pub fn seal_user_settings(user_key: &SymmetricKey, json: &[u8]) -> Result<Vec<u8>, CryptoError> {
    seal(user_key, json, AAD_USER_SETTINGS)
}

pub fn open_user_settings(user_key: &SymmetricKey, blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
    open(user_key, blob, AAD_USER_SETTINGS)
}

// ─── Exports chiffrés ───────────────────────────────────────────────────────

/// AAD du blob d'un export protégé par mot de passe (le JSON
/// `guivault-export-encrypted` des clients, `docs/FORMATS.md`).
pub const AAD_EXPORT: &[u8] = b"guivault/v1/export";

/// La clé d'un export protégé par mot de passe : Argon2id (mêmes bornes que
/// le mot de passe maître — les paramètres viennent du fichier) puis HKDF
/// sous son propre libellé, pour qu'un export et un compte au même mot de
/// passe n'aient pas la même clé. Écrit par `web/src/lib/exporters.ts`.
pub fn export_key(password: &str, salt: &[u8], params: KdfParams) -> Result<SymmetricKey, CryptoError> {
    let master = MasterKey::derive(password, salt, params)?;
    Ok(SymmetricKey(master.expand(AAD_EXPORT)))
}

// ─── Partage éphémère (liens) ───────────────────────────────────────────────

/// Octets de secret d'un lien de partage. Ils voyagent dans le fragment de
/// l'URL (`#…`), que le navigateur n'envoie jamais au serveur.
pub const SEND_SECRET_LEN: usize = 16;

/// Les deux clés d'un lien de partage, tirées de son secret (et de son mot
/// de passe s'il en a un) :
/// - `enc` chiffre le contenu ([`seal_send`]) ;
/// - `access` se présente au serveur pour obtenir le chiffré. Il n'en garde
///   que le SHA-256 ([`token_hash`]) : qui n'a que l'identifiant du lien —
///   le serveur compris — n'a rien à présenter, et ne consomme pas de vue.
pub struct SendKeys {
    pub enc: SymmetricKey,
    pub access: SymmetricKey,
}

/// Le mot de passe facultatif d'un lien : Argon2id (mêmes bornes que le mot
/// de passe maître, [`KdfParams::is_sane`] — les paramètres viennent du
/// serveur) sur un sel propre au lien, puis HKDF sous un libellé à lui.
pub fn send_password_key(password: &str, salt: &[u8], params: KdfParams) -> Result<SymmetricKey, CryptoError> {
    let master = MasterKey::derive(password, salt, params)?;
    Ok(SymmetricKey(master.expand(b"guivault/v1/send/password")))
}

/// Le mot de passe entre dans la dérivation des deux clés : le lien seul
/// n'ouvre rien, pas même pour un serveur qui l'aurait vu passer.
pub fn send_keys(secret: &[u8], password_key: Option<&SymmetricKey>) -> Result<SendKeys, CryptoError> {
    if secret.len() < SEND_SECRET_LEN {
        return Err(CryptoError::Format);
    }
    let mut ikm = secret.to_vec();
    if let Some(p) = password_key {
        ikm.extend_from_slice(p.as_bytes());
    }
    let hk = Hkdf::<Sha256>::new(None, &ikm);
    ikm.zeroize();
    let mut enc = [0u8; KEY_LEN];
    let mut access = [0u8; KEY_LEN];
    hk.expand(b"guivault/v1/send/enc", &mut enc)
        .expect("32 octets est une longueur HKDF valide");
    hk.expand(b"guivault/v1/send/access", &mut access)
        .expect("32 octets est une longueur HKDF valide");
    Ok(SendKeys {
        enc: SymmetricKey(enc),
        access: SymmetricKey(access),
    })
}

fn send_aad(context: &str, send_id: &str) -> Vec<u8> {
    format!("{context}\0{send_id}").into_bytes()
}

/// Le contenu d'un lien (JSON choisi par les clients), lié à son identifiant.
pub fn seal_send(keys: &SendKeys, send_id: &str, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    seal(&keys.enc, plaintext, &send_aad("guivault/v1/send", send_id))
}

pub fn open_send(keys: &SendKeys, send_id: &str, blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
    open(&keys.enc, blob, &send_aad("guivault/v1/send", send_id))
}

/// Ce que l'auteur d'un lien garde pour lui (un nom, le secret du lien pour
/// le recopier plus tard) : sous sa *user key*.
pub fn seal_send_owner(user_key: &SymmetricKey, send_id: &str, json: &[u8]) -> Result<Vec<u8>, CryptoError> {
    seal(user_key, json, &send_aad("guivault/v1/send-owner", send_id))
}

pub fn open_send_owner(user_key: &SymmetricKey, send_id: &str, blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
    open(user_key, blob, &send_aad("guivault/v1/send-owner", send_id))
}

// ─── Connexion par passkey ──────────────────────────────────────────────────
//
// `docs/PASSKEYS.md`. L'extension PRF de WebAuthn fait calculer à
// l'authentificateur un secret propre à la passkey, jamais vu du serveur ;
// on en tire une clé qui enveloppe la user key, gardée par le serveur à côté
// de la passkey. Se connecter avec elle : le serveur vérifie la signature
// WebAuthn et rend l'enveloppe, que seule la PRF rouvre.

/// Le sel donné à la PRF : fixe, la sortie dépend déjà de la passkey (et le
/// navigateur le hache encore avant l'authentificateur).
pub fn passkey_prf_salt() -> [u8; 32] {
    Sha256::digest(b"guivault/v1/passkey-prf").into()
}

/// La clé tirée de la sortie PRF (32 octets au moins).
pub fn passkey_key(prf_output: &[u8]) -> Result<SymmetricKey, CryptoError> {
    if prf_output.len() < KEY_LEN {
        return Err(CryptoError::Format);
    }
    let mut key = [0u8; KEY_LEN];
    Hkdf::<Sha256>::new(None, prf_output)
        .expand(b"guivault/v1/passkey-key", &mut key)
        .expect("32 octets est une longueur HKDF valide");
    Ok(SymmetricKey(key))
}

fn passkey_aad(credential_id: &[u8]) -> Vec<u8> {
    let mut aad = b"guivault/v1/passkey-user-key\0".to_vec();
    aad.extend_from_slice(credential_id);
    aad
}

/// La user key sous la clé d'une passkey, liée à l'identifiant de celle-ci :
/// l'enveloppe d'une passkey ne s'ouvre pas avec la PRF d'une autre.
pub fn seal_passkey_user_key(
    key: &SymmetricKey,
    credential_id: &[u8],
    user_key: &SymmetricKey,
) -> Result<Vec<u8>, CryptoError> {
    seal(key, user_key.as_bytes(), &passkey_aad(credential_id))
}

pub fn open_passkey_user_key(
    key: &SymmetricKey,
    credential_id: &[u8],
    blob: &[u8],
) -> Result<SymmetricKey, CryptoError> {
    let plain = open(key, blob, &passkey_aad(credential_id))?;
    SymmetricKey::from_slice(&plain)
}

/// Un morceau du fichier d'un lien (`kind: "file"`), sous la clé du lien —
/// donc derrière son mot de passe s'il en a un —, lié à sa place comme ceux
/// des pièces jointes ([`attachment`]) : ni réordonné, ni tronqué, ni
/// emprunté à un autre lien. Mêmes morceaux de [`ATTACHMENT_CHUNK`] octets.
fn send_chunk_aad(send_id: &str, index: u32, last: bool) -> Vec<u8> {
    format!("guivault/v1/send-file\0{send_id}\0{index}\0{}", u8::from(last)).into_bytes()
}

pub fn seal_send_chunk(
    keys: &SendKeys,
    send_id: &str,
    index: u32,
    last: bool,
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    seal(&keys.enc, plaintext, &send_chunk_aad(send_id, index, last))
}

pub fn open_send_chunk(
    keys: &SendKeys,
    send_id: &str,
    index: u32,
    last: bool,
    blob: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    open(&keys.enc, blob, &send_chunk_aad(send_id, index, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_file_account_needs_both() {
        let kf = [0x5au8; KEY_LEN];
        let (m, account) = create_account_with("mot de passe", Some(&kf)).unwrap();
        let master = MasterKey::derive("mot de passe", &m.kdf_salt, m.kdf).unwrap();
        assert!(unlock_account(&master.stretched_key(), &m.protected_user_key, &m.protected_private_key).is_err());
        assert!(
            unlock_account(
                &master.stretched_key_with_key_file(&[0x5bu8; KEY_LEN]),
                &m.protected_user_key,
                &m.protected_private_key
            )
            .is_err()
        );
        let opened = unlock_account(
            &master.stretched_key_with_key_file(&kf),
            &m.protected_user_key,
            &m.protected_private_key,
        )
        .unwrap();
        assert_eq!(opened.user_key.as_bytes(), account.user_key.as_bytes());
        // Retirer le fichier clé : le mot de passe seul suffit de nouveau.
        let r = rekey_account_with(&account, "mot de passe", None).unwrap();
        let master = MasterKey::derive("mot de passe", &r.kdf_salt, r.kdf).unwrap();
        assert!(unlock_account(&master.stretched_key(), &r.protected_user_key, &m.protected_private_key).is_ok());
    }

    // Paramètres légers : les tests ne mesurent pas la résistance à la force
    // brute, ils vérifient la mécanique.
    fn fast_kdf() -> KdfParams {
        KdfParams {
            m_cost: 19_456,
            t_cost: 2,
            p_cost: 1,
        }
    }

    #[test]
    fn user_settings_are_bound_to_their_purpose() {
        let k = SymmetricKey::random();
        let blob = seal_user_settings(&k, br#"{"appearance":{}}"#).unwrap();
        assert_eq!(open_user_settings(&k, &blob).unwrap(), br#"{"appearance":{}}"#);
        // Pas interchangeable avec une autre enveloppe sous la même clé.
        assert!(open(&k, &blob, AAD_USER_KEY).is_err());
    }

    #[test]
    fn seal_open_roundtrip_and_aad_binding() {
        let k = SymmetricKey::random();
        let blob = seal(&k, b"hello", b"ctx-a").unwrap();
        assert_eq!(open(&k, &blob, b"ctx-a").unwrap(), b"hello");
        assert!(matches!(open(&k, &blob, b"ctx-b"), Err(CryptoError::Decrypt)));
        assert!(matches!(
            open(&SymmetricKey::random(), &blob, b"ctx-a"),
            Err(CryptoError::Decrypt)
        ));
        // Version inconnue → Format, jamais un déchiffrement tenté.
        let mut bad = blob.clone();
        bad[0] = 0x7f;
        assert!(matches!(open(&k, &bad, b"ctx-a"), Err(CryptoError::Format)));
        assert!(matches!(open(&k, &[], b"ctx-a"), Err(CryptoError::Format)));
    }

    #[test]
    fn auth_and_enc_keys_are_independent_and_deterministic() {
        let salt = random_salt();
        let m1 = MasterKey::derive("correct horse", &salt, fast_kdf()).unwrap();
        let m2 = MasterKey::derive("correct horse", &salt, fast_kdf()).unwrap();
        assert_eq!(m1.auth_key().as_bytes(), m2.auth_key().as_bytes());
        assert_eq!(m1.stretched_key().as_bytes(), m2.stretched_key().as_bytes());
        assert_ne!(m1.auth_key().as_bytes(), m1.stretched_key().as_bytes());
        let m3 = MasterKey::derive("correct horse", &random_salt(), fast_kdf()).unwrap();
        assert_ne!(m1.auth_key().as_bytes(), m3.auth_key().as_bytes());
    }

    #[test]
    fn server_side_auth_hash_verifies() {
        let ak = random_bytes(32);
        let phc = hash_auth_key(&ak).unwrap();
        assert!(phc.starts_with("$argon2id$"));
        assert!(verify_auth_key(&ak, &phc));
        assert!(!verify_auth_key(&random_bytes(32), &phc));
        assert!(!verify_auth_key(&ak, "not-a-phc"));
    }

    #[test]
    fn account_lifecycle_share_and_rekey() {
        // Alice crée son compte…
        let (mat, alice) = create_account("alice-pw").unwrap();
        assert_eq!(mat.public_key, alice.keypair.public.as_bytes());

        // …se reconnecte depuis une autre machine (mêmes blobs, même mot de passe).
        let login = prepare_login("alice-pw", &mat.kdf_salt, mat.kdf).unwrap();
        assert_eq!(login.auth_key.as_bytes().as_slice(), mat.auth_key.as_slice());
        let alice2 = unlock_account(
            &login.stretched_key,
            &mat.protected_user_key,
            &mat.protected_private_key,
        )
        .unwrap();
        assert_eq!(alice2.user_key.as_bytes(), alice.user_key.as_bytes());
        assert_eq!(alice2.keypair.public, alice.keypair.public);

        // Mauvais mot de passe : la clé d'auth diffère ET l'enveloppe ne s'ouvre pas.
        let wrong = prepare_login("alice-pw-typo", &mat.kdf_salt, mat.kdf).unwrap();
        assert_ne!(wrong.auth_key.as_bytes().as_slice(), mat.auth_key.as_slice());
        assert!(
            unlock_account(
                &wrong.stretched_key,
                &mat.protected_user_key,
                &mat.protected_private_key
            )
            .is_err()
        );

        // Un vault, un item, partagé avec Bob.
        let (bob_mat, bob) = create_account("bob-pw").unwrap();
        let vault_key = SymmetricKey::random();
        let vault_id = "v-1";
        let item = seal_item(&vault_key, vault_id, "i-1", "host", b"{\"host\":\"db1\"}").unwrap();
        let bob_pk = PublicKey::try_from(bob_mat.public_key.as_slice()).unwrap();
        let wrapped_for_bob = wrap_vault_key(&alice.keypair, &bob_pk, vault_id, &vault_key).unwrap();
        let opened = unwrap_vault_key(&bob, vault_id, &wrapped_for_bob).unwrap();
        // Bob sait qui lui a remis la clé.
        assert_eq!(opened.sender.as_ref(), Some(&alice.keypair.public));
        let bob_vault_key = opened.key;
        assert_eq!(
            open_item(&bob_vault_key, vault_id, "i-1", "host", &item).unwrap(),
            b"{\"host\":\"db1\"}"
        );
        // Le serveur déplace l'item dans un autre vault / lui change son type → refus.
        assert!(open_item(&bob_vault_key, "v-2", "i-1", "host", &item).is_err());
        assert!(open_item(&bob_vault_key, vault_id, "i-1", "ssh-key", &item).is_err());
        // Alice ne peut pas ouvrir l'enveloppe destinée à Bob.
        assert!(unwrap_vault_key(&alice, vault_id, &wrapped_for_bob).is_err());

        // Alice change de mot de passe : sa user key ne bouge pas.
        let rk = rekey_account(&alice, "alice-new-pw").unwrap();
        assert_ne!(rk.auth_key, mat.auth_key);
        let login = prepare_login("alice-new-pw", &rk.kdf_salt, rk.kdf).unwrap();
        let alice3 = unlock_account(&login.stretched_key, &rk.protected_user_key, &mat.protected_private_key).unwrap();
        assert_eq!(alice3.user_key.as_bytes(), alice.user_key.as_bytes());
    }

    #[test]
    fn vault_key_envelope_is_authenticated_and_bound_to_its_vault() {
        let (_, alice) = create_account("a").unwrap();
        let (_, bob) = create_account("b").unwrap();
        let mallory = KeyPair::generate();
        let vault_key = SymmetricKey::random();

        // Soi-même : l'expéditeur est sa propre clé.
        let own = wrap_vault_key(&alice.keypair, &alice.keypair.public, "v-1", &vault_key).unwrap();
        assert_eq!(own.len(), 106);
        let opened = unwrap_vault_key(&alice, "v-1", &own).unwrap();
        assert_eq!(opened.key.as_bytes(), vault_key.as_bytes());
        assert_eq!(opened.sender.as_ref(), Some(&alice.keypair.public));

        // Liée à son vault : le serveur ne peut pas la reposer sur un autre.
        let for_bob = wrap_vault_key(&alice.keypair, &bob.keypair.public, "v-1", &vault_key).unwrap();
        assert!(unwrap_vault_key(&bob, "v-2", &for_bob).is_err());

        // Mallory (le serveur, par exemple) fabrique une enveloppe et la
        // signe du nom d'Alice : elle ne s'ouvre pas.
        let mut forged = wrap_vault_key(&mallory, &bob.keypair.public, "v-1", &SymmetricKey::random()).unwrap();
        forged[1..33].copy_from_slice(alice.keypair.public.as_bytes());
        assert!(unwrap_vault_key(&bob, "v-1", &forged).is_err());
        // Sous son propre nom, elle s'ouvre — mais Bob voit que c'est
        // Mallory, pas Alice : c'est l'empreinte qui tranche.
        let honest_mallory = wrap_vault_key(&mallory, &bob.keypair.public, "v-1", &vault_key).unwrap();
        assert_eq!(
            unwrap_vault_key(&bob, "v-1", &honest_mallory).unwrap().sender.as_ref(),
            Some(&mallory.public)
        );

        // Une clé publique d'ordre faible (point nul) est refusée.
        let mut weak = for_bob.clone();
        weak[1..33].copy_from_slice(&[0u8; 32]);
        assert!(unwrap_vault_key(&bob, "v-1", &weak).is_err());

        // Le format 1 (boîte scellée anonyme) reste lisible, sans expéditeur.
        let legacy = seal_for(&bob.keypair.public, vault_key.as_bytes()).unwrap();
        let opened = unwrap_vault_key(&bob, "v-1", &legacy).unwrap();
        assert_eq!(opened.key.as_bytes(), vault_key.as_bytes());
        assert!(opened.sender.is_none());
    }

    #[test]
    fn emergency_envelope_is_its_own_kind() {
        let (_, alice) = create_account("a").unwrap();
        let (_, bob) = create_account("b").unwrap();
        let vault_key = SymmetricKey::random();
        let wrapped = wrap_emergency_key(&alice.keypair, &bob.keypair.public, "v-1", &vault_key).unwrap();
        // Même taille qu'une enveloppe de membre : le serveur la valide pareil.
        assert_eq!(wrapped.len(), 106);
        let opened = unwrap_emergency_key(&bob, "v-1", &wrapped).unwrap();
        assert_eq!(opened.key.as_bytes(), vault_key.as_bytes());
        assert_eq!(opened.sender.as_ref(), Some(&alice.keypair.public));
        assert!(unwrap_emergency_key(&bob, "v-2", &wrapped).is_err());
        // Pas interchangeable avec une enveloppe de membre, dans aucun sens :
        // le serveur ne peut pas l'installer comme appartenance au vault.
        assert!(unwrap_vault_key(&bob, "v-1", &wrapped).is_err());
        let member = wrap_vault_key(&alice.keypair, &bob.keypair.public, "v-1", &vault_key).unwrap();
        assert!(unwrap_emergency_key(&bob, "v-1", &member).is_err());
        // Le format 1 (anonyme) n'existe pas pour l'urgence.
        let legacy = seal_for(&bob.keypair.public, vault_key.as_bytes()).unwrap();
        assert!(matches!(
            unwrap_emergency_key(&bob, "v-1", &legacy),
            Err(CryptoError::Format)
        ));
    }

    #[test]
    fn send_link_keys_content_and_password() {
        let secret = random_bytes(SEND_SECRET_LEN);
        let keys = send_keys(&secret, None).unwrap();
        let blob = seal_send(&keys, "s-1", b"{\"kind\":\"text\"}").unwrap();
        // Le destinataire recalcule les mêmes clés depuis le lien.
        let again = send_keys(&secret, None).unwrap();
        assert_eq!(again.access.as_bytes(), keys.access.as_bytes());
        assert_eq!(open_send(&again, "s-1", &blob).unwrap(), b"{\"kind\":\"text\"}");
        assert!(open_send(&again, "s-2", &blob).is_err());
        assert_ne!(keys.enc.as_bytes(), keys.access.as_bytes());
        assert!(send_keys(&secret[..8], None).is_err());

        // Avec mot de passe : les deux clés changent, un mauvais mot de passe
        // n'ouvre rien et ne donne pas la bonne clé d'accès.
        let salt = random_salt();
        let pw = send_password_key("s3cret", &salt, fast_kdf()).unwrap();
        let locked = send_keys(&secret, Some(&pw)).unwrap();
        assert_ne!(locked.access.as_bytes(), keys.access.as_bytes());
        let blob = seal_send(&locked, "s-1", b"x").unwrap();
        assert!(open_send(&keys, "s-1", &blob).is_err());
        let wrong = send_keys(&secret, Some(&send_password_key("oops", &salt, fast_kdf()).unwrap())).unwrap();
        assert_ne!(wrong.access.as_bytes(), locked.access.as_bytes());
        assert!(open_send(&wrong, "s-1", &blob).is_err());
        // Paramètres imposés par le serveur : mêmes bornes que le compte.
        let weak = KdfParams {
            m_cost: 8,
            t_cost: 1,
            p_cost: 1,
        };
        assert!(send_password_key("s3cret", &salt, weak).is_err());

        // La fiche de l'auteur, sous sa user key, liée au lien.
        let uk = SymmetricKey::random();
        let owner = seal_send_owner(&uk, "s-1", b"{}").unwrap();
        assert_eq!(open_send_owner(&uk, "s-1", &owner).unwrap(), b"{}");
        assert!(open_send_owner(&uk, "s-2", &owner).is_err());
        assert!(open_user_settings(&uk, &owner).is_err());
    }

    #[test]
    fn passkey_envelope_needs_the_prf_and_its_credential() {
        let user_key = SymmetricKey::random();
        let k = passkey_key(&[1u8; 32]).unwrap();
        let blob = seal_passkey_user_key(&k, b"cred-1", &user_key).unwrap();
        assert_eq!(
            open_passkey_user_key(&k, b"cred-1", &blob).unwrap().as_bytes(),
            user_key.as_bytes()
        );
        assert!(open_passkey_user_key(&k, b"cred-2", &blob).is_err());
        assert!(open_passkey_user_key(&passkey_key(&[2u8; 32]).unwrap(), b"cred-1", &blob).is_err());
        assert!(passkey_key(&[0u8; 16]).is_err());
        assert_ne!(passkey_prf_salt(), [0u8; 32]);
    }

    #[test]
    fn send_file_chunks_are_tied_to_their_link_and_place() {
        let keys = send_keys(b"link-secret-16by", None).unwrap();
        let other = send_keys(b"other-secret-16b", None).unwrap();
        let c = seal_send_chunk(&keys, "s-1", 0, true, b"fichier").unwrap();
        assert_eq!(open_send_chunk(&keys, "s-1", 0, true, &c).unwrap(), b"fichier");
        assert!(open_send_chunk(&keys, "s-1", 0, false, &c).is_err());
        assert!(open_send_chunk(&keys, "s-1", 1, true, &c).is_err());
        assert!(open_send_chunk(&keys, "s-2", 0, true, &c).is_err());
        assert!(open_send_chunk(&other, "s-1", 0, true, &c).is_err());
        // Pas un contenu de lien, ni l'inverse.
        assert!(open_send(&keys, "s-1", &c).is_err());
    }

    #[test]
    fn vault_name_roundtrip() {
        let k = SymmetricKey::random();
        let blob = seal_vault_name(&k, "v-1", "Prod").unwrap();
        assert_eq!(open_vault_name(&k, "v-1", &blob).unwrap(), "Prod");
        assert!(open_vault_name(&k, "v-2", &blob).is_err());
    }

    #[test]
    fn fingerprint_is_stable_and_readable() {
        let kp = KeyPair::generate();
        let fp = fingerprint(&kp.public);
        assert_eq!(fp, fingerprint(&kp.public));
        assert_eq!(fp.split('-').count(), 8);
        assert_ne!(fp, fingerprint(&KeyPair::generate().public));
    }

    #[test]
    fn derive_refuses_params_out_of_bounds() {
        // Ce qu'un serveur compromis renverrait au prelogin pour rendre la clé
        // d'auth cassable — et, à l'opposé, de quoi figer le client.
        let weak = KdfParams {
            m_cost: 8,
            t_cost: 1,
            p_cost: 1,
        };
        let huge = KdfParams {
            m_cost: 4 * 1_048_576,
            t_cost: 3,
            p_cost: 1,
        };
        for params in [weak, huge] {
            assert!(matches!(
                MasterKey::derive("pw", &random_salt(), params),
                Err(CryptoError::KdfParams(_))
            ));
            assert!(matches!(
                prepare_login("pw", &random_salt(), params),
                Err(CryptoError::KdfParams(_))
            ));
        }
    }

    #[test]
    fn kdf_params_downgrade() {
        let pinned = KdfParams::default();
        assert!(!pinned.weaker_than(&pinned));
        assert!(fast_kdf().weaker_than(&pinned));
        assert!(KdfParams { t_cost: 2, ..pinned }.weaker_than(&pinned));
        assert!(!KdfParams { p_cost: 4, ..pinned }.weaker_than(&pinned));
        // Plus coûteux (changement de mot de passe sur un autre appareil) : accepté.
        assert!(!pinned.weaker_than(&fast_kdf()));
    }

    #[test]
    fn kdf_params_bounds() {
        assert!(KdfParams::default().is_sane());
        assert!(fast_kdf().is_sane());
        assert!(
            !KdfParams {
                m_cost: 1024,
                t_cost: 1,
                p_cost: 1
            }
            .is_sane()
        );
        assert!(
            !KdfParams {
                m_cost: 65536,
                t_cost: 1,
                p_cost: 1
            }
            .is_sane()
        );
    }
}
