//! Les vaults déchiffrés, un élément retrouvé par son nom ou son id, et un
//! de ses champs. Les items sont le JSON de l'interface web et de Guiterm
//! (`{ "kind": "login", "login": { … } }`, voir `docs/ITEMS.md`) : lus
//! génériquement, pour que tout type et tout champ se lise sans que `gv`
//! ait à les connaître un par un.
use anyhow::{Result, anyhow, bail};
use guivault_crypto as gc;
use guivault_items::references as refs;
use guivault_protocol::{Vault, VaultKind};
use serde_json::Value;
use std::collections::HashMap;
use uuid::Uuid;

use crate::store::Cache;

pub struct OpenVault {
    pub id: Uuid,
    pub name: String,
    pub kind: VaultKind,
}

pub struct Entry {
    pub vault: usize,
    pub id: Uuid,
    pub kind: String,
    pub name: String,
    pub payload: Value,
}

pub struct Opened {
    pub vaults: Vec<OpenVault>,
    pub entries: Vec<Entry>,
    /// Ce qui ne s'est pas ouvert (un vault, un item), et les écarts aux
    /// manifestes : dit sur la sortie d'erreur, sans arrêter le reste.
    pub warnings: Vec<String>,
    /// Les écarts au manifeste, par vault (`docs/MANIFESTE.md`). `gv` ne
    /// fait que lire : il avertit, il ne bloque rien.
    pub problems: Vec<(Uuid, gc::ManifestProblem)>,
    /// Les compteurs de manifeste lus et cohérents, à retenir (`seen`).
    pub counters: HashMap<Uuid, i64>,
}

/// Déchiffre le cache avec le compte déverrouillé, sans compteurs vus.
pub fn open(account: &gc::UnlockedAccount, cache: &Cache) -> Opened {
    open_with(account, cache, &HashMap::new())
}

/// Déchiffre le cache et vérifie chaque vault contre son manifeste ; `seen` :
/// le plus grand compteur vu d'ici pour chaque vault.
pub fn open_with(account: &gc::UnlockedAccount, cache: &Cache, seen: &HashMap<Uuid, i64>) -> Opened {
    let mut out = Opened {
        vaults: Vec::new(),
        entries: Vec::new(),
        warnings: Vec::new(),
        problems: Vec::new(),
        counters: HashMap::new(),
    };
    let mut vaults: Vec<&Vault> = cache.vaults.iter().collect();
    vaults.sort_by_key(|v| v.kind != VaultKind::Personal);
    for v in vaults {
        let vid = v.id.to_string();
        let key = match gc::unwrap_vault_key(account, &vid, &v.wrapped_vault_key) {
            Ok(k) => k.key,
            Err(e) => {
                out.warnings.push(format!("vault {} illisible : {e}", v.id));
                continue;
            }
        };
        let name = gc::open_vault_name(&key, &vid, &v.name_enc).unwrap_or_else(|_| {
            if v.kind == VaultKind::Personal {
                "Personnel"
            } else {
                "(nom illisible)"
            }
            .to_string()
        });
        let index = out.vaults.len();
        let stored = cache.items.get(&v.id);
        let live: Vec<(String, &[u8])> = stored
            .map(|x| x.items.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|i| !i.deleted)
            .map(|i| (i.id.to_string(), i.ciphertext.as_slice()))
            .collect();
        let served = stored
            .and_then(|x| x.manifest.as_ref())
            .map(|m| (m.revision, m.ciphertext.as_slice()));
        let verified = gc::verify_manifest(
            &key,
            &vid,
            served,
            live.iter().map(|(id, ct)| (id.as_str(), *ct)),
            seen.get(&v.id).copied(),
        );
        if let (Some(m), Some((revision, _))) = (&verified.manifest, served)
            && m.counter == revision
        {
            out.counters.insert(v.id, m.counter);
        }
        out.vaults.push(OpenVault {
            id: v.id,
            name,
            kind: v.kind,
        });
        for it in stored.map(|x| x.items.as_slice()).unwrap_or_default() {
            if it.deleted {
                continue;
            }
            // Lecture restreinte (`docs/DROITS.md`) : la clé propre de
            // l'élément, si l'on en est lecteur ; sinon il n'est pas pour nous.
            let item_key = match (it.restricted, &it.item_key) {
                (false, _) => None,
                (true, None) => continue,
                (true, Some(wrapped)) => match gc::unwrap_item_key(account, &vid, &it.id.to_string(), wrapped) {
                    Ok(k) => Some(k.key),
                    Err(e) => {
                        out.warnings.push(format!("item {} : clé illisible ({e})", it.id));
                        continue;
                    }
                },
            };
            let payload = gc::open_item(
                item_key.as_ref().unwrap_or(&key),
                &vid,
                &it.id.to_string(),
                &it.item_type,
                &it.ciphertext,
            )
            .map_err(|e| e.to_string())
            .and_then(|p| serde_json::from_slice::<Value>(&p).map_err(|e| e.to_string()));
            match payload {
                Ok(payload) if payload["kind"] == it.item_type.as_str() => {
                    let name = entity(&payload)
                        .and_then(|e| e.get("name").or_else(|| e.get("label")))
                        .and_then(Value::as_str)
                        .unwrap_or("(sans nom)")
                        .to_string();
                    out.entries.push(Entry {
                        vault: index,
                        id: it.id,
                        kind: it.item_type.clone(),
                        name,
                        payload,
                    });
                }
                Ok(_) => out
                    .warnings
                    .push(format!("item {} : contenu incohérent avec son type", it.id)),
                Err(e) => out.warnings.push(format!("item {} illisible : {e}", it.id)),
            }
        }
        if !verified.problems.is_empty() {
            let vault_name = out.vaults[index].name.clone();
            let name_of = |id: &str| {
                out.entries
                    .iter()
                    .find(|e| e.vault == index && e.id.to_string() == id)
                    .map(|e| e.name.clone())
            };
            let mut lines: Vec<String> = verified
                .problems
                .iter()
                .map(|p| format!("vault « {vault_name} » : {}", problem_text(p, name_of)))
                .collect();
            lines.push(format!(
                "vault « {vault_name} » : il ne correspond pas à son manifeste — soit sa base a été restaurée, soit \
                 le serveur est compromis. Vérifiez ces éléments avant de vous y fier ; prenez-en acte depuis \
                 l'interface web (ou `gv sync --accept` pour une version du manifeste qui a reculé)."
            ));
            out.warnings.extend(lines);
            out.problems.extend(verified.problems.into_iter().map(|p| (v.id, p)));
        }
    }
    out
}

/// Le texte d'un écart, avec le nom de l'élément quand on le connaît — les
/// mêmes mots que `problemText` dans l'interface web.
fn problem_text(p: &gc::ManifestProblem, name_of: impl Fn(&str) -> Option<String>) -> String {
    let item = |id: &str| name_of(id).map_or_else(|| format!("l'élément {id}"), |n| format!("« {n} »"));
    match p {
        gc::ManifestProblem::Unexpected { item_id } => format!(
            "{} n'est pas dans le manifeste (ajouté hors des clients, ou revenu après suppression)",
            item(item_id)
        ),
        gc::ManifestProblem::Altered { item_id } => format!(
            "{} n'est pas la version annoncée par le manifeste (une ancienne version rejouée ?)",
            item(item_id)
        ),
        gc::ManifestProblem::Withheld { item_id } => {
            format!("{} est dans le manifeste mais le serveur ne le sert pas", item(item_id))
        }
        other => other.to_string(),
    }
}

/// L'objet de l'entité dans le payload : `login`, `apiKey`, `connection`…
pub fn entity(payload: &Value) -> Option<&Value> {
    let key = match payload["kind"].as_str()? {
        "api-key" => "apiKey",
        "sql-connection" => "connection",
        other => other,
    };
    payload.get(key)
}

impl Opened {
    fn vault_matches(&self, index: usize, wanted: &str) -> bool {
        let v = &self.vaults[index];
        let w = wanted.to_lowercase();
        v.id.to_string() == w
            || v.name.to_lowercase() == w
            || (v.kind == VaultKind::Personal && matches!(w.as_str(), "personal" | "personnel" | "perso"))
    }

    /// L'élément tel qu'on s'en sert : ses références `{REF:…}` résolues
    /// parmi les éléments ouverts **de son vault** (`docs/ITEMS.md`,
    /// « Références entre champs »), comme l'interface web. Jamais pour
    /// écrire : `gv set` garde la référence. Ce qui ne se résout pas reste
    /// tel quel, et est rendu à côté.
    pub fn for_use(&self, e: &Entry) -> (Entry, Vec<refs::Unresolved>) {
        let pool: Vec<&Value> = self
            .entries
            .iter()
            .filter(|x| x.vault == e.vault)
            .map(|x| &x.payload)
            .collect();
        let r = refs::resolve_payload(&e.payload, &pool);
        let entry = Entry {
            vault: e.vault,
            id: e.id,
            kind: e.kind.clone(),
            name: e.name.clone(),
            payload: r.payload,
        };
        (entry, r.unresolved)
    }

    /// Un vault par son nom (sans tenir compte de la casse) ou son id.
    pub fn find_vault(&self, wanted: &str) -> Result<usize> {
        (0..self.vaults.len())
            .find(|&i| self.vault_matches(i, wanted))
            .ok_or_else(|| anyhow!("aucun vault « {wanted} »"))
    }

    /// Un élément par son id, ou son nom (sans tenir compte de la casse),
    /// dans un vault donné ou partout. Plusieurs de même nom : l'erreur les
    /// nomme, avec leur vault, pour choisir par l'id.
    pub fn find(&self, vault: Option<&str>, item: &str) -> Result<&Entry> {
        if let Some(v) = vault
            && !(0..self.vaults.len()).any(|i| self.vault_matches(i, v))
        {
            bail!("aucun vault « {v} »");
        }
        let wanted = item.to_lowercase();
        let found: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| vault.is_none_or(|v| self.vault_matches(e.vault, v)))
            .filter(|e| e.kind != "group" && e.kind != "icon")
            .filter(|e| e.id.to_string() == wanted || e.name.to_lowercase() == wanted)
            .collect();
        match found.as_slice() {
            [one] => Ok(one),
            [] => Err(anyhow!(
                "aucun élément « {item} »{}",
                vault.map(|v| format!(" dans « {v} »")).unwrap_or_default()
            )),
            many => {
                let list: Vec<String> = many
                    .iter()
                    .map(|e| {
                        format!(
                            "  {}  {} ({}, vault « {} »)",
                            e.id, e.name, e.kind, self.vaults[e.vault].name
                        )
                    })
                    .collect();
                bail!(
                    "plusieurs éléments « {item} » — précisez par l'id :\n{}",
                    list.join("\n")
                )
            }
        }
    }
}

/// Une référence qui ne se résout pas, dite.
pub fn unresolved_text(name: &str, u: &refs::Unresolved) -> String {
    let token = &u.reference.token;
    match u.reason {
        refs::Reason::Cycle => format!("« {name} » : référence circulaire {token}"),
        refs::Reason::Depth => format!("« {name} » : références trop imbriquées {token}"),
        refs::Reason::Missing => format!("« {name} » : référence sans cible dans son vault {token}"),
    }
}

/// Les types que `gv create` sait commencer.
pub const CREATABLE: &[&str] = &["login", "note", "card", "identity", "aws", "api-key", "account"];

/// Un secret vide, tel que les formulaires de l'interface web le commencent
/// (`emptyPayload` dans `web/src/lib/items.ts`) ; `None` pour un autre type.
pub fn empty_payload(kind: &str, id: Uuid) -> Option<Value> {
    let base = |extra: Value| {
        let mut e = serde_json::json!({ "id": id, "name": "", "groupId": null, "tags": [] });
        e.as_object_mut()
            .expect("objet")
            .extend(extra.as_object().expect("objet").clone());
        e
    };
    let (key, entity) = match kind {
        "login" => (
            "login",
            base(
                serde_json::json!({ "username": "", "password": "", "uris": [], "totp": null,
                "passkeys": [], "passwordHistory": [] }),
            ),
        ),
        "note" => ("note", base(serde_json::json!({ "content": "" }))),
        "card" => (
            "card",
            base(
                serde_json::json!({ "cardholderName": "", "brand": "", "number": "", "expMonth": "",
                "expYear": "", "code": "" }),
            ),
        ),
        "identity" => (
            "identity",
            base(
                serde_json::json!({ "title": "", "firstName": "", "middleName": "", "lastName": "",
                "username": "", "company": "", "ssn": "", "passportNumber": "", "licenseNumber": "",
                "email": "", "phone": "", "address1": "", "address2": "", "address3": "", "city": "",
                "state": "", "postalCode": "", "country": "" }),
            ),
        ),
        "aws" => (
            "aws",
            base(
                serde_json::json!({ "authType": "sso", "ssoSessionName": "", "ssoStartUrl": "",
                "ssoRegion": "", "accessKeyId": "", "secretAccessKey": "", "mfaSerial": "", "region": "",
                "profiles": [] }),
            ),
        ),
        "api-key" => (
            "apiKey",
            base(
                serde_json::json!({ "service": "", "url": "", "keyId": "", "secret": "", "scopes": "",
                "expiresAt": "" }),
            ),
        ),
        "account" => (
            "account",
            base(serde_json::json!({ "username": "", "password": "", "passwordHistory": [] })),
        ),
        _ => return None,
    };
    Some(serde_json::json!({ "kind": kind, key: entity }))
}

/// Le secret d'un élément qu'on crée (`gv create` le lit sur l'entrée
/// standard ou le tire au hasard) ; `None` : rien de secret par défaut.
pub fn secret_field(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "login" | "account" => "password",
        "api-key" => "secret",
        "aws" => "secret-access-key",
        "note" => "content",
        "card" => "number",
        _ => return None,
    })
}

/// Le nom d'un champ ramené à une forme unique (alias de `gv set`,
/// kebab-case ou camelCase), pour comparer deux noms.
fn canonical_field(kind: &str, name: &str) -> String {
    let f = name.to_lowercase();
    let alias = match (kind, f.as_str()) {
        ("login" | "account", "user" | "login") => "username",
        ("login" | "account", "pass") => "password",
        ("login", "url") => "uri",
        ("api-key", "key" | "password") => "secret",
        ("aws", "secret") => "secretaccesskey",
        ("note", "notes" | "text") => "content",
        _ => "",
    };
    if alias.is_empty() {
        kebab_to_camel(&f).to_lowercase()
    } else {
        alias.to_string()
    }
}

/// Deux noms désignent le même champ d'un élément de ce type.
pub fn same_field(kind: &str, a: &str, b: &str) -> bool {
    canonical_field(kind, a) == canonical_field(kind, b)
}

/// Le champ lu quand on n'en demande pas : le secret de l'élément.
pub fn default_field(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "login" | "account" | "host" | "sql-connection" => "password",
        "api-key" => "secret",
        "aws" => "secret-access-key",
        "note" => "content",
        "card" => "number",
        "key" => "private-key",
        "snippet" => "command",
        "identity" => "email",
        _ => return None,
    })
}

/// Un champ d'un élément. D'abord les noms usuels (`password`, `username`,
/// `totp`, `uri`…), puis n'importe quel champ de l'entité en kebab-case
/// (`access-key-id` → `accessKeyId`), puis ses champs personnalisés par
/// leur nom.
pub fn field(e: &Entry, name: &str) -> Result<String> {
    let f = name.to_lowercase();
    let p = &e.payload;
    let ent = entity(p).ok_or_else(|| anyhow!("« {} » : contenu sans entité", e.name))?;
    let text = |v: &Value| -> Option<String> {
        match v {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    };
    let special: Option<Option<String>> = match (e.kind.as_str(), f.as_str()) {
        (_, "id") => Some(Some(e.id.to_string())),
        (_, "name") => Some(Some(e.name.clone())),
        ("login" | "account", "user" | "login") => Some(text(&ent["username"])),
        ("login" | "account", "pass") => Some(text(&ent["password"])),
        ("login", "uri" | "url") => Some(ent["uris"].get(0).and_then(|u| text(&u["uri"]))),
        ("login", "totp" | "code" | "otp") => Some(match text(&ent["totp"]) {
            Some(secret) => Some(totp_now(&secret)?),
            None => None,
        }),
        ("host", "password") => Some(text(&p["secrets"]["password"])),
        ("host", "passphrase") => Some(text(&p["secrets"]["passphrase"])),
        ("host", "user") => Some(text(&ent["username"])),
        ("host", "host") => Some(text(&ent["address"])),
        ("sql-connection", "password") => Some(text(&p["password"])),
        ("key", "private-key" | "content") => Some(text(&p["content"])),
        ("key", "passphrase") => Some(text(&p["passphrase"])),
        ("api-key", "key" | "password") => Some(text(&ent["secret"])),
        ("aws", "secret") => Some(text(&ent["secretAccessKey"])),
        ("card", "cvv" | "cvc") => Some(text(&ent["code"])),
        ("note", "notes" | "text") => Some(text(&ent["content"])),
        _ => None,
    };
    if let Some(v) = special {
        return v.ok_or_else(|| anyhow!("« {} » : champ « {name} » vide", e.name));
    }
    let camel = kebab_to_camel(&f);
    if let Some(v) = ent
        .as_object()
        .and_then(|o| o.iter().find(|(k, _)| k.to_lowercase() == camel.to_lowercase()))
        .map(|(_, v)| v)
    {
        return text(v).ok_or_else(|| anyhow!("« {} » : champ « {name} » vide ou non textuel", e.name));
    }
    if let Some(v) = ent["fields"].as_array().and_then(|fs| {
        fs.iter()
            .find(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    }) {
        return text(&v["value"]).ok_or_else(|| anyhow!("« {} » : champ « {name} » vide", e.name));
    }
    bail!("« {} » ({}) n'a pas de champ « {name} »", e.name, e.kind)
}

// ─── Écrire un champ (`gv set`) ─────────────────────────────────────────────

/// Les anciens mots de passe gardés par un identifiant ou un compte, comme
/// les formulaires de l'interface web (`PASSWORD_HISTORY_MAX`).
pub const PASSWORD_HISTORY_MAX: usize = 10;

/// Les champs qui ne s'écrivent pas par `gv set` : la structure de l'élément
/// (identité, dossier, compte relié, protection, type d'hôte) et ce qui
/// n'est pas une valeur simple.
const NOT_WRITABLE: &[&str] = &[
    "id",
    "groupId",
    "accountId",
    "reprompt",
    "favorite",
    "kind",
    "tags",
    "fields",
    "uris",
    "attachments",
    "passkeys",
    "passwordHistory",
    "autoType",
    "favicon",
];

/// L'élément est protégé par « Redemander le mot de passe maître ».
pub fn is_reprompt(payload: &Value) -> bool {
    entity(payload).is_some_and(|e| e["reprompt"] == Value::Bool(true))
}

/// Le compte enregistré (`account`) que reprend un identifiant ou un hôte.
pub fn linked_account_id(payload: &Value) -> Option<&str> {
    match payload["kind"].as_str()? {
        "login" | "host" => entity(payload)?["accountId"].as_str().filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// Où va la valeur dans le payload.
enum Slot {
    /// Une clé de l'entité ; `create` : elle peut ne pas y être encore.
    Entity { key: String, create: bool },
    /// Une clé à côté de l'entité (`secrets.password` d'un hôte, `content`
    /// d'une clé, `password` d'une connexion SQL).
    Outside(&'static [&'static str]),
    /// La première URI d'un identifiant.
    FirstUri,
    /// Un champ personnalisé, par sa place dans `fields`.
    Custom(usize),
}

/// Le payload avec le champ `name` à `value` — mêmes noms que [`field`] —,
/// ou `None` s'il l'a déjà. Le reste du JSON ne bouge pas (champs inconnus
/// compris). Le mot de passe d'un identifiant ou d'un compte passe dans son
/// historique, comme depuis l'interface web ; `now` : la date de ce
/// changement (ISO 8601). La copie d'un compte (`accountId`) ne s'écrit pas
/// ici : c'est le compte qui change, ses copies suivent.
pub fn set_field(payload: &Value, name: &str, value: &str, now: &str) -> Result<Option<Value>> {
    let kind = payload["kind"].as_str().unwrap_or_default().to_string();
    let ent = entity(payload).ok_or_else(|| anyhow!("contenu sans entité"))?;
    let label = ent
        .get("name")
        .or_else(|| ent.get("label"))
        .and_then(Value::as_str)
        .unwrap_or("(sans nom)")
        .to_string();
    let f = name.to_lowercase();
    let entity_key = |key: &str| Slot::Entity {
        key: key.to_string(),
        create: true,
    };
    let slot = match (kind.as_str(), f.as_str()) {
        (_, "id") => bail!("l'id d'un élément ne change pas"),
        (_, "name") => entity_key(if ent.get("name").is_none() && ent.get("label").is_some() {
            "label"
        } else {
            "name"
        }),
        ("login" | "account", "user" | "login" | "username") => entity_key("username"),
        ("login" | "account", "pass" | "password") => entity_key("password"),
        ("login", "uri" | "url") => Slot::FirstUri,
        ("login", "totp" | "code" | "otp") => {
            totp_now(value)
                .map_err(|e| anyhow!("« {label} » : {e} (attendu : un secret base32 ou une URI otpauth://)"))?;
            entity_key("totp")
        }
        ("host", "password") => Slot::Outside(&["secrets", "password"]),
        ("host", "passphrase") => Slot::Outside(&["secrets", "passphrase"]),
        ("host", "user" | "username") => entity_key("username"),
        ("host", "host" | "address") => entity_key("address"),
        ("sql-connection", "password") => Slot::Outside(&["password"]),
        ("key", "private-key" | "content") => Slot::Outside(&["content"]),
        ("key", "passphrase") => Slot::Outside(&["passphrase"]),
        ("api-key", "key" | "password" | "secret") => entity_key("secret"),
        ("aws", "secret" | "secret-access-key") => entity_key("secretAccessKey"),
        ("card", "cvv" | "cvc") => entity_key("code"),
        ("note", "notes" | "text" | "content") => entity_key("content"),
        ("login" | "card" | "identity" | "aws" | "api-key" | "account", "notes") => entity_key("notes"),
        _ => {
            let camel = kebab_to_camel(&f).to_lowercase();
            let existing = ent
                .as_object()
                .and_then(|o| o.keys().find(|k| k.to_lowercase() == camel))
                .cloned();
            let custom = ent["fields"].as_array().and_then(|fs| {
                fs.iter()
                    .position(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
            });
            match (existing, custom) {
                (Some(key), _) => Slot::Entity { key, create: false },
                (None, Some(i)) => Slot::Custom(i),
                (None, None) => bail!("« {label} » ({kind}) n'a pas de champ « {name} » : gv set n'en crée pas"),
            }
        }
    };
    if let Slot::Entity { key, .. } = &slot
        && NOT_WRITABLE.contains(&key.as_str())
    {
        bail!("« {label} » : « {name} » se change depuis l'interface web, pas par gv set");
    }
    let copies_account = match (&slot, kind.as_str()) {
        (Slot::Entity { key, .. }, "login") => key == "username" || key == "password",
        (Slot::Entity { key, .. }, "host") => key == "username",
        (Slot::Outside(path), "host") => *path == ["secrets", "password"],
        _ => false,
    };
    if copies_account && linked_account_id(payload).is_some() {
        bail!(
            "« {label} » reprend un compte enregistré, dont il garde la copie : modifiez le compte lui-même \
             (gv set gv://<vault>/<compte>/{f}), ses copies suivent"
        );
    }

    let mut out = payload.clone();
    let ent_name = entity_name(&kind);
    let target: &mut Value = match &slot {
        Slot::Entity { key, create } => {
            let obj = out[ent_name]
                .as_object_mut()
                .ok_or_else(|| anyhow!("« {label} » : contenu sans entité"))?;
            if !create && !obj.contains_key(key) {
                bail!("« {label} » n'a pas de champ « {name} »");
            }
            obj.entry(key.clone()).or_insert(Value::Null)
        }
        Slot::Outside(path) => {
            let mut v = &mut out;
            for p in path.iter() {
                if v.is_null() {
                    *v = Value::Object(Default::default());
                }
                v = v
                    .as_object_mut()
                    .ok_or_else(|| anyhow!("« {label} » : contenu inattendu"))?
                    .entry(p.to_string())
                    .or_insert(Value::Null);
            }
            v
        }
        Slot::FirstUri => {
            let uris = &mut out[ent_name]["uris"];
            if !uris.is_array() {
                *uris = Value::Array(vec![]);
            }
            let list = uris.as_array_mut().expect("tableau");
            if list.is_empty() {
                list.push(serde_json::json!({ "uri": "" }));
            }
            &mut list[0]["uri"]
        }
        Slot::Custom(i) => &mut out[ent_name]["fields"][*i]["value"],
    };
    let new = match &*target {
        Value::Null | Value::String(_) => Value::String(value.to_string()),
        Value::Number(_) => {
            let n = value.trim();
            n.parse::<i64>()
                .map(Value::from)
                .or_else(|_| n.parse::<f64>().map(Value::from))
                .map_err(|_| anyhow!("« {label} » : « {name} » attend un nombre"))?
        }
        Value::Bool(_) => match value.trim() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => bail!("« {label} » : « {name} » attend true ou false"),
        },
        Value::Array(_) | Value::Object(_) => {
            bail!("« {label} » : « {name} » n'est pas une valeur simple, il se change depuis l'interface web")
        }
    };
    if *target == new {
        return Ok(None);
    }
    let old = std::mem::replace(target, new);
    let password = matches!(&slot, Slot::Entity { key, .. } if key == "password");
    if password
        && matches!(kind.as_str(), "login" | "account")
        && let Some(old) = old.as_str().filter(|s| !s.is_empty())
    {
        let ent = &mut out[ent_name];
        let mut history = ent["passwordHistory"].as_array().cloned().unwrap_or_default();
        history.insert(0, serde_json::json!({ "password": old, "changedAt": now }));
        history.truncate(PASSWORD_HISTORY_MAX);
        ent["passwordHistory"] = Value::Array(history);
    }
    Ok(Some(out))
}

/// La clé de l'entité dans le payload d'un type (voir [`entity`]).
fn entity_name(kind: &str) -> &str {
    match kind {
        "api-key" => "apiKey",
        "sql-connection" => "connection",
        other => other,
    }
}

/// Un identifiant ou un hôte relié au compte `account` (l'entité du
/// payload `account`), avec sa copie à jour ; `None` s'il l'est déjà. Même
/// règle que `withAccount` (`web/src/lib/accounts.ts`) : un compte protégé
/// protège ce qui le reprend ; un hôte ne garde le mot de passe que s'il
/// s'en sert.
pub fn with_account(payload: &Value, account: &Value) -> Option<Value> {
    let mut out = payload.clone();
    let username = account["username"].clone();
    let password = account["password"].clone();
    match payload["kind"].as_str()? {
        "login" => {
            let l = out["login"].as_object_mut()?;
            l.insert("username".into(), username);
            l.insert("password".into(), password);
            if account["reprompt"] == Value::Bool(true) {
                l.insert("reprompt".into(), Value::Bool(true));
            }
        }
        "host" => {
            out["host"].as_object_mut()?.insert("username".into(), username);
            if payload["host"]["auth"].as_str() == Some("password") {
                if !out["secrets"].is_object() {
                    out["secrets"] = Value::Object(Default::default());
                }
                out["secrets"]["password"] = password;
            }
        }
        _ => return None,
    }
    (out != *payload).then_some(out)
}

fn kebab_to_camel(s: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in s.chars() {
        if c == '-' || c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// Le code TOTP du moment : une URI `otpauth://` ou un secret base32 nu,
/// comme l'interface web les enregistre.
pub fn totp_now(secret: &str) -> Result<String> {
    use totp_rs::{Algorithm, Secret, TOTP};
    let totp = if secret.starts_with("otpauth://") {
        TOTP::from_url_unchecked(secret).map_err(|e| anyhow!("URI TOTP invalide : {e}"))?
    } else {
        let bytes = Secret::Encoded(secret.replace([' ', '-'], "").to_uppercase())
            .to_bytes()
            .map_err(|e| anyhow!("secret TOTP invalide : {e:?}"))?;
        TOTP::new_unchecked(Algorithm::SHA1, 6, 1, 30, bytes, None, String::new())
    };
    totp.generate_current().map_err(|e| anyhow!("horloge : {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_payloads_read_as_client_items() {
        for kind in CREATABLE {
            let id = Uuid::new_v4();
            let p = empty_payload(kind, id).unwrap();
            let item = guivault_items::SecretItem::from_json(p.to_string().as_bytes()).unwrap();
            assert_eq!((item.item_type(), item.id()), (*kind, id));
            assert_eq!(entity(&p).unwrap()["tags"], json!([]));
        }
        assert!(empty_payload("host", Uuid::new_v4()).is_none());
        assert!(same_field("login", "pass", "password") && same_field("aws", "secretAccessKey", "secret-access-key"));
        assert!(!same_field("login", "username", "password"));
    }

    fn entry(payload: Value) -> Entry {
        let kind = payload["kind"].as_str().unwrap().to_string();
        Entry {
            vault: 0,
            id: Uuid::nil(),
            name: "X".into(),
            kind,
            payload,
        }
    }

    #[test]
    fn fields_by_usual_name_by_camel_case_and_custom_fields() {
        let login = entry(json!({ "kind": "login", "login": {
            "name": "GitHub", "username": "alice", "password": "s3cret",
            "uris": [{ "uri": "https://github.com" }], "totp": "JBSWY3DPEHPK3PXP",
            "fields": [{ "name": "Recovery", "value": "abcd", "type": "hidden" }]
        }}));
        assert_eq!(field(&login, "password").unwrap(), "s3cret");
        assert_eq!(field(&login, "user").unwrap(), "alice");
        assert_eq!(field(&login, "uri").unwrap(), "https://github.com");
        assert_eq!(field(&login, "recovery").unwrap(), "abcd");
        assert_eq!(field(&login, "totp").unwrap().len(), 6);
        assert!(field(&login, "nope").is_err());

        let aws = entry(json!({ "kind": "aws", "aws": { "accessKeyId": "AKIA", "secretAccessKey": "wJal" } }));
        assert_eq!(field(&aws, "access-key-id").unwrap(), "AKIA");
        assert_eq!(field(&aws, default_field("aws").unwrap()).unwrap(), "wJal");

        let host = entry(
            json!({ "kind": "host", "host": { "label": "db", "username": "root" }, "secrets": { "password": "pw" } }),
        );
        assert_eq!(field(&host, "password").unwrap(), "pw");
        let api = entry(json!({ "kind": "api-key", "apiKey": { "keyId": "pk", "secret": "sk" } }));
        assert_eq!(field(&api, "key-id").unwrap(), "pk");
        assert_eq!(field(&api, default_field("api-key").unwrap()).unwrap(), "sk");
        let account = entry(json!({ "kind": "account", "account": { "username": "jdupont", "password": "ldap" } }));
        assert_eq!(field(&account, "user").unwrap(), "jdupont");
        assert_eq!(field(&account, default_field("account").unwrap()).unwrap(), "ldap");
    }

    const NOW: &str = "2026-12-04T12:00:00.000Z";

    #[test]
    fn set_field_changes_one_value_and_keeps_the_rest() {
        let login = json!({ "kind": "login", "login": {
            "id": "1", "name": "GitHub", "username": "alice", "password": "old",
            "uris": [{ "uri": "https://github.com", "match": "host" }],
            "fields": [{ "name": "Recovery", "value": "abcd", "type": "hidden" }],
            "passwordHistory": [], "futureField": { "x": 1 }
        }, "futureTop": true });
        let out = set_field(&login, "password", "new", NOW).unwrap().unwrap();
        assert_eq!(out["login"]["password"], "new");
        assert_eq!(
            out["login"]["passwordHistory"],
            json!([{ "password": "old", "changedAt": NOW }])
        );
        assert_eq!(out["login"]["futureField"], json!({ "x": 1 }));
        assert_eq!(out["futureTop"], true);
        // La même valeur : rien à écrire.
        assert!(set_field(&out, "password", "new", NOW).unwrap().is_none());

        let out = set_field(&login, "uri", "https://github.example", NOW)
            .unwrap()
            .unwrap();
        assert_eq!(
            out["login"]["uris"],
            json!([{ "uri": "https://github.example", "match": "host" }])
        );
        let out = set_field(&login, "recovery", "efgh", NOW).unwrap().unwrap();
        assert_eq!(out["login"]["fields"][0]["value"], "efgh");
        let out = set_field(&login, "notes", "texte", NOW).unwrap().unwrap();
        assert_eq!(out["login"]["notes"], "texte");
        assert!(set_field(&login, "totp", "pas du base32 !", NOW).is_err());
        let out = set_field(&login, "totp", "JBSWY3DPEHPK3PXP", NOW).unwrap().unwrap();
        assert_eq!(out["login"]["totp"], "JBSWY3DPEHPK3PXP");

        // Ni la structure, ni ce qui n'existe pas, ni une valeur composée.
        for f in ["id", "group-id", "reprompt", "password-history", "nope"] {
            assert!(set_field(&login, f, "x", NOW).is_err(), "{f}");
        }
        let host = json!({ "kind": "host", "host": { "id": "2", "label": "db", "port": 22, "auth": "password" } });
        let out = set_field(&host, "port", "2222", NOW).unwrap().unwrap();
        assert_eq!(out["host"]["port"], 2222);
        assert!(set_field(&host, "port", "vingt-deux", NOW).is_err());
        let out = set_field(&host, "password", "pw", NOW).unwrap().unwrap();
        assert_eq!(out["secrets"]["password"], "pw");
        let out = set_field(&host, "name", "db2", NOW).unwrap().unwrap();
        assert_eq!(out["host"]["label"], "db2");
    }

    #[test]
    fn a_copy_of_an_account_follows_the_account() {
        let account =
            json!({ "id": "a", "name": "LDAP", "username": "jdupont", "password": "ldap-2", "reprompt": true });
        let login = json!({ "kind": "login", "login": { "id": "1", "name": "Intranet", "accountId": "a",
            "username": "jdupont", "password": "ldap-1" } });
        assert!(set_field(&login, "password", "x", NOW).is_err());
        assert!(set_field(&login, "notes", "x", NOW).is_ok());
        let out = with_account(&login, &account).unwrap();
        assert_eq!(out["login"]["password"], "ldap-2");
        assert_eq!(out["login"]["reprompt"], true);
        assert!(with_account(&out, &account).is_none());

        let host = json!({ "kind": "host", "host": { "id": "2", "label": "srv", "accountId": "a", "auth": "key" } });
        let out = with_account(&host, &account).unwrap();
        assert_eq!(out["host"]["username"], "jdupont");
        assert!(out.get("secrets").is_none());
        assert!(set_field(&host, "password", "x", NOW).is_err());
    }

    #[test]
    fn totp_from_base32_or_otpauth() {
        let a = totp_now("JBSWY3DPEHPK3PXP").unwrap();
        let b = totp_now("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&issuer=x").unwrap();
        assert_eq!(a, b);
    }
}
