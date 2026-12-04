//! Le contenu en clair des items « secrets » d'un vault — ce que l'interface
//! web (`web/src/lib/types.ts`) écrit et ce que Guiterm lira le jour où il
//! les affichera. Le serveur ne voit jamais ces structures : elles voyagent
//! chiffrées sous la clé du vault (`guivault-crypto::seal_item`), avec
//! `kind` pour `item_type`.
//!
//! Même convention que les entités de Guiterm
//! (`termius_core::guivault::entity::Payload`) : JSON en camelCase, enveloppe
//! `{ "kind": "login", "login": { … } }`, `groupId` pour le dossier (un
//! item `group` de Guiterm), `tags`. Modelé sur les types de Bitwarden pour
//! que l'import et l'export soient sans perte.
//!
//! **Tolérance** : tout champ absent prend sa valeur par défaut, tout champ
//! inconnu est conservé dans `extra` et réécrit tel quel — un client ancien
//! ne perd pas ce qu'un client récent a ajouté. Les fixtures de
//! `tests/web-items.json` sont écrites par les tests du web
//! (`GUIVAULT_WRITE_VECTORS=1 npx vitest run`) : c'est ce qui tient les deux
//! implémentations ensemble.
//!
//! Intégration Guiterm (voir `docs/ITEMS.md`) : ajouter à son `Payload` les
//! variantes `Login`, `Note`, `Card`, `Identity`, … en déléguant à ces types,
//! ou déserialiser d'abord ici pour tout `kind` qu'il ne connaît pas.
pub mod references;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

pub const TYPE_LOGIN: &str = "login";
pub const TYPE_NOTE: &str = "note";
pub const TYPE_CARD: &str = "card";
pub const TYPE_IDENTITY: &str = "identity";
pub const TYPE_AWS: &str = "aws";
pub const TYPE_API_KEY: &str = "api-key";
pub const TYPE_ACCOUNT: &str = "account";

/// Une pièce jointe telle que l'item la décrit (`guivault_crypto::attachment`
/// pour le fichier lui-même).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileAttachment {
    pub id: Uuid,
    #[serde(default)]
    pub name: String,
    /// Taille en clair, en octets.
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    /// La clé du fichier, en base64.
    pub key: String,
}

/// Un champ libre ajouté à n'importe quel secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomField {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub r#type: FieldType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldType {
    #[default]
    Text,
    Hidden,
    Boolean,
}

/// Comment une URI enregistrée se compare à celle d'une page (même sens
/// que Bitwarden).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UriMatch {
    Domain,
    Host,
    StartsWith,
    Exact,
    Regex,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginUri {
    #[serde(default)]
    pub uri: String,
    #[serde(default)]
    pub r#match: Option<UriMatch>,
}

/// Une passkey (WebAuthn) rattachée à un identifiant — le format
/// `fido2Credentials` de Bitwarden. `key_value` est la clé privée (PKCS#8,
/// base64) : c'est le secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Passkey {
    pub credential_id: String,
    #[serde(default)]
    pub key_type: String,
    #[serde(default)]
    pub key_algorithm: String,
    #[serde(default)]
    pub key_curve: String,
    pub key_value: String,
    pub rp_id: String,
    #[serde(default)]
    pub rp_name: Option<String>,
    #[serde(default)]
    pub user_handle: String,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub user_display_name: Option<String>,
    #[serde(default)]
    pub counter: u64,
    #[serde(default)]
    pub discoverable: bool,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasswordHistoryEntry {
    pub password: String,
    pub changed_at: String,
}

/// Ce que tous les secrets ont en commun. Aplati dans chaque type (`serde
/// flatten`) : le JSON n'a pas de sous-objet `base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretBase {
    pub id: Uuid,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    /// Redemander le mot de passe maître avant d'afficher, copier, remplir
    /// ou modifier ce secret. Un garde de l'interface, pas du chiffrement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reprompt: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<CustomField>>,
    /// Les pièces jointes : le fichier chiffré est sur le serveur, sa clé
    /// n'est qu'ici (`docs/PIECES-JOINTES.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<FileAttachment>>,
    /// Une icône choisie : de la banque de Guiterm, ou l'id d'un item `icon`
    /// du vault — la même convention que `icon` d'un hôte ou d'un dossier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Les champs que cette version ne connaît pas, conservés tels quels.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    #[serde(flatten)]
    pub base: SecretBase,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub uris: Vec<LoginUri>,
    /// Une URI `otpauth://` ou un secret base32 nu.
    #[serde(default)]
    pub totp: Option<String>,
    #[serde(default)]
    pub passkeys: Vec<Passkey>,
    #[serde(default)]
    pub password_history: Vec<PasswordHistoryEntry>,
    /// La saisie automatique de l'application (`web/src/lib/autotype.ts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_type: Option<AutoType>,
    /// Le compte enregistré ([`Account`], même vault) dont `username` et
    /// `password` sont la copie. La copie fait foi pour remplir : un client
    /// qui ignore les comptes lit l'identifiant comme avant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid>,
    /// L'icône du site : une image PNG de 64 px au plus, en URL
    /// `data:image/png;base64,…` (`web/src/lib/siteIcon.ts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
}

/// Comment l'application tape un identifiant dans une autre fenêtre, à la
/// KeePass : sa séquence, et les fenêtres où le raccourci global le propose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoType {
    /// `Some(false)` : jamais tapé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<AutoTypeWindow>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Un motif de titre de fenêtre (`*` = n'importe quoi, sans casse), et la
/// séquence à y taper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoTypeWindow {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    #[serde(flatten)]
    pub base: SecretBase,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    #[serde(flatten)]
    pub base: SecretBase,
    #[serde(default)]
    pub cardholder_name: String,
    #[serde(default)]
    pub brand: String,
    #[serde(default)]
    pub number: String,
    #[serde(default)]
    pub exp_month: String,
    #[serde(default)]
    pub exp_year: String,
    #[serde(default)]
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    #[serde(flatten)]
    pub base: SecretBase,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub middle_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub ssn: String,
    #[serde(default)]
    pub passport_number: String,
    #[serde(default)]
    pub license_number: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub address1: String,
    #[serde(default)]
    pub address2: String,
    #[serde(default)]
    pub address3: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub postal_code: String,
    #[serde(default)]
    pub country: String,
}

/// Un profil AWS : une section `[profile …]` de `~/.aws/config` (le
/// `AwsProfile` de Guiterm).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsProfileEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub role_name: String,
    #[serde(default)]
    pub region: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AwsAuthType {
    /// Une session IAM Identity Center et ses profils.
    #[default]
    Sso,
    /// Des clés d'accès IAM.
    Keys,
}

/// Un accès AWS : de quoi réécrire `~/.aws/config` (et `credentials`) sur
/// un autre poste — ce que le panneau AWS de Guiterm configure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsAccess {
    #[serde(flatten)]
    pub base: SecretBase,
    #[serde(default)]
    pub auth_type: AwsAuthType,
    /// Le bloc `[sso-session <nom>]` (le `AwsSsoSession` de Guiterm).
    #[serde(default)]
    pub sso_session_name: String,
    #[serde(default)]
    pub sso_start_url: String,
    #[serde(default)]
    pub sso_region: String,
    #[serde(default)]
    pub access_key_id: String,
    /// Le secret des clés d'accès.
    #[serde(default)]
    pub secret_access_key: String,
    #[serde(default)]
    pub mfa_serial: String,
    /// Région par défaut des profils qui n'en ont pas.
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub profiles: Vec<AwsProfileEntry>,
}

/// Une clé d'API, un jeton, un couple client ID / secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKey {
    #[serde(flatten)]
    pub base: SecretBase,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub url: String,
    /// La partie publique (identifiant de clé, client ID).
    #[serde(default)]
    pub key_id: String,
    /// Le secret.
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub scopes: String,
    /// `AAAA-MM-JJ`, vide si aucune.
    #[serde(default)]
    pub expires_at: String,
}

/// Un compte enregistré (LDAP, compte de service) : un utilisateur et un mot
/// de passe que des identifiants ([`Login::account_id`]) et des hôtes
/// (`accountId` de l'hôte Guiterm) du même vault reprennent en copie ;
/// l'interface web réécrit les copies quand il change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    #[serde(flatten)]
    pub base: SecretBase,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub password_history: Vec<PasswordHistoryEntry>,
}

/// L'enveloppe d'un item secret : `kind` est l'`item_type` du serveur.
// `large_enum_variant` : une identité pèse plus qu'une note, et alors ?
// Ces valeurs vivent le temps d'un chiffrement, jamais en tableau.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SecretItem {
    Login {
        login: Login,
    },
    Note {
        note: Note,
    },
    Card {
        card: Card,
    },
    Identity {
        identity: Identity,
    },
    Aws {
        aws: AwsAccess,
    },
    ApiKey {
        #[serde(rename = "apiKey")]
        api_key: ApiKey,
    },
    Account {
        account: Account,
    },
}

impl SecretItem {
    pub fn item_type(&self) -> &'static str {
        match self {
            SecretItem::Login { .. } => TYPE_LOGIN,
            SecretItem::Note { .. } => TYPE_NOTE,
            SecretItem::Card { .. } => TYPE_CARD,
            SecretItem::Identity { .. } => TYPE_IDENTITY,
            SecretItem::Aws { .. } => TYPE_AWS,
            SecretItem::ApiKey { .. } => TYPE_API_KEY,
            SecretItem::Account { .. } => TYPE_ACCOUNT,
        }
    }

    pub fn is_secret_type(item_type: &str) -> bool {
        matches!(
            item_type,
            TYPE_LOGIN | TYPE_NOTE | TYPE_CARD | TYPE_IDENTITY | TYPE_AWS | TYPE_API_KEY | TYPE_ACCOUNT
        )
    }

    pub fn base(&self) -> &SecretBase {
        match self {
            SecretItem::Login { login } => &login.base,
            SecretItem::Note { note } => &note.base,
            SecretItem::Card { card } => &card.base,
            SecretItem::Identity { identity } => &identity.base,
            SecretItem::Aws { aws } => &aws.base,
            SecretItem::ApiKey { api_key } => &api_key.base,
            SecretItem::Account { account } => &account.base,
        }
    }

    /// L'identité d'un payload : l'id de l'entité, qui doit être celui de
    /// l'item (même règle que les entités Guiterm).
    pub fn id(&self) -> Uuid {
        self.base().id
    }

    pub fn name(&self) -> &str {
        &self.base().name
    }

    pub fn from_json(json: &[u8]) -> serde_json::Result<Self> {
        serde_json::from_slice(json)
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_fields_survive_a_roundtrip() {
        let json = r#"{"kind":"login","login":{"id":"11111111-1111-4111-8111-111111111111","name":"x","groupId":null,"tags":[],"username":"u","password":"p","uris":[],"totp":null,"passkeys":[],"passwordHistory":[],"futureField":{"a":1}}}"#;
        let item = SecretItem::from_json(json.as_bytes()).unwrap();
        assert_eq!(item.item_type(), "login");
        assert_eq!(item.base().extra["futureField"], serde_json::json!({"a": 1}));
        let again = SecretItem::from_json(item.to_json().unwrap().as_bytes()).unwrap();
        assert_eq!(item, again);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let item =
            SecretItem::from_json(br#"{"kind":"card","card":{"id":"11111111-1111-4111-8111-111111111111"}}"#).unwrap();
        let SecretItem::Card { card } = &item else { panic!() };
        assert_eq!(card.number, "");
        assert!(card.base.favorite.is_none());
        assert!(SecretItem::is_secret_type("note") && !SecretItem::is_secret_type("host"));
    }
}
