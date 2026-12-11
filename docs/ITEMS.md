# Items : formats en clair

Le serveur ne voit d'un item que son `item_type` et un blob. Ce que le blob
contient est une affaire de clients : cette page fixe les formats que
l'interface web écrit, pour que Guiterm (et tout autre client) les lise.

Règles communes à tous les types :

- Le JSON est en camelCase, enveloppé : `{ "kind": "<item_type>", "<kind>": { … } }`
  (plus, selon le type, des champs à côté de l'entité : `secrets`, `content`…).
- `kind` **est** l'`item_type` de l'API, et l'`id` de l'entité **est** l'id
  de l'item (il est dans l'AAD : un client ignore un item dont les deux
  divergent).
- `groupId` désigne un item `group` du même vault (les dossiers de Guiterm) ;
  `null` = racine. `tags` est une liste de chaînes.
- Un client conserve les champs qu'il ne connaît pas et les réécrit tels
  quels (`[extra: string]: unknown` côté TypeScript, `#[serde(flatten)]
  extra` côté Rust). Un champ absent prend sa valeur par défaut.

## Entités Guiterm

`host`, `group`, `key`, `snippet`, `sql-connection`, `icon` : le JSON de
`termius_core::guivault::entity::Payload`, décrit dans le dépôt Guiterm.

`runbook` : `{ "kind": "runbook", "runbook": <termius_core::model::Runbook> }`
— `id`, `name`, `description`, `steps[] { id, title, notes, action, scope
{ tags, groups }, onFailure, approval }`, `action` à tag `kind` (`command
{ command }`, `program { programText }`, `playbook { relayHostId,
relayHostLabel, playbook, inventory }`). Synchronisé par Guiterm comme un
snippet (`Payload::Runbook`, dans les deux sens) : un runbook écrit ici
arrive dans son panneau Runbooks, et inversement.
L'interface web les lit et les écrit (`web/src/lib/types.ts`, formulaires
dans `web/src/components/forms/`) ; ce dépôt vérifie que ce qu'elle produit
est relu par `termius-core` (voir `CLAUDE.md`, section vérification).

## Secrets (gestionnaire de mots de passe)

`login`, `note`, `card`, `identity`, `aws`, `api-key`, `account` : définis dans
[`crates/guivault-items`](../crates/guivault-items/src/lib.rs) (Rust) et
`web/src/lib/types.ts` (TypeScript). Modelés sur les types de Bitwarden pour
que l'import et l'export soient sans perte. Les fixtures
`crates/guivault-items/tests/web-items.json` sont écrites par les tests du
web et relues par le crate : les deux définitions ne peuvent pas diverger
sans qu'un test le dise.

Champs communs (`SecretBase`) : `id`, `name`, `groupId`, `tags`,
`favorite?`, `reprompt?` (redemander le mot de passe maître avant d'afficher,
copier, remplir ou modifier — le `reprompt` de Bitwarden, importé et exporté
avec lui), `notes?`, `fields?` (champs libres `{ name, value, type:
text|hidden|boolean }`), `icon?` (une icône choisie, comme celle d'un hôte :
de la banque de Guiterm, ou l'id d'un item `icon` du vault ; elle passe
avant l'icône du site d'un identifiant).

| `kind` | Champs propres |
|---|---|
| `login` | `username`, `password`, `uris[] { uri, match? }`, `totp` (URI `otpauth://` ou secret base32), `passkeys[]`, `passwordHistory[] { password, changedAt }`, `autoType? { enabled?, sequence?, windows?[] { title, sequence? } }` (saisie automatique de l'application, `lib/autotype.ts`), `accountId?` (le compte repris, voir plus bas), `favicon?` (l'icône du site : `data:image/png;base64,…`, 64 px au plus, `web/src/lib/siteIcon.ts`) |
| `note` | `content` |
| `card` | `cardholderName`, `brand`, `number`, `expMonth`, `expYear`, `code` |
| `identity` | `title`, `firstName`, `middleName`, `lastName`, `username`, `company`, `ssn`, `passportNumber`, `licenseNumber`, `email`, `phone`, `address1..3`, `city`, `state`, `postalCode`, `country` |
| `aws` | `authType` (`sso` \| `keys`), `ssoSessionName`, `ssoStartUrl`, `ssoRegion` (le `AwsSsoSession` de Guiterm), `accessKeyId`, `secretAccessKey` (le secret), `mfaSerial`, `region` (défaut), `profiles[] { name, accountId, roleName, region }` (le `AwsProfile` de Guiterm) |
| `api-key` | enveloppe `{ "kind": "api-key", "apiKey": { … } }` : `service`, `url`, `keyId` (partie publique), `secret`, `scopes`, `expiresAt` (`AAAA-MM-JJ` ou vide) |
| `account` | `username`, `password`, `passwordHistory[]` |

Un accès `aws` est de quoi réécrire `~/.aws/config` (et
`~/.aws/credentials` pour des clés) sur un autre poste : la fiche web le
montre prêt à copier (`awsConfigText` dans `web/src/lib/items.ts`). Guiterm
fait les deux sens depuis son panneau Identités AWS (`guivault/aws.rs`) :
enregistrer une session SSO locale et ses profils dans le coffre, et écrire
un accès du coffre dans `~/.aws/config` — puis `aws sso login`.

Un **compte** (`account`) est un utilisateur et un mot de passe partagés :
un identifiant (`login.accountId`) ou un hôte SSH ou RDP (`host.accountId`,
que Guiterm garde et propose dans son formulaire d'hôte) **du même vault**
le reprend. L'élément
garde une **copie** de l'utilisateur et du mot de passe (`secrets.password`
pour un hôte qui s'authentifie par mot de passe), et c'est la copie qui
fait foi pour remplir ou se connecter : un client qui ignore les comptes
(une ancienne extension, `gv`) lit l'élément comme avant.
L'interface web réécrit les copies quand elle enregistre le compte
(`syncLinked` dans `web/src/lib/accounts.ts`), et un compte protégé
(`reprompt`) protège ce qui le reprend. Compte supprimé ou déplacé : les
éléments gardent leur dernière copie.

Guiterm à la révision `dde4cf2` de `guivault-items` ne connaît pas
`account` : il ignore ces items avec un avertissement à chaque synchro, et
perd `accountId` d'un hôte qu'il réécrit (l'hôte garde sa copie, le lien
disparaît).

Une **passkey** est le `fido2Credentials` de Bitwarden : `credentialId`,
`keyType`, `keyAlgorithm`, `keyCurve`, `keyValue` (clé privée PKCS#8 en
base64 — le secret), `rpId`, `rpName?`, `userHandle`, `userName?`,
`userDisplayName?`, `counter`, `discoverable`, `createdAt`. L'interface web
les stocke, les importe, les exporte et les affiche ; une page web ne peut
pas jouer l'authentificateur WebAuthn, donc ni en créer ni s'en servir.
C'est le rôle d'un client natif (Guiterm) ou d'une extension.

### Références entre champs

Un champ texte peut contenir `{REF:<voulu>@<cherché>:<texte>}`, la syntaxe
de KeePass (`web/src/lib/references.ts`). Par exemple, `{REF:P@I:<id>}` dans
un mot de passe vaut le mot de passe de l'élément `<id>` : un mot de passe
partagé par plusieurs identifiants n'est tenu qu'à un seul endroit.

| Lettre | Voulu | Cherché |
|---|---|---|
| `T` | nom | nom contenant le texte |
| `U` | utilisateur (identifiant, compte, identité ; `keyId` d'une clé d'API) | idem |
| `P` | mot de passe (identifiant, compte ; `secret` d'une clé d'API) | idem |
| `A` | première adresse d'un identifiant, `url` d'une clé d'API | idem |
| `N` | notes (contenu d'une note) | idem |
| `I` | id | id exact, avec ou sans tirets, sans casse (un UUID KeePass en 32 caractères hexadécimaux) |
| `O` | — | un champ personnalisé contenant le texte |

Une recherche autre que `I` prend le premier élément, par nom, dont le
champ contient le texte (casse comprise, comme KeePass).

L'item garde le texte de la référence : c'est ce que montre et réécrit le
formulaire, ce qu'exportent les exports et ce que lit Guiterm. Le
formulaire l'insère sans taper d'id (le bouton « Reprendre la valeur d'un
autre élément » à côté de l'utilisateur et du mot de passe d'un
identifiant ou d'un compte, de l'identifiant et du secret d'une clé d'API :
on choisit le champ et l'élément), et dit sous le champ d'où vient la
valeur — la valeur elle-même seulement si elle n'est pas secrète.
La valeur est résolue au moment de s'en servir : fiche, liste, copie,
remplissage de l'extension et d'Android, saisie automatique, lien de
partage (qui emporte la valeur), `gv` (`get`, `run`, AWS, Git ; une
référence qui ne se résout pas y est une erreur). Le miroir Rust de
`references.ts` est `guivault-items::references`, pour Guiterm le jour où
il s'en servira. Les séquences de saisie automatique ne
sont pas résolues ; leurs `{USERNAME}` et `{PASSWORD}` prennent déjà la
valeur.

La résolution se fait **dans le même vault** seulement, parmi les éléments
qu'on a pu ouvrir : un élément restreint qu'on ne lit pas n'y est pas. Un
élément qui lit un élément protégé (`reprompt`) est protégé lui aussi. Une
référence s'arrête à 12 niveaux. Une référence sans cible, circulaire ou
trop profonde reste telle quelle, et la fiche le signale. La santé juge
le secret sur l'élément visé, pas sur ceux qui le référencent.

## Exports

- **GuiVault JSON** (`format: "guivault-export"`, `version: 1`) : `vault
  { id, name }`, `groups[]` (les dossiers, pour reconstruire l'arborescence)
  et `items[]` (des payloads tels quels, tous types confondus).
- **GuiVault JSON chiffré** (`format: "guivault-export-encrypted"`) : `kdf`,
  `kdf_salt` (base64), `blob` (base64) = `seal(key, json, "guivault/v1/export")`
  avec `key = HKDF(Argon2id(mot de passe, sel), "guivault/v1/export")`.
  Réimportable ici ; lisible par tout client qui a `guivault-crypto`.
- **CSV Bitwarden** : identifiants, comptes (en identifiants sans site) et
  notes seulement (le format n'a pas de colonnes pour le reste).

Imports reconnus : les deux formats ci-dessus, Bitwarden JSON (en clair ou
protégé par mot de passe — PBKDF2 ou Argon2id, `EncString` type 2) et CSV,
les CSV de Chrome, Firefox, LastPass, KeePassXC, **1Password** (`Title, Url,
Username, Password, OTPAuth, Favorite, Archived, Tags, Notes` : code TOTP,
favori et étiquettes repris) et **Proton Pass** (`type, name, url, email,
username, password, note, totp, …, vault` : l'utilisateur, sinon l'adresse ;
le vault devient un dossier ; cartes, identités et alias, dont le CSV ne
donne pas les champs, deviennent des notes, et on le dit), ou tout CSV dont
les colonnes se reconnaissent (`web/src/lib/importers.ts`). Pas encore : le
`.1pux` de 1Password et l'export JSON de Proton Pass, plus complets.

**Bases KeePass** (`.kdbx`, KDBX 3.1 et 4 — KeePass 2, KeePassXC, KeeWeb ;
`web/src/lib/kdbx.ts`) : déchiffrées ici avec le mot de passe maître et le
fichier clé éventuel (lecture par `kdbxweb`, Argon2 de `@noble/hashes`,
plafonné à 2 Gio de mémoire). Chaque entrée devient un identifiant — ou une
note si elle n'a que des notes — avec : utilisateur, mot de passe, adresse,
notes, étiquettes ; champs personnalisés (protégés → masqués) ; TOTP
(`TimeOtp-*` de KeePass 2.47+, `otp` de KeePassXC, `TOTP Seed`/`TOTP
Settings` de l'ancien KeePassXC) ; historique des mots de passe ; saisie
automatique (séquence, fenêtres associées, désactivée) ; expiration (en
champ « Expiration (KeePass) ») ; pièces jointes (envoyées chiffrées après
l'élément). Les groupes deviennent des dossiers ; la corbeille de la base
n'est pas importée. Une référence `{REF:…@I:…}` vise l'élément importé
(l'UUID KeePass est remplacé par son id) ; celle qui ne trouve pas sa cible
dans la base est gardée telle quelle, avec un avertissement. Tests contre de vraies bases écrites par KeePass 2.61
(`web/src/lib/fixtures/kdbx/`, régénérées par `make.ps1` : KeePassLib depuis
PowerShell 5.1 — script en UTF-8 avec BOM).

## Intégrer à Guiterm

Le jour où Guiterm affiche les secrets, dans l'ordre :

1. **Fait** (Guiterm dépend de `guivault-items`) : `sync.rs` reconnaît
   `SecretItem::is_secret_type` et passe sans bruit — ni avertissement,
   ni état de synchro. Le point qui compte : un item qui entrerait dans
   `state.items` sans exister localement serait pris pour une suppression
   locale et **effacé côté serveur** à la synchro suivante. Tant que
   Guiterm ne stocke pas les secrets, il ne doit pas les voir ; le test
   `web_secrets_are_left_alone_by_sync` le garantit.
2. **Ajouter à `Payload`** des variantes qui délèguent : `Login { login:
   guivault_items::Login }`, etc. `to_json`/`from_json` marchent tels quels
   (`serde(tag = "kind")` des deux côtés) — mais seulement une fois
   l'étape 3 en place, pour la raison ci-dessus : `collect` doit alors les
   émettre et `apply` les ranger.
3. **Stocker localement** : les secrets n'ont pas leur place dans
   `workspace.json` (en clair sur disque) — les garder dans le coffre local
   (`core::vault`) ou dans un fichier chiffré à part, à l'image de ce qui
   est fait pour les mots de passe d'hôtes.
4. **Panneau « Coffre »** dans la barre latérale : liste, fiche, formulaire,
   TOTP, générateur — l'interface web (`web/src/components/`) est le modèle,
   mêmes libellés et mêmes composants (`EntityRow`, `list-row`…).
5. **Passkeys** : Guiterm est un client natif, il peut s'enregistrer comme
   authentificateur (Windows Hello / passkey provider) et utiliser
   `keyValue`. Les compteurs (`counter`) doivent alors être réécrits dans
   l'item après chaque assertion.
6. **Remplissage automatique** : `uris[].match` suit la sémantique de
   Bitwarden (`domain` par défaut) — c'est ce qu'une extension navigateur
   lirait.
