//! Types JSON de l'API GuiVault. Un seul crate pour le serveur et les clients :
//! une réponse qui change ici casse la compilation des deux côtés au lieu de
//! diverger silencieusement.
//!
//! Tous les champs binaires (clés, enveloppes, chiffrés) voyagent en base64
//! standard (`String` côté JSON, `Vec<u8>` côté Rust — voir [`b64`]).
//!
//! Le serveur ne comprend rien au contenu des champs `*_enc`, `ciphertext`,
//! `protected_*` et `wrapped_*` : ce sont des blobs opaques produits par
//! `guivault-crypto` côté client.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use guivault_crypto::KdfParams;

/// Version du protocole, renvoyée par `GET /api/v1/health`. Le client refuse
/// un serveur dont la version majeure diffère.
pub const PROTOCOL_VERSION: u32 = 1;

/// Sérialisation base64 des `Vec<u8>`. Usage : `#[serde(with = "b64")]`.
pub mod b64 {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        STANDARD.encode(bytes).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        STANDARD.decode(s).map_err(serde::de::Error::custom)
    }

    /// Variante pour `Option<Vec<u8>>`.
    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(bytes: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
            bytes.as_ref().map(|b| STANDARD.encode(b)).serialize(s)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
            let s = Option::<String>::deserialize(d)?;
            s.map(|s| STANDARD.decode(s).map_err(serde::de::Error::custom))
                .transpose()
        }
    }
}

// ─── Erreurs ────────────────────────────────────────────────────────────────

/// Corps de toute réponse d'erreur. `code` est stable et destiné au code
/// client ; `message` est destiné à l'humain et peut changer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

// ─── Santé ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub protocol_version: u32,
    pub server_version: String,
    pub registration: RegistrationMode,
    /// Durée de vie maximale d'un lien de partage, en jours ; `0` : liens
    /// désactivés sur ce serveur (ou serveur d'avant les liens).
    #[serde(default)]
    pub send_max_days: u32,
    /// Le serveur relaie les recherches du rapport de santé (fuites, sites
    /// qui proposent la 2FA) ; faux : désactivées (ou serveur plus ancien).
    #[serde(default)]
    pub health_lookups: bool,
    /// Le serveur relaie la récupération des icônes de sites
    /// (`GET /lookups/site-icon`) ; faux : désactivée (ou serveur plus ancien).
    #[serde(default)]
    pub site_icons: bool,
    /// Taille maximale d'une pièce jointe, chiffrée, en octets ; `0` :
    /// désactivées (ou serveur d'avant les pièces jointes).
    #[serde(default)]
    pub max_attachment_bytes: u64,
    /// La connexion par passkey est proposée (`GUIVAULT_PUBLIC_URL` réglé).
    #[serde(default)]
    pub passkeys: bool,
    /// Le commit dont ce binaire — et l'interface web qu'il embarque — a été
    /// construit, quand le build l'a fourni (l'image publiée le fait) : de
    /// quoi vérifier que la page servie est celle du code publié
    /// (`scripts/verify-web.sh`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_commit: Option<String>,
}

/// Un site qui accepte un code TOTP (liste publique 2fa.directory, relayée
/// par `GET /lookups/2fa-directory`) : le rapport de santé signale un
/// identifiant de ce site qui n'a pas de secret TOTP.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TwoFactorSite {
    pub name: String,
    /// Domaine principal, puis les autres.
    pub domains: Vec<String>,
    /// La page qui explique comment l'activer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documentation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationMode {
    /// N'importe qui peut créer un compte.
    Open,
    /// Il faut une invitation en attente sur son e-mail.
    InviteOnly,
    /// Aucune inscription (déjà tous les comptes qu'il faut).
    Closed,
}

// ─── Comptes et authentification ────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreloginRequest {
    pub email: String,
}

/// Paramètres de dérivation à utiliser pour cet e-mail. Renvoyés même pour un
/// e-mail inconnu (valeurs déterministes dérivées côté serveur) : la réponse
/// ne révèle pas si le compte existe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreloginResponse {
    pub kdf: KdfParams,
    #[serde(with = "b64")]
    pub kdf_salt: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub kdf: KdfParams,
    #[serde(with = "b64")]
    pub kdf_salt: Vec<u8>,
    #[serde(with = "b64")]
    pub auth_key: Vec<u8>,
    #[serde(with = "b64")]
    pub protected_user_key: Vec<u8>,
    #[serde(with = "b64")]
    pub public_key: Vec<u8>,
    #[serde(with = "b64")]
    pub protected_private_key: Vec<u8>,
    /// Le vault personnel est créé avec le compte : son nom chiffré et sa clé
    /// enveloppée pour le nouvel utilisateur lui-même.
    pub personal_vault: CreateVaultRequest,
    /// Nom de l'appareil, affiché dans la liste des sessions.
    #[serde(default)]
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    #[serde(with = "b64")]
    pub auth_key: Vec<u8>,
    #[serde(default)]
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenPair {
    pub access_token: String,
    pub refresh_token: String,
    /// Durée de vie du jeton d'accès, en secondes.
    pub access_expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResponse {
    #[serde(flatten)]
    pub tokens: TokenPair,
    pub user: UserProfile,
    #[serde(with = "b64")]
    pub protected_user_key: Vec<u8>,
    #[serde(with = "b64")]
    pub protected_private_key: Vec<u8>,
}

// ─── Connexion par passkey (`docs/PASSKEYS.md`) ──────────────────────────────

/// `POST /auth/passkeys/register/start` : de quoi appeler
/// `navigator.credentials.create` (défi, site, compte, passkeys à exclure),
/// et le sel de la PRF.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyRegistrationOptions {
    pub challenge_id: Uuid,
    #[serde(with = "b64")]
    pub challenge: Vec<u8>,
    pub rp_id: String,
    pub rp_name: String,
    #[serde(with = "b64")]
    pub user_handle: Vec<u8>,
    pub user_name: String,
    /// Les passkeys déjà enregistrées (identifiants en base64 standard).
    pub exclude: Vec<String>,
    #[serde(with = "b64")]
    pub prf_salt: Vec<u8>,
}

/// `POST /auth/passkeys/register` : la réponse de l'authentificateur, la user
/// key sous la clé tirée de sa PRF, et le mot de passe maître (sa clé
/// d'auth) — une session volée ne suffit pas à ajouter une porte d'entrée.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyRegistrationRequest {
    pub challenge_id: Uuid,
    #[serde(with = "b64")]
    pub auth_key: Vec<u8>,
    pub name: String,
    #[serde(with = "b64")]
    pub credential_id: Vec<u8>,
    #[serde(with = "b64")]
    pub client_data_json: Vec<u8>,
    #[serde(with = "b64")]
    pub attestation_object: Vec<u8>,
    /// La user key sous la clé de la PRF : une passkey de connexion.
    /// Absente : une **clé de sécurité**, second facteur seulement (il faut
    /// alors le TOTP activé, qui reste le recours).
    #[serde(default, with = "b64::option", skip_serializing_if = "Option::is_none")]
    pub protected_user_key: Option<Vec<u8>>,
}

/// Une passkey du compte (`GET /auth/passkeys`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasskeyInfo {
    pub id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    /// Faux : une clé de sécurité, qui ne sert qu'au second facteur.
    #[serde(default = "yes")]
    pub login: bool,
}

fn yes() -> bool {
    true
}

/// `POST /auth/passkeys/login/start` : un défi, sans dire à quel compte
/// (passkeys découvrables).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyLoginOptions {
    pub challenge_id: Uuid,
    #[serde(with = "b64")]
    pub challenge: Vec<u8>,
    pub rp_id: String,
    #[serde(with = "b64")]
    pub prf_salt: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyLoginRequest {
    pub challenge_id: Uuid,
    #[serde(with = "b64")]
    pub credential_id: Vec<u8>,
    #[serde(with = "b64")]
    pub client_data_json: Vec<u8>,
    #[serde(with = "b64")]
    pub authenticator_data: Vec<u8>,
    #[serde(with = "b64")]
    pub signature: Vec<u8>,
    #[serde(default)]
    pub device_name: Option<String>,
}

/// Une session, comme `/auth/login`, et la user key sous la clé de la
/// passkey : le client la rouvre avec la sortie de sa PRF.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasskeyLoginResponse {
    #[serde(flatten)]
    pub login: LoginResponse,
    #[serde(with = "b64")]
    pub passkey_user_key: Vec<u8>,
}

/// Réponse `202` de `/auth/login` quand le compte a un second facteur : le
/// mot de passe est bon, il manque le code. `totp_token` est opaque et
/// expire en quelques minutes ; il s'échange contre une session sur
/// `/auth/totp/verify`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpChallenge {
    pub totp_token: String,
    /// Le compte a des clés de sécurité ou des passkeys : le second facteur
    /// peut aussi être leur signature (`/auth/2fa/webauthn`).
    #[serde(default)]
    pub webauthn: bool,
    /// Le compte exige sa clé de sécurité : le code TOTP est refusé
    /// (`403 security_key_required`), seul un code de récupération la
    /// remplace.
    #[serde(default)]
    pub security_key_required: bool,
}

/// `POST /auth/2fa/webauthn/start` : le défi de second facteur, après un
/// mot de passe valide (le jeton du défi TOTP).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecondFactorStartRequest {
    pub totp_token: String,
}

/// Le défi, et les clés du compte que l'authentificateur peut utiliser.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecondFactorOptions {
    pub challenge_id: Uuid,
    #[serde(with = "b64")]
    pub challenge: Vec<u8>,
    pub rp_id: String,
    /// Identifiants des clés (base64).
    pub allow: Vec<String>,
}

/// `POST /auth/2fa/webauthn` : la signature contre une session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecondFactorWebauthnRequest {
    pub totp_token: String,
    pub challenge_id: Uuid,
    #[serde(with = "b64")]
    pub credential_id: Vec<u8>,
    #[serde(with = "b64")]
    pub client_data_json: Vec<u8>,
    #[serde(with = "b64")]
    pub authenticator_data: Vec<u8>,
    #[serde(with = "b64")]
    pub signature: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpVerifyRequest {
    pub totp_token: String,
    /// Code à 6 chiffres, ou un code de récupération.
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpStatus {
    pub enabled: bool,
    /// La clé de sécurité est exigée au second facteur (le code TOTP n'y
    /// vaut plus ; les codes de récupération, si).
    #[serde(default)]
    pub security_key_required: bool,
}

/// `PUT /auth/totp/security-key` : exiger la clé de sécurité au second
/// facteur, ou ne plus l'exiger. Mot de passe maître redemandé.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityKeyRequirement {
    pub required: bool,
    #[serde(with = "b64")]
    pub auth_key: Vec<u8>,
}

/// Secret fraîchement généré, pas encore actif : l'utilisateur l'enregistre
/// dans son application puis prouve qu'il y arrive (`/auth/totp/enable`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpSetupResponse {
    /// Secret en base32, à saisir à la main dans l'application.
    pub secret: String,
    /// `otpauth://totp/...`, à encoder en QR côté client si désiré.
    pub otpauth_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpCodeRequest {
    pub code: String,
}

/// Codes de récupération, montrés **une seule fois**.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpEnableResponse {
    pub recovery_codes: Vec<String>,
}

/// Notification poussée sur `GET /events` (SSE). Dit *que* quelque chose a
/// changé, jamais *quoi* : le client resynchronise.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    /// Un item a été écrit ou supprimé, ou la clé a tourné.
    VaultChanged { vault_id: Uuid, revision: i64 },
    /// Une invitation vous attend.
    InvitationReceived { invitation_id: Uuid, vault_id: Uuid },
    /// Vous avez été ajouté, retiré, ou votre rôle a changé.
    MembershipChanged { vault_id: Uuid },
    /// Vos réglages synchronisés ont changé (depuis un autre appareil).
    SettingsChanged { revision: i64 },
    /// Un accès d'urgence où vous êtes l'une des deux parties a changé
    /// (désignation, acceptation, demande, accord, refus, retrait).
    EmergencyChanged { grant_id: Uuid },
}

/// Les réglages synchronisés d'un utilisateur (apparence, générateur,
/// extension…) : un blob scellé sous sa *user key*
/// (`guivault_crypto::seal_user_settings`). Le serveur les garde pour ses
/// autres appareils sans pouvoir les lire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSettings {
    #[serde(with = "b64")]
    pub blob: Vec<u8>,
    pub revision: i64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutUserSettingsRequest {
    #[serde(with = "b64")]
    pub blob: Vec<u8>,
    /// La révision que le client a lue ; `None` s'il n'en a lu aucune. Si
    /// elle ne correspond pas : 409 avec les réglages courants.
    #[serde(default)]
    pub base_revision: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserProfile {
    pub id: Uuid,
    pub email: String,
    #[serde(with = "b64")]
    pub public_key: Vec<u8>,
    pub created_at: DateTime<Utc>,
    /// Administrateur du serveur (routes `/admin/*`). Absent : non.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_admin: bool,
}

/// Changement de mot de passe maître : le client prouve l'ancien, envoie le
/// nouveau matériel. Toutes les autres sessions sont révoquées.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    #[serde(with = "b64")]
    pub current_auth_key: Vec<u8>,
    pub kdf: KdfParams,
    #[serde(with = "b64")]
    pub kdf_salt: Vec<u8>,
    #[serde(with = "b64")]
    pub auth_key: Vec<u8>,
    #[serde(with = "b64")]
    pub protected_user_key: Vec<u8>,
}

/// Suppression du compte : le mot de passe maître (sa clé d'auth) le prouve,
/// et le code du second facteur s'il est actif. Refusée (`409
/// owns_shared_vaults`, ids dans `vaults`) tant que le compte possède un
/// vault partagé qui a d'autres membres.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteAccountRequest {
    #[serde(with = "b64")]
    pub auth_key: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: Uuid,
    pub device_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: DateTime<Utc>,
    /// Vrai pour la session qui fait la requête.
    pub current: bool,
}

/// `PUT /auth/sessions/current/pin` : le code PIN de l'extension, adossé au
/// serveur (`docs/DEVERROUILLAGE.md`). `verifier` est dérivé du PIN par le
/// client (le serveur n'en garde que le SHA-256) ; `share`, 32 octets tirés
/// au hasard par le client, entre dans la clé qui scelle la user key — seul,
/// il n'ouvre rien.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionPinRequest {
    #[serde(with = "b64")]
    pub verifier: Vec<u8>,
    #[serde(with = "b64")]
    pub share: Vec<u8>,
}

/// `POST /auth/sessions/current/pin/unlock`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionPinUnlockRequest {
    #[serde(with = "b64")]
    pub verifier: Vec<u8>,
}

/// La part du serveur, rendue contre le bon vérificateur.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionPinShare {
    #[serde(with = "b64")]
    pub share: Vec<u8>,
}

/// Clé publique d'un autre utilisateur, pour lui envelopper une clé de vault.
/// Le client DOIT afficher `fingerprint` et demander une vérification hors
/// bande avant le premier partage — voir `docs/SECURITY.md`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserLookupResponse {
    pub id: Uuid,
    pub email: String,
    #[serde(with = "b64")]
    pub public_key: Vec<u8>,
    pub fingerprint: String,
}

// ─── Vaults ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Lecture des items.
    Reader,
    /// + écriture/suppression des items.
    Writer,
    /// + gestion des membres et invitations.
    Admin,
    /// + suppression du vault, transfert de propriété. Un seul par vault.
    Owner,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Reader => "reader",
            Role::Writer => "writer",
            Role::Admin => "admin",
            Role::Owner => "owner",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "reader" => Some(Role::Reader),
            "writer" => Some(Role::Writer),
            "admin" => Some(Role::Admin),
            "owner" => Some(Role::Owner),
            _ => None,
        }
    }

    pub fn can_write_items(self) -> bool {
        self >= Role::Writer
    }

    pub fn can_manage_members(self) -> bool {
        self >= Role::Admin
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultKind {
    /// Créé à l'inscription, un seul par utilisateur, non partageable.
    Personal,
    Shared,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateVaultRequest {
    /// Choisi par le client : l'id fait partie de l'AAD du nom chiffré, il
    /// doit donc être connu avant de chiffrer (même logique que les items).
    pub id: Uuid,
    /// Nom chiffré sous la clé du vault (`seal_vault_name`).
    #[serde(with = "b64")]
    pub name_enc: Vec<u8>,
    /// Clé du vault enveloppée pour le créateur lui-même.
    #[serde(with = "b64")]
    pub wrapped_vault_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameVaultRequest {
    #[serde(with = "b64")]
    pub name_enc: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vault {
    pub id: Uuid,
    pub kind: VaultKind,
    #[serde(with = "b64")]
    pub name_enc: Vec<u8>,
    /// Rôle de l'utilisateur qui fait la requête.
    pub role: Role,
    /// Clé du vault enveloppée pour l'utilisateur qui fait la requête.
    #[serde(with = "b64")]
    pub wrapped_vault_key: Vec<u8>,
    /// Compteur monotone incrémenté à chaque écriture d'item : si inchangé
    /// depuis la dernière synchronisation, rien à télécharger.
    pub revision: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Marqué « sûr en voyage » par l'utilisateur qui fait la requête : il
    /// reste sur ses appareils en mode voyage (`PUT /vaults/{id}/travel`).
    #[serde(default)]
    pub travel_safe: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultMember {
    pub user_id: Uuid,
    pub email: String,
    #[serde(with = "b64")]
    pub public_key: Vec<u8>,
    pub fingerprint: String,
    pub role: Role,
    pub added_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateMemberRequest {
    pub role: Role,
}

/// Ajout direct d'un utilisateur existant (le client a déjà sa clé publique
/// via `GET /users/lookup`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddMemberRequest {
    pub user_id: Uuid,
    pub role: Role,
    #[serde(with = "b64")]
    pub wrapped_vault_key: Vec<u8>,
}

/// Rotation de la clé d'un vault après le départ d'un membre : le client
/// génère une nouvelle clé, ré-enveloppe pour chaque membre restant et
/// re-chiffre tous les items. Appliqué atomiquement par le serveur.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotateVaultKeyRequest {
    #[serde(with = "b64")]
    pub name_enc: Vec<u8>,
    pub members: Vec<RotatedMemberKey>,
    pub items: Vec<RotatedItem>,
    /// Les versions précédentes des items (historique et corbeille),
    /// re-chiffrées sous la nouvelle clé : **toutes** celles que le serveur
    /// garde (`GET /vaults/{id}/versions`), sinon 400 `incomplete_rotation`.
    /// Absent (client d'avant l'historique) : le serveur les efface — il ne
    /// garde pas de versions que plus personne ne saurait ouvrir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versions: Option<Vec<RotatedVersion>>,
    /// Les enveloppes d'urgence du vault, ré-enveloppées sous la nouvelle clé
    /// (`wrap_emergency_key`) pour **tous** les contacts qui le couvrent —
    /// seul le propriétaire peut les produire (le contact vérifie que c'est
    /// lui l'expéditeur). Absent (autre rôle, client plus ancien) : elles
    /// sont marquées à renouveler, et le propriétaire les refait plus tard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emergency: Option<Vec<RotatedEmergencyKey>>,
    /// Le manifeste, re-scellé sous la nouvelle clé avec les empreintes des
    /// items re-chiffrés (compteur : révision du manifeste + 1). Obligatoire
    /// si le vault en a un (409 `manifest_required`).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "b64::option")]
    pub manifest: Option<Vec<u8>>,
    /// Les noms des groupes du vault, re-scellés sous la nouvelle clé :
    /// **tous**, sinon 400 `incomplete_rotation`. Absent (client d'avant les
    /// groupes) : groupes et membres gardés, noms effacés (à renommer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<RotatedGroupName>>,
    /// Révision attendue du vault : refusé (409) si quelqu'un a écrit entre-temps.
    pub base_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotatedVersion {
    pub item_id: Uuid,
    pub revision: i64,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotatedEmergencyKey {
    pub grant_id: Uuid,
    #[serde(with = "b64")]
    pub wrapped_vault_key: Vec<u8>,
}

/// Un groupe d'un vault partagé (`docs/DROITS.md`) : des membres du vault,
/// que les règles d'un élément peuvent citer. Son nom est scellé sous la clé
/// du vault (`seal_item(…, group_id, "vault-group", nom)`) ; `None` après une
/// rotation faite par un client qui ne l'a pas re-scellé : à renommer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultGroup {
    pub id: Uuid,
    #[serde(default, with = "b64::option")]
    pub name_enc: Option<Vec<u8>>,
    pub members: Vec<Uuid>,
    pub updated_at: DateTime<Utc>,
}

/// Créer ou réécrire un groupe (admins) : son nom et **tous** ses membres.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutVaultGroupRequest {
    #[serde(with = "b64")]
    pub name_enc: Vec<u8>,
    pub members: Vec<Uuid>,
}

/// Une règle d'écriture sur un élément (`docs/DROITS.md`) : pour un membre
/// (`user_id`) **ou** un groupe (`group_id`) du vault, accorder
/// (`can_write: true`) ou retirer (`false`) le droit de le modifier. Sans
/// règle, le rôle s'applique ; admins et propriétaire ne sont jamais
/// concernés. La règle qui nomme le membre l'emporte sur celles de ses
/// groupes ; entre groupes, l'accord l'emporte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<Uuid>,
    pub can_write: bool,
}

/// Les règles d'un élément, telles que les sert `GET /vaults/{id}/rules`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemRules {
    pub item_id: Uuid,
    pub rules: Vec<ItemRule>,
}

/// Remplacer **toutes** les règles d'un élément (admins) ; vide : le rôle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutItemRulesRequest {
    pub rules: Vec<ItemRule>,
}

/// Le nom d'un groupe re-scellé sous la nouvelle clé d'une rotation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotatedGroupName {
    pub id: Uuid,
    #[serde(with = "b64")]
    pub name_enc: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotatedMemberKey {
    pub user_id: Uuid,
    #[serde(with = "b64")]
    pub wrapped_vault_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotatedItem {
    pub id: Uuid,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
}

// ─── Invitations ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvitationStatus {
    /// En attente d'acceptation par l'invité.
    Pending,
    /// L'invité a accepté mais n'avait pas encore de clé publique au moment de
    /// l'invitation (pas encore inscrit) : l'inviteur doit fournir la clé
    /// enveloppée (`complete`) pour que l'appartenance soit créée.
    AwaitingKey,
    Accepted,
    Declined,
    Expired,
    Revoked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateInvitationRequest {
    pub email: String,
    pub role: Role,
    /// Absent si l'invité n'a pas encore de compte (l'inviteur complétera
    /// après son inscription).
    #[serde(default, with = "b64::option")]
    pub wrapped_vault_key: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompleteInvitationRequest {
    #[serde(with = "b64")]
    pub wrapped_vault_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invitation {
    pub id: Uuid,
    pub vault_id: Uuid,
    pub inviter_email: String,
    pub invitee_email: String,
    /// Clé publique de l'invité si déjà inscrit — pour que l'inviteur puisse
    /// compléter l'invitation après vérification de l'empreinte.
    #[serde(default, with = "b64::option")]
    pub invitee_public_key: Option<Vec<u8>>,
    pub invitee_fingerprint: Option<String>,
    pub role: Role,
    pub status: InvitationStatus,
    pub has_key: bool,
    /// L'enveloppe de la clé du vault, adressée à l'invité : il l'ouvre
    /// **avant** d'accepter pour voir qui la lui remet (format 2, empreinte
    /// de l'expéditeur). Absente d'un serveur plus ancien.
    #[serde(default, with = "b64::option", skip_serializing_if = "Option::is_none")]
    pub wrapped_vault_key: Option<Vec<u8>>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

// ─── Accès d'urgence ────────────────────────────────────────────────────────
//
// Un utilisateur (le « donneur ») désigne un proche (le « contact ») et lui
// enveloppe la clé de certains de ses vaults (`wrap_emergency_key`). Le
// serveur garde ces enveloppes sans pouvoir les ouvrir, et ne les remet au
// contact qu'après qu'il a demandé l'accès **et** que le délai d'attente
// s'est écoulé sans refus du donneur (ou que celui-ci a accordé plus tôt).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmergencyStatus {
    /// Désigné, pas encore accepté par le contact.
    Invited,
    /// Accepté ; aucune demande en cours.
    Accepted,
    /// Le contact a demandé l'accès : il l'aura à `access_at` sauf refus.
    Requested,
    /// Accès accordé (délai écoulé, ou accord du donneur) : le contact lit
    /// les vaults couverts, jusqu'à ce que le donneur reprenne la main.
    Granted,
}

/// L'une des deux parties, avec sa clé publique : chacune vérifie l'empreinte
/// de l'autre hors bande, comme pour un partage de vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmergencyParty {
    pub id: Uuid,
    pub email: String,
    #[serde(with = "b64")]
    pub public_key: Vec<u8>,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmergencyVaultRef {
    pub vault_id: Uuid,
    /// Faux : la clé du vault a tourné sans que le donneur ré-enveloppe pour
    /// ce contact — ce vault ne lui serait pas remis.
    pub has_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmergencyGrant {
    pub id: Uuid,
    pub grantor: EmergencyParty,
    pub grantee: EmergencyParty,
    /// Délai entre la demande et l'accès, en jours.
    pub wait_days: u32,
    pub status: EmergencyStatus,
    pub requested_at: Option<DateTime<Utc>>,
    /// Quand l'accès est (ou a été) accordé : fin du délai, ou accord
    /// anticipé. `None` sans demande en cours.
    pub access_at: Option<DateTime<Utc>>,
    pub vaults: Vec<EmergencyVaultRef>,
    pub created_at: DateTime<Utc>,
}

/// `GET /emergency` : ceux que j'ai désignés, et ceux qui m'ont désigné.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmergencyOverview {
    pub granted_by_me: Vec<EmergencyGrant>,
    pub granted_to_me: Vec<EmergencyGrant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmergencyVaultKey {
    pub vault_id: Uuid,
    /// `wrap_emergency_key` du donneur vers le contact.
    #[serde(with = "b64")]
    pub wrapped_vault_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateEmergencyGrantRequest {
    /// Le contact, déjà inscrit (sa clé publique vient de `/users/lookup`,
    /// empreinte vérifiée).
    pub grantee_id: Uuid,
    pub wait_days: u32,
    /// Des vaults dont le donneur est propriétaire.
    pub vaults: Vec<EmergencyVaultKey>,
}

/// Changer le délai, ou l'ensemble des vaults couverts (remplacé en entier :
/// c'est aussi ainsi qu'on renouvelle une enveloppe après une rotation).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateEmergencyGrantRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vaults: Option<Vec<EmergencyVaultKey>>,
}

/// Un vault remis au contact une fois l'accès accordé : de quoi l'ouvrir
/// (`unwrap_emergency_key`) et en lire les items, en lecture seule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmergencyVault {
    pub id: Uuid,
    pub kind: VaultKind,
    #[serde(with = "b64")]
    pub name_enc: Vec<u8>,
    #[serde(with = "b64")]
    pub wrapped_vault_key: Vec<u8>,
    pub revision: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// ─── Liens de partage (éphémères) ───────────────────────────────────────────
//
// Un contenu chiffré sous une clé tirée d'un secret qui ne voyage que dans le
// fragment de l'URL (`#/send/<id>/<secret>`) — voir `guivault_crypto::send_keys`.
// Le serveur garde le chiffré, l'expiration et le compte des vues ; il ne
// remet le chiffré qu'à qui présente la clé d'accès, tirée du même secret.

/// Le mot de passe facultatif d'un lien : de quoi le dériver
/// (`send_password_key`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendPassword {
    pub kdf: KdfParams,
    #[serde(with = "b64")]
    pub salt: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSendRequest {
    /// Choisi par le client : il est dans l'AAD du contenu.
    pub id: Uuid,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    /// SHA-256 de la clé d'accès (`token_hash`) — jamais la clé.
    #[serde(with = "b64")]
    pub access_hash: Vec<u8>,
    /// Ce que l'auteur garde pour lui, sous sa user key (`seal_send_owner`).
    #[serde(with = "b64")]
    pub owner_blob: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<SendPassword>,
    /// Nombre d'ouvertures au plus ; `None` : jusqu'à l'expiration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_views: Option<u32>,
    /// Durée de vie, en secondes (une heure au moins, `send_max_days` au plus).
    pub expires_in_secs: u64,
    /// Un fichier (`kind: "file"`) : annoncé ici, ses morceaux s'envoient
    /// ensuite (`PUT /sends/{id}/file/{index}`, corps brut) puis
    /// `POST /sends/{id}/complete` ; le lien ne s'ouvre qu'une fois complet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<SendFile>,
}

/// Le fichier d'un lien : taille chiffrée totale et nombre de morceaux
/// (`seal_send_chunk`, morceaux de `ATTACHMENT_CHUNK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendFile {
    pub size: i64,
    pub chunks: i32,
}

/// Ouvrir un lien à fichier donne de quoi en télécharger les morceaux
/// (`POST /sends/{id}/file/{index}` `{ token }`), le temps d'une heure, sans
/// consommer d'autre vue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendDownload {
    #[serde(with = "b64")]
    pub token: Vec<u8>,
    pub chunks: i32,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendFileChunkRequest {
    #[serde(with = "b64")]
    pub token: Vec<u8>,
}

/// Un lien, vu par son auteur (`GET /sends`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendSummary {
    pub id: Uuid,
    #[serde(with = "b64")]
    pub owner_blob: Vec<u8>,
    pub has_password: bool,
    pub max_views: Option<u32>,
    pub views: u32,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub last_viewed_at: Option<DateTime<Utc>>,
    /// Encore ouvrable : ni expiré, ni épuisé (ni, pour un fichier, envoyé à
    /// moitié).
    pub available: bool,
    /// Taille chiffrée du fichier d'un lien à fichier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
}

/// `GET /sends/{id}/access`, sans authentification : ce qu'il faut savoir
/// avant d'ouvrir un lien.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<SendPassword>,
    pub expires_at: DateTime<Utc>,
    /// Ouvertures restantes ; `None` : sans limite.
    pub views_left: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendAccessRequest {
    #[serde(with = "b64")]
    pub access_key: Vec<u8>,
}

/// `POST /sends/{id}/access` : le contenu chiffré — une vue de consommée.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendContent {
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub expires_at: DateTime<Utc>,
    pub views_left: Option<u32>,
    /// Pour un lien à fichier : de quoi télécharger ses morceaux.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<SendDownload>,
}

// ─── Administration du serveur ──────────────────────────────────────────────

/// `GET /admin/overview` : l'état du serveur, sans rien de chiffré.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminOverview {
    pub server_version: String,
    pub registration: RegistrationMode,
    pub users: i64,
    pub disabled_users: i64,
    pub admins: i64,
    pub vaults: i64,
    pub shared_vaults: i64,
    pub items: i64,
    /// Octets de chiffrés vivants, tous vaults confondus.
    pub storage_bytes: i64,
    pub sends: i64,
    pub active_sessions: i64,
    pub pending_registrations: i64,
    /// Quota par défaut d'un compte, en octets ; `0` : aucun.
    pub default_quota_bytes: u64,
    /// `GUIVAULT_ALLOWED_IPS` et `GUIVAULT_ADMIN_ALLOWED_IPS` ; vides : toutes.
    #[serde(default)]
    pub allowed_ips: Vec<String>,
    #[serde(default)]
    pub admin_allowed_ips: Vec<String>,
    /// E-mails configurés et utilisables (`GUIVAULT_SMTP_URL`).
    #[serde(default)]
    pub mail_enabled: bool,
    /// Demandés mais inutilisables : pourquoi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_error: Option<String>,
}

/// Un compte vu par l'administrateur : des métadonnées, jamais un contenu.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminUserInfo {
    pub id: Uuid,
    pub email: String,
    pub created_at: DateTime<Utc>,
    pub disabled_at: Option<DateTime<Utc>>,
    pub is_admin: bool,
    pub totp_enabled: bool,
    /// Dernière requête d'une de ses sessions.
    pub last_seen_at: Option<DateTime<Utc>>,
    pub active_sessions: i64,
    pub vaults_owned: i64,
    /// Vaults partagés où il est membre sans en être propriétaire.
    pub vaults_joined: i64,
    /// Items vivants et leurs octets, dans les vaults qu'il possède.
    pub items: i64,
    pub storage_bytes: i64,
    /// Quota propre au compte : `None` = celui du serveur, `Some(0)` = aucun.
    pub quota_bytes: Option<i64>,
    /// Le quota qui s'applique, en octets ; `0` : aucun.
    pub effective_quota_bytes: u64,
}

/// `PUT /admin/users/{id}/quota`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetQuotaRequest {
    /// `None` : revenir au quota du serveur ; `Some(0)` : aucun quota.
    pub quota_bytes: Option<u64>,
}

/// Une inscription ouverte par un administrateur à une adresse.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrationInvite {
    pub email: String,
    /// L'administrateur qui l'a ouverte (s'il existe encore).
    pub invited_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// `POST /admin/registrations`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRegistrationInvite {
    pub email: String,
    /// Durée de validité, 1 à 90 jours (14 par défaut).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
}

/// `GET /admin/backups` : la configuration des sauvegardes et les derniers
/// passages.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupsStatus {
    /// Sauvegardes automatiques configurées (`GUIVAULT_BACKUP_DIR`).
    pub enabled: bool,
    pub dir: Option<String>,
    pub interval_hours: u64,
    pub keep: u32,
    /// Chaque sauvegarde est aussi restaurée dans une base d'essai.
    pub restore_check: bool,
    pub running: bool,
    /// Les 20 derniers passages, du plus récent au plus ancien.
    pub runs: Vec<BackupRun>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRun {
    pub id: i64,
    /// `schedule`, `admin` ou `shell`.
    pub triggered_by: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Nom du fichier dans le dossier des sauvegardes.
    pub file: Option<String>,
    pub bytes: Option<i64>,
    pub row_count: Option<i64>,
    pub sha256: Option<String>,
    /// `file` (relue et contrôlée) ou `restore` (restaurée à l'identique dans
    /// une base d'essai) ; absent : échouée ou en cours.
    pub verified: Option<String>,
    pub error: Option<String>,
}

// ─── Items ──────────────────────────────────────────────────────────────────

/// Une version précédente d'un item : ce qu'il était avant d'être modifié
/// ou supprimé. Même chiffré, même AAD (vault, id, type) : le client
/// l'ouvre avec la clé du vault, et la restaure en la renvoyant telle
/// quelle par `PUT`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemVersion {
    pub item_id: Uuid,
    /// La révision de l'item quand cette version était la sienne.
    pub revision: i64,
    pub item_type: String,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub written_at: DateTime<Utc>,
    /// Quand elle a été remplacée (ou l'item supprimé), et par qui.
    pub replaced_at: DateTime<Utc>,
    pub replaced_by: Option<String>,
}

/// Un item de la corbeille : supprimé depuis moins de `GUIVAULT_TRASH_DAYS`
/// jours, avec sa dernière version.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashedItem {
    pub item_id: Uuid,
    pub item_type: String,
    /// La révision de sa dernière version — à passer telle quelle pour la
    /// supprimer définitivement si elle n'a pas changé entre-temps.
    pub revision: i64,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub deleted_at: DateTime<Utc>,
    pub deleted_by: Option<String>,
    /// Date à laquelle elle sera effacée pour de bon.
    pub expires_at: DateTime<Utc>,
    /// À lecture restreinte (`Item::restricted`) : sa version s'ouvre avec
    /// la clé propre de l'élément, dont voici l'enveloppe pour qui demande.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restricted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "b64::option")]
    pub item_key: Option<Vec<u8>>,
}

/// Un item chiffré. `item_type` est en clair (le client filtre sans
/// déchiffrer) mais lié au chiffré par l'AAD : le serveur ne peut pas le
/// changer sans que le client s'en aperçoive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: Uuid,
    pub vault_id: Uuid,
    pub item_type: String,
    pub revision: i64,
    /// Vide pour une pierre tombale (`deleted = true`).
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Lecture restreinte (`docs/DROITS.md`) : le chiffré est scellé sous la
    /// clé propre de l'élément, pas sous celle du vault.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restricted: bool,
    /// Cette clé, enveloppée pour qui demande (`wrap_item_key`) ; absente :
    /// il n'en est pas lecteur.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "b64::option")]
    pub item_key: Option<Vec<u8>>,
}

/// Un lecteur d'un élément à lecture restreinte : un membre **ou** un groupe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemReader {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<Uuid>,
}

/// Les lecteurs listés d'un élément restreint (`GET /vaults/{id}/readers`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemReaders {
    pub item_id: Uuid,
    pub readers: Vec<ItemReader>,
}

/// La clé d'un élément enveloppée pour un de ses lecteurs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemKeyEnvelope {
    pub user_id: Uuid,
    #[serde(with = "b64")]
    pub wrapped_key: Vec<u8>,
}

/// Une version précédente d'un élément, re-scellée.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResealedVersion {
    pub revision: i64,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
}

/// Restreindre la lecture d'un élément, la changer ou la rendre à tous
/// (admins) : l'élément re-scellé (sous une clé neuve, ou celle du vault si
/// `readers` est vide), **toutes** ses versions précédentes de même, et une
/// enveloppe pour **chaque** lecteur effectif (admins, propriétaire, membres
/// listés et membres des groupes listés) — aucune s'il n'est plus restreint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutItemReadersRequest {
    pub readers: Vec<ItemReader>,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub keys: Vec<ItemKeyEnvelope>,
    pub versions: Vec<ResealedVersion>,
    pub base_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<ManifestWrite>,
}

/// Les enveloppes qui manquent à des lecteurs effectifs (nouvel admin,
/// nouveau membre d'un groupe lecteur), ajoutées par un client qui a la clé.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddItemKeysRequest {
    pub keys: Vec<ItemKeyAddition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemKeyAddition {
    pub item_id: Uuid,
    pub user_id: Uuid,
    #[serde(with = "b64")]
    pub wrapped_key: Vec<u8>,
}

/// Un lecteur effectif d'un élément restreint qui n'a pas encore sa clé.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingItemKey {
    pub item_id: Uuid,
    pub user_id: Uuid,
}

/// Une clé d'élément restreint que le contact d'urgence d'un donneur
/// attend encore (`GET /emergency/item-keys/missing`) : le client du donneur
/// ouvre sa propre enveloppe (`own_key`, celle de `wrap_item_key`) et la
/// ré-enveloppe pour le contact (`wrap_emergency_item_key`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingEmergencyItemKey {
    pub grant_id: Uuid,
    pub vault_id: Uuid,
    pub item_id: Uuid,
    #[serde(with = "b64")]
    pub own_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmergencyItemKey {
    pub grant_id: Uuid,
    pub vault_id: Uuid,
    pub item_id: Uuid,
    #[serde(with = "b64")]
    pub wrapped_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddEmergencyItemKeysRequest {
    pub keys: Vec<EmergencyItemKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutItemRequest {
    pub item_type: String,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    /// Révision que le client pense être la dernière de cet item. `None` pour
    /// une création. Si elle ne correspond pas : 409 avec l'item courant.
    #[serde(default)]
    pub base_revision: Option<i64>,
    /// Le manifeste réécrit avec cet item (`guivault_crypto::manifest`).
    /// Obligatoire si le vault en a un (409 `manifest_required`) ; sur un
    /// vault qui n'en a pas, le crée (`base_revision` 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<ManifestWrite>,
}

/// Une pièce jointe telle que le serveur la garde (`docs/PIECES-JOINTES.md`) :
/// des morceaux chiffrés sous une clé que seul l'item qui la porte connaît.
/// Le serveur voit sa taille, son nombre de morceaux et l'item auquel elle
/// est rattachée — ni son nom, ni son type, ni son contenu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// Choisi par le client : il est dans l'AAD de chaque morceau.
    pub id: Uuid,
    pub vault_id: Uuid,
    pub item_id: Uuid,
    /// Taille chiffrée totale, en octets.
    pub size: i64,
    pub chunks: i32,
    /// Tous les morceaux reçus (`POST …/complete`) : téléchargeable.
    pub complete: bool,
    pub created_at: DateTime<Utc>,
}

/// `POST /vaults/{id}/attachments` : annoncer une pièce jointe avant d'en
/// envoyer les morceaux (`PUT …/chunks/{index}`, corps brut).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAttachmentRequest {
    pub id: Uuid,
    pub item_id: Uuid,
    /// Taille chiffrée totale annoncée, vérifiée à `complete`.
    pub size: i64,
    pub chunks: i32,
}

/// `POST /vaults/{id}/attachments/{attachment}/move` : suivre un item
/// déplacé vers un autre vault (même id). Rien n'est re-chiffré : la clé de
/// la pièce jointe voyage dans l'item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveAttachmentRequest {
    pub vault_id: Uuid,
    pub item_id: Uuid,
}

/// `DELETE /vaults/{id}/items/{item}` : le corps, facultatif.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeleteItemRequest {
    /// Le manifeste sans cet item ; obligatoire si le vault en a un.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<ManifestWrite>,
}

/// `POST /vaults/{id}/import` : un lot d'items copiés d'ailleurs (un coffre
/// local, un autre compte — `docs/TRANSFERT.md`), avec leur historique et
/// leur corbeille, tels quels : le serveur n'en voit que des blobs, comme pour
/// un `PUT`. Seulement des ids que le vault n'a jamais eus.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportItemsRequest {
    /// Au plus [`IMPORT_BATCH`] : le client découpe.
    pub items: Vec<ImportedItem>,
    /// Le manifeste de la source, sur le dernier lot (ses chiffrés sont les
    /// mêmes) : le vault ne doit pas en avoir, et n'en a plus le droit ensuite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<VaultManifest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedItem {
    pub id: Uuid,
    pub item_type: String,
    /// Vide pour un item de la corbeille (`deleted_at`) : sa dernière version
    /// est alors la dernière de `versions`.
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<DateTime<Utc>>,
    /// Ses versions précédentes, de la plus ancienne à la plus récente.
    #[serde(default)]
    pub versions: Vec<ImportedVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedVersion {
    pub item_type: String,
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub written_at: DateTime<Utc>,
    pub replaced_at: DateTime<Utc>,
}

/// Items par lot d'import (`400 import_too_large` au-delà).
pub const IMPORT_BATCH: usize = 1000;

/// Réponse de `POST /vaults/{id}/import` : la révision du vault après le lot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportItemsResponse {
    pub revision: i64,
    pub imported: usize,
}

/// Le manifeste d'un vault tel que le serveur le garde : un blob qu'il ne
/// lit pas, et sa révision (le compteur scellé dedans).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultManifest {
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub revision: i64,
}

/// Un manifeste qui accompagne une écriture : le nouveau blob, et la révision
/// du manifeste sur laquelle il s'appuie (409 `manifest_conflict` avec le
/// courant sinon).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestWrite {
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub base_revision: i64,
}

/// `PUT /vaults/{id}/manifest` : créer le manifeste d'un vault qui n'en a
/// pas, ou le réécrire d'après ce que sert le serveur (prise d'acte après un
/// écart). `vault_revision` : la révision du vault qu'il décrit — refusé
/// (409 `revision_mismatch`) si le vault a bougé depuis.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutManifestRequest {
    #[serde(with = "b64")]
    pub ciphertext: Vec<u8>,
    pub base_revision: i64,
    pub vault_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemsPage {
    pub items: Vec<Item>,
    /// Révision du vault au moment de la réponse — à mémoriser pour le
    /// prochain `?since=`.
    pub revision: i64,
    /// Le manifeste du vault au même instant (`None` : vault sans manifeste,
    /// ou serveur plus ancien).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<VaultManifest>,
}

/// Résumé de tout ce que voit l'utilisateur : ses vaults (avec révisions) et
/// ses invitations. Un seul appel au démarrage pour savoir quoi rafraîchir.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncResponse {
    pub user: UserProfile,
    pub vaults: Vec<Vault>,
    pub invitations: Vec<Invitation>,
    pub server_time: DateTime<Utc>,
    /// Le compte est en mode voyage : `vaults` n'a que ceux sûrs en voyage,
    /// les autres doivent quitter cet appareil.
    #[serde(default)]
    pub travel_mode: bool,
}

/// `GET /users/me/travel`, et la réponse de `PUT`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TravelStatus {
    pub enabled: bool,
}

/// `PUT /users/me/language` : la langue de l'interface du compte, celle des
/// e-mails que le serveur lui envoie (`fr` ou `en`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanguageRequest {
    pub language: String,
}

/// `PUT /users/me/travel` : l'activer d'un geste ; le désactiver redemande
/// le mot de passe maître (`auth_key`) — sinon qui tient l'appareil
/// déverrouillé n'aurait qu'à le couper.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TravelRequest {
    pub enabled: bool,
    #[serde(default, with = "b64::option", skip_serializing_if = "Option::is_none")]
    pub auth_key: Option<Vec<u8>>,
}

/// `PUT /vaults/{id}/travel`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultTravelRequest {
    pub safe: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64_roundtrip_and_option() {
        let req = CreateInvitationRequest {
            email: "a@b".into(),
            role: Role::Writer,
            wrapped_vault_key: Some(vec![1, 2, 3]),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"AQID\""));
        let back: CreateInvitationRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.wrapped_vault_key, Some(vec![1, 2, 3]));
        let none: CreateInvitationRequest = serde_json::from_str(r#"{"email":"a@b","role":"reader"}"#).unwrap();
        assert_eq!(none.wrapped_vault_key, None);
    }

    #[test]
    fn roles_order() {
        assert!(Role::Owner > Role::Admin && Role::Admin > Role::Writer && Role::Writer > Role::Reader);
        assert!(Role::Writer.can_write_items() && !Role::Reader.can_write_items());
        assert!(Role::Admin.can_manage_members() && !Role::Writer.can_manage_members());
        assert_eq!(Role::parse("admin"), Some(Role::Admin));
    }
}
