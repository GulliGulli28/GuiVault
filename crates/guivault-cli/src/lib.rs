//! `gv`, le coffre GuiVault en ligne de commande. La cryptographie est celle
//! de Guiterm et de l'interface web (`guivault-crypto`) : le serveur ne voit
//! que la clé d'auth et des blobs.
//!
//! Le modèle est celui de la CLI de Bitwarden : `gv login` une fois, puis
//! `eval "$(gv unlock)"` — la clé de session vit dans la coquille
//! (`GUIVAULT_SESSION`), les clés du compte sur le disque, scellées sous
//! elle. Les vaults sont gardés chiffrés en cache et resynchronisés quand
//! il a plus de cinq minutes — ou pas, si le serveur ne répond pas : un
//! secret se lit alors depuis le cache. `gv set` écrit un champ, comme le
//! ferait l'interface web : toujours d'après le serveur, jamais le cache.
pub mod api;
pub mod completion;
pub mod recover;
pub mod store;
pub mod vault;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use guivault_crypto as gc;
use guivault_protocol::LoginRequest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use uuid::Uuid;

use crate::api::{Api, LoginStep};
use crate::store::{Account, Cache, Home, SessionFile, VaultItems};
use crate::vault::{Entry, Opened};

/// Au-delà, `gv` resynchronise avant de lire (s'il peut).
pub const CACHE_MAX_AGE: chrono::Duration = chrono::Duration::minutes(5);

/// Ce qu'on demande à l'utilisateur : le terminal pour `gv`, des valeurs
/// fixes pour les tests.
pub trait Prompt {
    fn password(&self, prompt: &str) -> Result<String>;
    fn code(&self, prompt: &str) -> Result<String>;
}

// ─── Connexion et session ───────────────────────────────────────────────────

/// Se connecte, garde le compte enveloppé et les jetons, synchronise, et
/// rend une clé de session (`GUIVAULT_SESSION`).
pub fn login(home: &Home, server: &str, email: &str, device: &str, prompt: &dyn Prompt) -> Result<String> {
    let server = server.trim().trim_end_matches('/').to_string();
    let email = email.trim().to_lowercase();
    let api = Api::new(&server)?;
    let pre = api.prelogin(&email)?;
    // Paramètres épinglés : ceux de la connexion précédente, sur ce poste.
    if let Some(prev) = home.account()?
        && prev.server == server
        && prev.email == email
        && pre.kdf.weaker_than(&prev.kdf)
    {
        bail!(
            "le serveur demande une dérivation plus faible que la dernière fois (Argon2id m={} Kio, t={} au lieu de m={} Kio, t={}) : \
             connexion refusée, rien n'a été envoyé. Le serveur est peut-être compromis.",
            pre.kdf.m_cost,
            pre.kdf.t_cost,
            prev.kdf.m_cost,
            prev.kdf.t_cost
        );
    }
    let password = prompt.password("Mot de passe maître : ")?;
    let lm = gc::prepare_login(&password, &pre.kdf_salt, pre.kdf)?;
    let resp = match api.login(&LoginRequest {
        email: email.clone(),
        auth_key: lm.auth_key.as_bytes().to_vec(),
        device_name: Some(device.to_string()),
    })? {
        LoginStep::Done(r) => *r,
        LoginStep::Totp(token) => api.totp_verify(&token, prompt.code("Code du second facteur : ")?.trim())?,
    };
    let unlocked = gc::unlock_account(&lm.stretched_key, &resp.protected_user_key, &resp.protected_private_key)
        .map_err(|_| anyhow!("le serveur a accepté la connexion mais les clés ne s'ouvrent pas"))?;
    let previous = home.account()?;
    if previous
        .as_ref()
        .is_some_and(|p| p.user_id != resp.user.id || p.server != server)
    {
        // Un autre compte : son cache n'a rien à faire ici.
        home.forget();
    }
    let mut account = Account {
        server,
        email,
        user_id: resp.user.id,
        kdf: pre.kdf,
        kdf_salt: pre.kdf_salt,
        protected_user_key: resp.protected_user_key,
        protected_private_key: resp.protected_private_key,
        tokens: api::tokens(&resp.tokens),
    };
    home.save_account(&account)?;
    let key = new_session(home, &account, &unlocked)?;
    sync(home, &mut account)?;
    Ok(key)
}

/// Rouvre le compte avec le mot de passe maître — sans le serveur — et
/// rend une nouvelle clé de session.
pub fn unlock(home: &Home, prompt: &dyn Prompt) -> Result<String> {
    let account = require_account(home)?;
    let unlocked = unlock_with_password(&account, prompt)?;
    new_session(home, &account, &unlocked)
}

fn require_account(home: &Home) -> Result<Account> {
    home.account()?
        .ok_or_else(|| anyhow!("aucun compte : `gv login --server https://… --email …`"))
}

fn unlock_with_password(account: &Account, prompt: &dyn Prompt) -> Result<gc::UnlockedAccount> {
    let password = prompt.password(&format!("Mot de passe maître ({}) : ", account.email))?;
    let lm = gc::prepare_login(&password, &account.kdf_salt, account.kdf)?;
    gc::unlock_account(
        &lm.stretched_key,
        &account.protected_user_key,
        &account.protected_private_key,
    )
    .map_err(|_| anyhow!("mot de passe maître incorrect"))
}

#[derive(Serialize, Deserialize)]
struct SessionKeys {
    #[serde(with = "guivault_protocol::b64")]
    user_key: Vec<u8>,
    #[serde(with = "guivault_protocol::b64")]
    private_key: Vec<u8>,
}

fn session_aad(account: &Account) -> Vec<u8> {
    format!("guivault/cli/session\0{}", account.user_id).into_bytes()
}

fn new_session(home: &Home, account: &Account, unlocked: &gc::UnlockedAccount) -> Result<String> {
    let key = gc::SymmetricKey::random();
    let keys = SessionKeys {
        user_key: unlocked.user_key.as_bytes().to_vec(),
        private_key: unlocked.keypair.private.to_bytes().to_vec(),
    };
    let blob = gc::seal(&key, &serde_json::to_vec(&keys)?, &session_aad(account))?;
    home.save_session(&SessionFile { blob })?;
    Ok(URL_SAFE_NO_PAD.encode(key.as_bytes()))
}

/// Le compte déverrouillé : par la clé de session (`GUIVAULT_SESSION`), ou
/// en demandant le mot de passe maître si l'on peut (`prompt`).
pub fn unlocked(
    home: &Home,
    session: Option<&str>,
    prompt: Option<&dyn Prompt>,
) -> Result<(Account, gc::UnlockedAccount)> {
    let account = require_account(home)?;
    if let Some(s) = session.filter(|s| !s.is_empty()) {
        let bytes = URL_SAFE_NO_PAD.decode(s.trim()).context("GUIVAULT_SESSION illisible")?;
        let key = gc::SymmetricKey::from_slice(&bytes).context("GUIVAULT_SESSION illisible")?;
        let file = home
            .session()?
            .ok_or_else(|| anyhow!("session fermée (`gv lock`) : `eval \"$(gv unlock)\"`"))?;
        let plain = gc::open(&key, &file.blob, &session_aad(&account))
            .map_err(|_| anyhow!("GUIVAULT_SESSION ne correspond plus à la session : `eval \"$(gv unlock)\"`"))?;
        let keys: SessionKeys = serde_json::from_slice(&plain)?;
        let private: [u8; 32] = keys.private_key.as_slice().try_into().context("session illisible")?;
        let private = gc::PrivateKey::from(private);
        let unlocked = gc::UnlockedAccount {
            user_key: gc::SymmetricKey::from_slice(&keys.user_key)?,
            keypair: gc::KeyPair {
                public: private.public_key(),
                private,
            },
        };
        return Ok((account, unlocked));
    }
    match prompt {
        Some(p) => {
            let unlocked = unlock_with_password(&account, p)?;
            Ok((account, unlocked))
        }
        None => bail!("verrouillé : `eval \"$(gv unlock)\"` (ou GUIVAULT_SESSION)"),
    }
}

pub fn logout(home: &Home) -> Result<()> {
    if let Some(mut account) = home.account()? {
        let api = Api::new(&account.server)?;
        if let Ok(access) = api.access_token(&mut account) {
            let _ = api.logout(&access);
        }
    }
    home.forget();
    Ok(())
}

// ─── Synchronisation ────────────────────────────────────────────────────────

/// Relit `/sync` et les items des vaults dont la révision a bougé. Sous le
/// verrou : un autre `gv` qui synchronise déjà → le cache tel quel.
pub fn sync(home: &Home, account: &mut Account) -> Result<Cache> {
    let Some(_lock) = home.try_sync_lock()? else {
        return home
            .cache()?
            .ok_or_else(|| anyhow!("synchronisation en cours dans un autre `gv` : réessayez"));
    };
    // Relu sous le verrou : un autre `gv` a pu faire tourner les jetons.
    if let Some(fresh) = home.account()? {
        *account = fresh;
    }
    let api = Api::new(&account.server)?;
    let access = api.access_token(account)?;
    home.save_account(account)?;
    let res = api.sync(&access)?;
    let mut previous = home.cache()?.unwrap_or_default();
    let mut items = HashMap::new();
    for v in &res.vaults {
        if let Some(stored) = previous.items.remove(&v.id)
            && stored.revision == v.revision
        {
            items.insert(v.id, stored);
            continue;
        }
        let page = api.items(&access, v.id)?;
        items.insert(
            v.id,
            VaultItems {
                revision: page.revision,
                items: page.items.into_iter().filter(|i| !i.deleted).collect(),
                manifest: page.manifest,
            },
        );
    }
    let cache = Cache {
        vaults: res.vaults,
        items,
        synced_at: Some(chrono::Utc::now()),
    };
    home.save_cache(&cache)?;
    Ok(cache)
}

/// Le cache, resynchronisé s'il a plus de `CACHE_MAX_AGE`. Serveur
/// injoignable : le cache tel quel, avec un avertissement.
pub fn cache(home: &Home, account: &mut Account) -> Result<(Cache, Option<String>)> {
    let current = home.cache()?;
    let fresh = current
        .as_ref()
        .and_then(|c| c.synced_at)
        .is_some_and(|at| chrono::Utc::now() - at < CACHE_MAX_AGE);
    if let Some(c) = current.clone().filter(|_| fresh) {
        return Ok((c, None));
    }
    match sync(home, account) {
        Ok(c) => Ok((c, None)),
        Err(e) => match current {
            Some(c) => {
                let when = c
                    .synced_at
                    .map(|t| t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string());
                Ok((
                    c,
                    Some(format!(
                        "{e} — lu dans le cache du {}",
                        when.unwrap_or_else(|| "?".into())
                    )),
                ))
            }
            None => Err(e),
        },
    }
}

// ─── Manifestes ─────────────────────────────────────────────────────────────

/// Les vaults du cache, déchiffrés et vérifiés contre leur manifeste
/// (`docs/MANIFESTE.md`) ; les compteurs lus sont retenus pour la prochaine
/// fois (seulement s'ils montent). Les écarts sont dans `warnings` et
/// `problems` : la lecture continue.
pub fn open(home: &Home, account: &Account, unlocked: &gc::UnlockedAccount, cache: &Cache) -> Result<Opened> {
    let mut seen = home.manifest_counters(&account.server)?;
    let opened = vault::open_with(unlocked, cache, &seen);
    let mut changed = false;
    for (id, counter) in &opened.counters {
        if seen.get(id).is_none_or(|s| s < counter) {
            seen.insert(*id, *counter);
            changed = true;
        }
    }
    if changed {
        home.save_manifest_counters(&account.server, &seen)?;
    }
    Ok(opened)
}

/// `gv sync --accept` : prendre acte de l'état des manifestes que sert le
/// serveur — les compteurs retenus d'ici deviennent les siens, même plus
/// bas (une sauvegarde restaurée). Les écarts d'éléments, eux, restent
/// jusqu'à ce qu'un membre qui écrit réécrive le manifeste (interface web).
pub fn accept_manifests(home: &Home, account: &Account, cache: &Cache) -> Result<()> {
    let counters = cache
        .items
        .iter()
        .filter_map(|(id, v)| v.manifest.as_ref().map(|m| (*id, m.revision)))
        .collect();
    home.save_manifest_counters(&account.server, &counters)
}

// ─── Références ─────────────────────────────────────────────────────────────

/// `gv://<vault>/<élément>[/<champ>]` — noms ou ids, `%20` pour une espace
/// ou un caractère réservé ; sans vault : `gv://<élément>`.
#[derive(Debug, PartialEq, Eq)]
pub struct SecretRef {
    pub vault: Option<String>,
    pub item: String,
    pub field: Option<String>,
}

pub fn parse_ref(s: &str) -> Result<SecretRef> {
    let rest = s
        .strip_prefix("gv://")
        .ok_or_else(|| anyhow!("« {s} » n'est pas une référence gv://"))?;
    let parts: Vec<String> = rest.split('/').map(percent_decode).collect::<Result<_>>()?;
    match parts.as_slice() {
        [item] if !item.is_empty() => Ok(SecretRef {
            vault: None,
            item: item.clone(),
            field: None,
        }),
        [vault, item] if !item.is_empty() => Ok(SecretRef {
            vault: Some(vault.clone()),
            item: item.clone(),
            field: None,
        }),
        [vault, item, field] if !item.is_empty() && !field.is_empty() => Ok(SecretRef {
            vault: Some(vault.clone()),
            item: item.clone(),
            field: Some(field.clone()),
        }),
        _ => bail!("« {s} » : attendu gv://<vault>/<élément>[/<champ>]"),
    }
}

fn percent_decode(s: &str) -> Result<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(b) = hex {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).context("référence : UTF-8 invalide")
}

/// La valeur d'une référence.
/// Ses références `{REF:…}` résolues ; une qui ne se résout pas dans le
/// champ lu est une erreur — un script ne doit pas recevoir `{REF:…}` pour
/// un mot de passe.
pub fn resolve(opened: &Opened, r: &SecretRef) -> Result<String> {
    let found = opened.find(r.vault.as_deref(), &r.item)?;
    let (entry, unresolved) = opened.for_use(found);
    let field = match &r.field {
        Some(f) => f.clone(),
        None => vault::default_field(&entry.kind)
            .ok_or_else(|| anyhow!("« {} » ({}) : précisez le champ à lire", entry.name, entry.kind))?
            .to_string(),
    };
    let value = vault::field(&entry, &field)?;
    if let Some(u) = unresolved.iter().find(|u| value.contains(&u.reference.token)) {
        bail!(vault::unresolved_text(&entry.name, u));
    }
    Ok(value)
}

/// Les variables d'environnement dont la valeur est une référence `gv://`,
/// remplacées par le secret (`gv run`). Les autres ne bougent pas.
pub fn resolve_env(opened: &Opened, env: &[(String, String)]) -> Result<Vec<(String, String)>> {
    env.iter()
        .filter(|(_, v)| v.starts_with("gv://"))
        .map(|(k, v)| {
            let value = resolve(opened, &parse_ref(v)?).with_context(|| format!("variable {k}"))?;
            Ok((k.clone(), value))
        })
        .collect()
}

/// Un fichier `.env` : `CLÉ=valeur`, lignes vides et `#` ignorées, guillemets
/// retirés, `export ` toléré.
pub fn parse_env_file(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let l = l.strip_prefix("export ").unwrap_or(l);
            let (k, v) = l.split_once('=')?;
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
                .unwrap_or(v);
            Some((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

// ─── Pièces jointes ─────────────────────────────────────────────────────────

/// Une pièce jointe telle que l'item la décrit (`docs/PIECES-JOINTES.md`) :
/// le fichier chiffré est sur le serveur, sa clé est ici.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AttachmentRef {
    pub id: uuid::Uuid,
    #[serde(default)]
    pub name: String,
    /// Taille en clair, en octets.
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mime: Option<String>,
    /// La clé du fichier, en base64.
    pub key: String,
}

/// Les pièces jointes d'un élément (celles qu'on ne sait pas lire sont
/// ignorées).
pub fn attachments(entry: &Entry) -> Vec<AttachmentRef> {
    vault::entity(&entry.payload)
        .and_then(|e| e.get("attachments"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| serde_json::from_value(a.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// La pièce jointe `wanted` (nom sans tenir compte de la casse, ou id) d'un
/// élément ; sans `wanted`, la seule qu'il a.
pub fn find_attachment(entry: &Entry, wanted: Option<&str>) -> Result<AttachmentRef> {
    let all = attachments(entry);
    let names = || all.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    match wanted {
        None => match all.as_slice() {
            [] => bail!("« {} » n'a pas de pièce jointe", entry.name),
            [one] => Ok(one.clone()),
            _ => bail!(
                "« {} » a {} pièces jointes ({}) : précisez laquelle",
                entry.name,
                all.len(),
                names()
            ),
        },
        Some(w) => {
            let w = w.to_lowercase();
            if let Some(a) = all.iter().find(|a| a.id.to_string() == w) {
                return Ok(a.clone());
            }
            let found: Vec<&AttachmentRef> = all.iter().filter(|a| a.name.to_lowercase() == w).collect();
            match found.as_slice() {
                [one] => Ok((*one).clone()),
                [] => bail!("« {} » n'a pas de pièce jointe « {w} » ({})", entry.name, names()),
                _ => bail!(
                    "« {} » a plusieurs pièces jointes « {w} » : précisez par l'id",
                    entry.name
                ),
            }
        }
    }
}

/// Un jeton d'accès, pris sous le verrou de synchronisation (le temps de
/// le rafraîchir s'il le faut : les jetons tournent à chaque usage).
fn access(home: &Home, account: &mut Account) -> Result<(Api, String)> {
    let api = Api::new(&account.server)?;
    let Some(_lock) = home.try_sync_lock()? else {
        bail!("synchronisation en cours dans un autre `gv` : réessayez");
    };
    if let Some(fresh) = home.account()? {
        *account = fresh;
    }
    let access = api.access_token(account)?;
    home.save_account(account)?;
    Ok((api, access))
}

/// Télécharge et déchiffre une pièce jointe du vault `vault`. Il faut le
/// serveur : les fichiers ne sont pas dans le cache.
pub fn download_attachment(
    home: &Home,
    account: &mut Account,
    vault: uuid::Uuid,
    a: &AttachmentRef,
) -> Result<Vec<u8>> {
    let key = base64::engine::general_purpose::STANDARD
        .decode(&a.key)
        .ok()
        .and_then(|k| gc::SymmetricKey::from_slice(&k).ok())
        .ok_or_else(|| anyhow!("« {} » : clé de pièce jointe illisible", a.name))?;
    let (api, access) = access(home, account)?;
    let count = gc::attachment_chunk_count(a.size);
    let mut out = Vec::with_capacity(a.size as usize);
    for i in 0..count {
        let sealed = api
            .attachment_chunk(&access, vault, a.id, i)
            .with_context(|| format!("« {} », morceau {}", a.name, i + 1))?;
        let plain = gc::open_attachment_chunk(&key, &a.id.to_string(), i, i + 1 == count, &sealed).map_err(|_| {
            anyhow!(
                "« {} » : le morceau {} ne s'ouvre pas (altéré, ou d'un autre fichier)",
                a.name,
                i + 1
            )
        })?;
        out.extend(plain);
    }
    if out.len() as u64 != a.size {
        bail!("« {} » : {} octets reçus au lieu de {}", a.name, out.len(), a.size);
    }
    Ok(out)
}

// ─── Écrire ─────────────────────────────────────────────────────────────────

/// Ce que `gv set` a fait.
#[derive(Debug, Default)]
pub struct SetOutcome {
    pub vault: String,
    pub item: String,
    /// Le champ écrit (celui par défaut s'il n'était pas donné).
    pub field: String,
    /// `false` : il avait déjà cette valeur, rien n'a été écrit.
    pub changed: bool,
    /// Un compte : ses copies réécrites (identifiants, hôtes du même vault).
    pub copies: usize,
    /// Les copies qui n'ont pas pu l'être : elles restent en arrière, et
    /// l'interface web le montre sur leur fiche.
    pub warnings: Vec<String>,
}

/// Écrit `value` dans un champ d'un élément existant (`gv set`), d'après ce
/// que sert le serveur à l'instant (jamais d'après le cache) :
///
/// - porte le manifeste du vault, et refuse un vault en écart (comme
///   l'interface web, tant qu'on n'en a pas pris acte) ;
/// - scelle un élément restreint sous sa clé propre, jamais celle du vault ;
/// - laisse le serveur juger des droits (rôle, règles de l'élément) ; un
///   lecteur est arrêté avant ;
/// - un élément protégé (`reprompt`) redemande le mot de passe maître :
///   sans `reprompt` (pas de terminal), il est refusé ;
/// - modifié entre-temps, l'élément est relu et le changement rejoué sur sa
///   version du serveur (il ne touche qu'un champ, comme `changeItem`) ;
/// - un compte réécrit ensuite ses copies.
pub fn set(
    home: &Home,
    account: &mut Account,
    unlocked: &gc::UnlockedAccount,
    r: &SecretRef,
    value: &str,
    reprompt: Option<&dyn Prompt>,
) -> Result<SetOutcome> {
    if value.is_empty() {
        bail!("valeur vide : rien n'est écrit (gv set ne vide pas un champ)");
    }
    let cache = sync(home, account)?;
    let opened = open(home, account, unlocked, &cache)?;
    let entry = opened.find(r.vault.as_deref(), &r.item)?;
    let field = match &r.field {
        Some(f) => f.clone(),
        None => vault::default_field(&entry.kind)
            .ok_or_else(|| anyhow!("« {} » ({}) : précisez le champ à écrire", entry.name, entry.kind))?
            .to_string(),
    };
    let (vault_id, item_id) = (opened.vaults[entry.vault].id, entry.id);
    let mut out = SetOutcome {
        vault: opened.vaults[entry.vault].name.clone(),
        item: entry.name.clone(),
        field: field.clone(),
        ..Default::default()
    };
    // Un champ ou une valeur refusés le sont avant qu'on demande quoi que ce
    // soit.
    vault::set_field(&entry.payload, &field, value, "")?;
    let confirmed = vault::is_reprompt(&entry.payload) && confirm_reprompt(account, &entry.name, reprompt)?;

    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let written = write_item(home, account, unlocked, vault_id, item_id, |p| {
        if vault::is_reprompt(p) && !confirmed {
            bail!("« {} » est devenu protégé entre-temps : relancez gv set", out.item);
        }
        vault::set_field(p, &field, value, &now)
    })?;
    out.changed = written.is_some();

    // Un compte : ses copies suivent (`syncLinked` de l'interface web).
    if let Some(p) = written.filter(|p| p["kind"] == "account") {
        let account_entity = vault::entity(&p).cloned().unwrap_or_default();
        let cache = sync(home, account)?;
        let opened = open(home, account, unlocked, &cache)?;
        let account_id = item_id.to_string();
        let copies: Vec<(Uuid, String)> = opened
            .entries
            .iter()
            .filter(|e| opened.vaults[e.vault].id == vault_id)
            .filter(|e| vault::linked_account_id(&e.payload) == Some(account_id.as_str()))
            .map(|e| (e.id, e.name.clone()))
            .collect();
        for (id, name) in copies {
            let res = write_item(home, account, unlocked, vault_id, id, |p| {
                // Détaché entre-temps : plus rien à faire.
                Ok(if vault::linked_account_id(p) == Some(account_id.as_str()) {
                    vault::with_account(p, &account_entity)
                } else {
                    None
                })
            });
            match res {
                Ok(Some(_)) => out.copies += 1,
                Ok(None) => {}
                Err(e) => out
                    .warnings
                    .push(format!("« {name} » garde l'ancienne copie du compte : {e:#}")),
            }
        }
    }
    // Le cache suit ; s'il ne peut pas, la prochaine lecture le relira.
    let _ = sync(home, account);
    Ok(out)
}

/// Les noms que la complétion propose (`gv __complete items|vaults`) : lus
/// dans le cache avec la session donnée, sans réseau ni invite. Rien sans
/// session ou sans cache.
pub fn completion_names(home: &Home, session: Option<&str>, what: &str) -> Vec<String> {
    let Some(session) = session else {
        return Vec::new();
    };
    let (Ok((_, unlocked)), Ok(Some(cache))) = (unlocked(home, Some(session), None), home.cache()) else {
        return Vec::new();
    };
    let opened = vault::open(&unlocked, &cache);
    let mut names: Vec<String> = match what {
        "items" => opened
            .entries
            .iter()
            .filter(|e| e.kind != "group" && e.kind != "icon")
            .map(|e| e.name.clone())
            .collect(),
        "vaults" => opened.vaults.iter().map(|v| v.name.clone()).collect(),
        _ => Vec::new(),
    };
    names.retain(|n| !n.is_empty() && !n.contains('\n'));
    names.sort();
    names.dedup();
    names
}

/// Ce que `create` a fait.
#[derive(Debug)]
pub struct CreateOutcome {
    pub vault: String,
    pub item: String,
    pub id: Uuid,
}

/// Crée un élément (`gv create`) : un secret vide du type voulu, comme les
/// formulaires de l'interface web le commencent, son nom, puis chaque
/// `(champ, valeur)` avec les noms de `gv set`. Dans le vault donné, sinon le
/// personnel ; à la racine (sans dossier). Une valeur vide est passée.
pub fn create(
    home: &Home,
    account: &mut Account,
    unlocked: &gc::UnlockedAccount,
    vault: Option<&str>,
    kind: &str,
    name: &str,
    fields: &[(String, String)],
) -> Result<CreateOutcome> {
    let name = name.trim();
    if name.is_empty() {
        bail!("un élément a un nom");
    }
    let id = Uuid::new_v4();
    let mut payload = vault::empty_payload(kind, id).ok_or_else(|| {
        anyhow!(
            "type « {kind} » inconnu : {} (les autres se créent depuis l'interface web)",
            vault::CREATABLE.join(", ")
        )
    })?;
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut set = |field: &str, value: &str| -> Result<()> {
        if !value.is_empty()
            && let Some(p) = vault::set_field(&payload, field, value, &now)?
        {
            payload = p;
        }
        Ok(())
    };
    set("name", name)?;
    // Un accès AWS avec une clé est un accès par clés (le formulaire part de
    // SSO), sauf s'il dit autre chose.
    let has = |f: &str| {
        fields
            .iter()
            .any(|(k, v)| !v.is_empty() && vault::same_field(kind, k, f))
    };
    if kind == "aws" && !has("auth-type") && (has("access-key-id") || has("secret-access-key")) {
        set("auth-type", "keys")?;
    }
    for (field, value) in fields {
        set(field, value)?;
    }
    let cache = sync(home, account)?;
    let opened = open(home, account, unlocked, &cache)?;
    let index = match vault {
        Some(v) => opened.find_vault(v)?,
        None => opened
            .vaults
            .iter()
            .position(|v| v.kind == guivault_protocol::VaultKind::Personal)
            .ok_or_else(|| anyhow!("pas de vault personnel : précisez --vault"))?,
    };
    let (vault_id, vault_name) = (opened.vaults[index].id, opened.vaults[index].name.clone());
    write(home, account, unlocked, vault_id, id, Op::Create(&payload))?;
    let _ = sync(home, account);
    Ok(CreateOutcome {
        vault: vault_name,
        item: name.to_string(),
        id,
    })
}

/// Envoie un élément à la corbeille (`gv delete`), comme « Supprimer » de
/// l'interface web : il se restaure de là pendant `GUIVAULT_TRASH_DAYS`
/// jours. Ses pièces jointes restent avec lui ; ce qui reprenait un compte
/// supprimé garde sa dernière copie. Rend (vault, nom).
pub fn delete(
    home: &Home,
    account: &mut Account,
    unlocked: &gc::UnlockedAccount,
    r: &SecretRef,
) -> Result<(String, String)> {
    let cache = sync(home, account)?;
    let opened = open(home, account, unlocked, &cache)?;
    let entry = opened.find(r.vault.as_deref(), &r.item)?;
    let (vault_id, vault_name, name) = (
        opened.vaults[entry.vault].id,
        opened.vaults[entry.vault].name.clone(),
        entry.name.clone(),
    );
    write(home, account, unlocked, vault_id, entry.id, Op::Delete)?;
    let _ = sync(home, account);
    Ok((vault_name, name))
}

fn confirm_reprompt(account: &Account, name: &str, prompt: Option<&dyn Prompt>) -> Result<bool> {
    let Some(p) = prompt else {
        bail!(
            "« {name} » est protégé (« Redemander le mot de passe maître ») : gv set le redemande sur le terminal, \
             et il n'y en a pas"
        );
    };
    unlock_with_password(account, p)
        .map_err(|_| anyhow!("« {name} » est protégé : mot de passe maître incorrect, rien n'est écrit"))?;
    Ok(true)
}

/// Les refus après lesquels on relit le serveur et on recommence : quelqu'un
/// a écrit entre notre lecture et notre écriture.
const RETRY_ON: &[&str] = &["revision_mismatch", "manifest_conflict", "manifest_required"];

/// Écrit un item d'après sa version du serveur : `edit` reçoit le payload
/// déchiffré et rend le nouveau (`None` : rien à faire). Rend ce qui a été
/// écrit. Sur un conflit, relit et rejoue `edit` (trois essais).
fn write_item(
    home: &Home,
    account: &mut Account,
    unlocked: &gc::UnlockedAccount,
    vault_id: Uuid,
    item_id: Uuid,
    edit: impl Fn(&Value) -> Result<Option<Value>>,
) -> Result<Option<Value>> {
    write(home, account, unlocked, vault_id, item_id, Op::Edit(&edit))
}

/// Ce que `write` fait d'un item.
enum Op<'a> {
    /// Le modifier d'après sa version du serveur.
    Edit(&'a dyn Fn(&Value) -> Result<Option<Value>>),
    /// Le créer : il ne doit pas exister.
    Create(&'a Value),
    /// L'envoyer à la corbeille.
    Delete,
}

/// Une écriture d'item comme l'interface web la fait : d'après ce que sert
/// le serveur à l'instant, rôle et manifeste vérifiés avant, manifeste du
/// vault porté avec l'écriture, clé propre d'un élément restreint ; relue
/// et rejouée sur un conflit (trois essais).
fn write(
    home: &Home,
    account: &mut Account,
    unlocked: &gc::UnlockedAccount,
    vault_id: Uuid,
    item_id: Uuid,
    op: Op,
) -> Result<Option<Value>> {
    let vid = vault_id.to_string();
    let iid = item_id.to_string();
    let mut attempt = 0;
    loop {
        attempt += 1;
        let cache = sync(home, account)?;
        let opened = open(home, account, unlocked, &cache)?;
        let v = cache
            .vaults
            .iter()
            .find(|v| v.id == vault_id)
            .ok_or_else(|| anyhow!("ce vault n'est plus accessible"))?;
        let vault_name = opened
            .vaults
            .iter()
            .find(|o| o.id == vault_id)
            .map_or_else(|| vid.clone(), |o| o.name.clone());
        if !v.role.can_write_items() {
            bail!("vault « {vault_name} » : lecture seule (rôle {})", v.role.as_str());
        }
        if opened.problems.iter().any(|(id, _)| *id == vault_id) {
            bail!(
                "vault « {vault_name} » : il ne correspond pas à son manifeste — rien n'y est écrit d'ici tant \
                 qu'on n'en a pas pris acte depuis l'interface web"
            );
        }
        let entry = opened
            .entries
            .iter()
            .find(|e| e.id == item_id && opened.vaults[e.vault].id == vault_id);
        let stored = cache
            .items
            .get(&vault_id)
            .ok_or_else(|| anyhow!("vault « {vault_name} » : items absents du cache"))?;
        let item = stored.items.iter().find(|i| i.id == item_id);
        let gone = || anyhow!("l'élément {iid} n'est plus dans « {vault_name} » (supprimé ou déplacé ?)");
        // Le nouveau contenu (`None` pour une suppression) et la version
        // qu'il remplace.
        let (payload, base) = match &op {
            Op::Edit(edit) => {
                let (entry, item) = entry.zip(item).ok_or_else(gone)?;
                let Some(payload) = edit(&entry.payload)? else {
                    return Ok(None);
                };
                (Some(payload), Some(item))
            }
            Op::Create(payload) => {
                if item.is_some() {
                    // Écrit par l'essai précédent, dont la réponse s'est perdue.
                    if attempt > 1 && entry.is_some_and(|e| &e.payload == *payload) {
                        return Ok(Some((*payload).clone()));
                    }
                    bail!("l'élément {iid} existe déjà dans « {vault_name} »");
                }
                (Some((*payload).clone()), None)
            }
            Op::Delete => (None, Some(item.ok_or_else(gone)?)),
        };
        let name = entry.map_or_else(|| iid.clone(), |e| e.name.clone());
        let vault_key = gc::unwrap_vault_key(unlocked, &vid, &v.wrapped_vault_key)?.key;
        let ciphertext = match &payload {
            None => None,
            Some(payload) => {
                // Lecture restreinte (`docs/DROITS.md`) : sa clé propre, jamais
                // celle du vault, que tous les membres ont. Un item créé ici
                // ne l'est pas.
                let item_key = match base.map(|i| (i.restricted, &i.item_key)) {
                    None | Some((false, _)) => None,
                    Some((true, None)) => {
                        bail!("« {name} » : élément à lecture restreinte, vous n'en êtes pas lecteur")
                    }
                    Some((true, Some(w))) => Some(gc::unwrap_item_key(unlocked, &vid, &iid, w)?.key),
                };
                let item_type = payload["kind"].as_str().unwrap_or_default();
                Some(gc::seal_item(
                    item_key.as_ref().unwrap_or(&vault_key),
                    &vid,
                    &iid,
                    item_type,
                    &serde_json::to_vec(payload)?,
                )?)
            }
        };
        // Le manifeste servi avec ces items, plus (ou moins) cet item
        // (`docs/MANIFESTE.md`). Sans manifeste servi, on écrit sans : si le
        // vault en a reçu un entre-temps, le serveur refuse
        // (`manifest_required`) et on relit.
        let manifest = match &stored.manifest {
            None => None,
            Some(m) => {
                let current = gc::open_manifest(&vault_key, &vid, &m.ciphertext)
                    .map_err(|_| anyhow!("vault « {vault_name} » : manifeste illisible, rien n'est écrit"))?;
                if current.counter != m.revision {
                    bail!("vault « {vault_name} » : manifeste incohérent, rien n'est écrit");
                }
                let mut next = current.next(m.revision);
                match &ciphertext {
                    Some(ct) => next.put(&iid, ct),
                    None => next.remove(&iid),
                }
                Some((next.counter, gc::seal_manifest(&vault_key, &vid, &next)?, m.revision))
            }
        };
        let manifest_write = manifest
            .as_ref()
            .map(|(_, ciphertext, base)| guivault_protocol::ManifestWrite {
                ciphertext: ciphertext.clone(),
                base_revision: *base,
            });
        let (api, access) = access(home, account)?;
        let sent = match (&payload, ciphertext) {
            (Some(payload), Some(ciphertext)) => api
                .put_item(
                    &access,
                    vault_id,
                    item_id,
                    &guivault_protocol::PutItemRequest {
                        item_type: payload["kind"].as_str().unwrap_or_default().to_string(),
                        ciphertext,
                        base_revision: base.map(|i| i.revision),
                        manifest: manifest_write,
                    },
                )
                .map(|_| ()),
            _ => api.delete_item(
                &access,
                vault_id,
                item_id,
                &guivault_protocol::DeleteItemRequest {
                    manifest: manifest_write,
                },
            ),
        };
        match sent {
            Ok(()) => {
                if let Some((counter, _, _)) = manifest {
                    let mut seen = home.manifest_counters(&account.server)?;
                    if seen.get(&vault_id).is_none_or(|s| *s < counter) {
                        seen.insert(vault_id, counter);
                        home.save_manifest_counters(&account.server, &seen)?;
                    }
                }
                return Ok(payload);
            }
            Err(e) if api::refused_code(&e).is_some_and(|c| RETRY_ON.contains(&c)) => {
                if attempt >= 3 {
                    bail!("« {name} » change sans cesse sur le serveur : réessayez ({e})");
                }
            }
            Err(e) => return Err(e),
        }
    }
}

// ─── Générer (`gv set --generate`) ──────────────────────────────────────────

/// Longueur par défaut, comme le générateur de l'interface web
/// (`DEFAULT_PASSWORD` dans `web/src/lib/generator.ts`).
pub const GENERATED_LENGTH: usize = 20;

const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &str = "0123456789";
const SYMBOLS: &str = "!@#$%^&*()-_=+[]{};:,.<>?/~";

/// Un entier uniforme dans `[0, n)`, depuis le CSPRNG de l'OS, sans biais
/// de modulo (rejet).
fn random_below(n: usize) -> usize {
    let n = n as u64;
    assert!(n > 0 && n <= 1 << 32);
    let limit = (1u64 << 32) - ((1u64 << 32) % n);
    loop {
        let b = gc::random_bytes(4);
        let x = u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        if x < limit {
            return (x % n) as usize;
        }
    }
}

/// Un mot de passe comme celui du générateur web : minuscules, majuscules,
/// chiffres (et symboles), au moins un de chaque classe, le reste dans leur
/// union, puis mélangé. Longueur bornée à 4…128.
pub fn generate_password(length: usize, symbols: bool) -> String {
    let mut classes = vec![LOWER, UPPER, DIGITS];
    if symbols {
        classes.push(SYMBOLS);
    }
    let length = length.clamp(4, 128);
    let pick = |alphabet: &str| alphabet.as_bytes()[random_below(alphabet.len())] as char;
    let all: String = classes.concat();
    let mut out: Vec<char> = classes.iter().map(|c| pick(c)).collect();
    while out.len() < length {
        out.push(pick(&all));
    }
    for i in (1..out.len()).rev() {
        out.swap(i, random_below(i + 1));
    }
    out.into_iter().collect()
}

// ─── AWS et Git ─────────────────────────────────────────────────────────────

/// La sortie attendue d'un `credential_process` AWS pour un accès du coffre
/// par clés (`authType: keys`) — par son nom, son id ou une référence.
pub fn aws_credential_process(opened: &Opened, target: &str) -> Result<String> {
    let r = if target.starts_with("gv://") {
        parse_ref(target)?
    } else {
        SecretRef {
            vault: None,
            item: target.to_string(),
            field: None,
        }
    };
    let (entry, unresolved) = opened.for_use(opened.find(r.vault.as_deref(), &r.item)?);
    if let Some(u) = unresolved.first() {
        bail!(vault::unresolved_text(&entry.name, u));
    }
    if entry.kind != "aws" {
        bail!("« {} » n'est pas un accès AWS ({})", entry.name, entry.kind);
    }
    let aws = vault::entity(&entry.payload).cloned().unwrap_or(Value::Null);
    if aws["authType"].as_str() == Some("sso") {
        bail!(
            "« {} » est un accès SSO : `aws sso login`, pas de credential_process",
            entry.name
        );
    }
    let id = aws["accessKeyId"].as_str().filter(|s| !s.is_empty());
    let secret = aws["secretAccessKey"].as_str().filter(|s| !s.is_empty());
    let (Some(id), Some(secret)) = (id, secret) else {
        bail!("« {} » : clé d'accès incomplète", entry.name);
    };
    Ok(serde_json::json!({ "Version": 1, "AccessKeyId": id, "SecretAccessKey": secret }).to_string())
}

// ─── SSH : répondre aux questions de ssh (`gv ssh`) ──────────────────────────

/// Ce que ssh demande, d'après le texte de sa question (formats d'OpenSSH :
/// `user@hôte's password: `, et `(user@hôte) <question du serveur>` pour
/// l'authentification interactive, où vivent les codes 2FA).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SshPrompt {
    Password { user: String, host: String },
    Code { user: String, host: String },
}

pub fn parse_ssh_prompt(prompt: &str) -> Option<SshPrompt> {
    if let Some(rest) = prompt
        .strip_suffix("'s password: ")
        .or_else(|| prompt.strip_suffix("'s password:"))
        && let Some((user, host)) = rest.rsplit_once('@')
    {
        return Some(SshPrompt::Password {
            user: user.to_string(),
            host: host.to_string(),
        });
    }
    let inner = prompt.strip_prefix('(')?;
    let (who, question) = inner.split_once(") ")?;
    let (user, host) = who.rsplit_once('@')?;
    let (user, host) = (user.to_string(), host.to_string());
    let q = question.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| q.contains(w));
    // « One-time password (OATH) » (pam_oath) est un code : les marqueurs
    // d'un code à usage unique d'abord, puis le mot de passe, puis « code ».
    if any(&[
        "one-time",
        "one time",
        "otp",
        "verification",
        "2fa",
        "authenticator",
        "oath",
    ]) {
        return Some(SshPrompt::Code { user, host });
    }
    if any(&["password", "mot de passe"]) {
        return Some(SshPrompt::Password { user, host });
    }
    any(&["code", "token", "jeton"]).then_some(SshPrompt::Code { user, host })
}

/// La réponse de `gv` à une question de ssh, et d'où elle vient.
#[derive(Debug)]
pub struct SshAnswer {
    pub value: String,
    /// L'élément qui la donne.
    pub item: String,
    /// « mot de passe » ou « code 2FA ».
    pub what: &'static str,
}

/// Le nom d'hôte d'une URI d'identifiant (`ssh://bastion.example:2222`,
/// `https://…`, ou `hôte[:port]` sans schéma), sans le port.
fn uri_hostname(u: &str) -> Option<String> {
    let parsed = if u.contains("://") {
        url::Url::parse(u)
    } else {
        url::Url::parse(&format!("ssh://{u}"))
    };
    parsed.ok()?.host_str().map(str::to_lowercase)
}

/// Répond à une question de ssh avec le coffre : le mot de passe d'un hôte
/// (`host`, son adresse et son utilisateur) ou d'un identifiant dont une
/// URI a cet hôte ; le code TOTP du moment d'un identifiant de cet hôte.
/// L'utilisateur doit correspondre, sauf élément sans utilisateur. Le
/// premier par nom ; `None` : rien dans le coffre, ssh demande lui-même.
pub fn ssh_answer(opened: &Opened, prompt: &SshPrompt) -> Result<Option<SshAnswer>> {
    let (user, host, code) = match prompt {
        SshPrompt::Password { user, host } => (user, host.to_lowercase(), false),
        SshPrompt::Code { user, host } => (user, host.to_lowercase(), true),
    };
    let same_user = |u: &Value| u.as_str().is_none_or(|u| u.is_empty() || u == user);
    let mut hosts: Vec<(String, String)> = Vec::new();
    let mut logins: Vec<(String, String)> = Vec::new();
    for e in &opened.entries {
        let (e, _) = opened.for_use(e);
        let Some(ent) = vault::entity(&e.payload) else { continue };
        match e.kind.as_str() {
            "host" if !code => {
                let password = e.payload["secrets"]["password"].as_str().unwrap_or_default();
                if ent["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(&host))
                    && same_user(&ent["username"])
                    && !password.is_empty()
                {
                    hosts.push((e.name.clone(), password.to_string()));
                }
            }
            "login" => {
                let matches = ent["uris"].as_array().is_some_and(|us| {
                    us.iter()
                        .filter_map(|u| u["uri"].as_str())
                        .any(|u| uri_hostname(u).as_deref() == Some(host.as_str()))
                });
                let field = if code { "totp" } else { "password" };
                let value = ent[field].as_str().unwrap_or_default();
                if matches && same_user(&ent["username"]) && !value.is_empty() {
                    logins.push((e.name.clone(), value.to_string()));
                }
            }
            _ => {}
        }
    }
    hosts.sort();
    logins.sort();
    let Some((item, value)) = hosts.into_iter().chain(logins).next() else {
        return Ok(None);
    };
    Ok(Some(if code {
        SshAnswer {
            value: vault::totp_now(&value)?,
            item,
            what: "code 2FA",
        }
    } else {
        SshAnswer {
            value,
            item,
            what: "mot de passe",
        }
    }))
}

/// `git credential get` : l'identifiant du coffre dont une URI correspond à
/// l'hôte demandé (et au protocole, et à l'utilisateur s'il est donné).
/// `None` : rien — Git passe au helper suivant, ou demande.
pub fn git_credential(opened: &Opened, input: &str) -> Option<String> {
    let attrs: HashMap<&str, &str> = input.lines().filter_map(|l| l.split_once('=')).collect();
    let host = attrs.get("host")?.to_lowercase();
    let protocol = attrs.get("protocol").map(|p| p.to_lowercase());
    let user = attrs.get("username").copied();
    // Les identifiants tels qu'on s'en sert : références résolues.
    let logins: Vec<vault::Entry> = opened
        .entries
        .iter()
        .filter(|e| e.kind == "login")
        .map(|e| opened.for_use(e).0)
        .collect();
    let mut candidates: Vec<(&str, &str, &str)> = logins
        .iter()
        .filter_map(|e| {
            let l = vault::entity(&e.payload)?;
            let matches = l["uris"].as_array()?.iter().filter_map(|u| u["uri"].as_str()).any(|u| {
                // Sans schéma (« hôte:port »), `Url::parse` prendrait l'hôte
                // pour un schéma : on l'ajoute d'abord.
                let parsed = if u.contains("://") {
                    url::Url::parse(u)
                } else {
                    url::Url::parse(&format!("https://{u}"))
                };
                parsed.is_ok_and(|p| {
                    let h = match p.port() {
                        Some(port) => format!("{}:{port}", p.host_str().unwrap_or_default()),
                        None => p.host_str().unwrap_or_default().to_string(),
                    };
                    h.eq_ignore_ascii_case(&host)
                        && (protocol.is_none() || !u.contains("://") || protocol.as_deref() == Some(p.scheme()))
                })
            });
            let username = l["username"].as_str().unwrap_or_default();
            let password = l["password"].as_str().filter(|p| !p.is_empty())?;
            (matches && user.is_none_or(|u| u == username)).then_some((e.name.as_str(), username, password))
        })
        .collect();
    candidates.sort_by(|a, b| a.0.cmp(b.0));
    let (_, username, password) = candidates.first()?;
    Some(format!("username={username}\npassword={password}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_prompts_as_openssh_writes_them() {
        let pw = |u: &str, h: &str| SshPrompt::Password {
            user: u.into(),
            host: h.into(),
        };
        let code = |u: &str, h: &str| SshPrompt::Code {
            user: u.into(),
            host: h.into(),
        };
        assert_eq!(
            parse_ssh_prompt("alice@bastion.example's password: "),
            Some(pw("alice", "bastion.example"))
        );
        assert_eq!(
            parse_ssh_prompt("(alice@10.0.0.4) Password: "),
            Some(pw("alice", "10.0.0.4"))
        );
        assert_eq!(
            parse_ssh_prompt("(bob@b.example) Verification code: "),
            Some(code("bob", "b.example"))
        );
        assert_eq!(
            parse_ssh_prompt("(bob@b.example) One-time password (OATH) for `bob': "),
            Some(code("bob", "b.example"))
        );
        assert_eq!(
            parse_ssh_prompt("(bob@b.example) Passcode or option (1-3): "),
            Some(code("bob", "b.example"))
        );
        assert_eq!(
            parse_ssh_prompt("Enter passphrase for key '/home/a/.ssh/id_ed25519': "),
            None
        );
        assert_eq!(
            parse_ssh_prompt("Are you sure you want to continue connecting (yes/no/[fingerprint])? "),
            None
        );
        assert_eq!(parse_ssh_prompt("(bob@b.example) Favourite colour? "), None);
        assert_eq!(
            uri_hostname("ssh://Bastion.example:2222").as_deref(),
            Some("bastion.example")
        );
        assert_eq!(
            uri_hostname("gitlab.corp.example:8443").as_deref(),
            Some("gitlab.corp.example")
        );
    }

    #[test]
    fn ssh_answers_from_hosts_then_logins() {
        let entry = |kind: &str, name: &str, payload: Value| vault::Entry {
            vault: 0,
            id: Uuid::new_v4(),
            kind: kind.into(),
            name: name.into(),
            payload,
        };
        let opened = Opened {
            vaults: vec![vault::OpenVault {
                id: Uuid::new_v4(),
                name: "Personnel".into(),
                kind: guivault_protocol::VaultKind::Personal,
            }],
            entries: vec![
                entry(
                    "login",
                    "Bastion web",
                    serde_json::json!({ "kind": "login", "login": { "id": "l", "name": "Bastion web",
                        "username": "", "password": "web-pass", "uris": [{ "uri": "ssh://bastion.example:2222" }],
                        "totp": "JBSWY3DPEHPK3PXP" } }),
                ),
                entry(
                    "host",
                    "Bastion",
                    serde_json::json!({ "kind": "host", "host": { "id": "h", "label": "Bastion",
                        "address": "Bastion.example", "username": "ops" }, "secrets": { "password": "host-pass" } }),
                ),
            ],
            warnings: vec![],
            problems: vec![],
            counters: Default::default(),
        };
        let ask = |p: &str| ssh_answer(&opened, &parse_ssh_prompt(p).unwrap()).unwrap();
        let a = ask("ops@bastion.example's password: ").unwrap();
        assert_eq!((a.value.as_str(), a.item.as_str()), ("host-pass", "Bastion"));
        // Un autre utilisateur : l'hôte est à « ops », l'identifiant à tous.
        assert_eq!(ask("root@bastion.example's password: ").unwrap().value, "web-pass");
        let code = ask("(root@bastion.example) Verification code: ").unwrap();
        assert_eq!((code.value.len(), code.what), (6, "code 2FA"));
        assert!(ask("ops@ailleurs.example's password: ").is_none());
    }

    #[test]
    fn generated_passwords_have_every_class() {
        for _ in 0..50 {
            let p = generate_password(GENERATED_LENGTH, true);
            assert_eq!(p.chars().count(), GENERATED_LENGTH);
            for class in [LOWER, UPPER, DIGITS, SYMBOLS] {
                assert!(p.chars().any(|c| class.contains(c)), "{p} sans {class}");
            }
            let p = generate_password(8, false);
            assert!(p.chars().all(|c| c.is_ascii_alphanumeric()), "{p}");
        }
        assert_eq!(generate_password(1, true).len(), 4);
        assert_eq!(generate_password(1000, true).len(), 128);
    }

    #[test]
    fn refs_parse_with_and_without_vault_and_field() {
        assert_eq!(
            parse_ref("gv://GitHub").unwrap(),
            SecretRef {
                vault: None,
                item: "GitHub".into(),
                field: None
            }
        );
        assert_eq!(
            parse_ref("gv://Équipe%20infra/Base%20prod/password").unwrap(),
            SecretRef {
                vault: Some("Équipe infra".into()),
                item: "Base prod".into(),
                field: Some("password".into())
            }
        );
        assert!(parse_ref("gv://").is_err());
        assert!(parse_ref("https://x").is_err());
        assert!(parse_ref("gv://a/b/c/d").is_err());
    }

    #[test]
    fn env_files() {
        let env = parse_env_file("# commentaire\nexport A=1\nB=\"gv://V/I\"\n\nC='x y'\n");
        assert_eq!(
            env,
            vec![
                ("A".into(), "1".into()),
                ("B".into(), "gv://V/I".into()),
                ("C".into(), "x y".into())
            ]
        );
    }
}
