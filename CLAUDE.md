# GuiVault — notes pour travailler dans ce dépôt

Serveur de coffre zero-knowledge pour Guiterm (`~/gui-termius`, même auteur,
même stack : Rust 2024 / axum / sqlx / PostgreSQL, rustls uniquement). Voir
`README.md`, `docs/ARCHITECTURE.md` (fonctionnement), `docs/SECURITY.md`
(modèle de menace ; la politique de divulgation est `SECURITY.md` à la
racine), `docs/FORMATS.md` (les formats octet par octet), `docs/API.md` (routes), `docs/ROADMAP.md` (pistes
d'amélioration, à cocher au fur et à mesure), `docs/ANDROID.md`
(environnement Android du poste, plan de l'application et de la bulle).

## Règle n°1

**Le serveur ne voit jamais un secret en clair et ne possède aucune clé.**
Toute fonctionnalité qui aurait besoin que le serveur déchiffre quelque
chose est à reconcevoir côté client. Les seules primitives crypto que le
serveur exécute : hachage Argon2id de la clé d'auth, SHA-256 des jetons,
HMAC pour les sels fictifs de prelogin, et la **vérification** des
signatures WebAuthn des passkeys (`src/webauthn.rs`, `docs/PASSKEYS.md` —
il ne déchiffre rien : la user key reste sous la clé que seule la PRF donne).

## Structure

- `crates/guivault-crypto` — hiérarchie de clés et enveloppes (`key_file.rs` :
  le fichier clé d'un coffre local, lu comme KeePass, miroir de
  `web/src/lib/keyFile.ts`). Consommé par
  Guiterm en dépendance git : **ne pas casser les formats binaires** (octet
  de version `0x01` en tête de chaque blob ; en ajouter un nouveau plutôt
  que changer le sens de l'existant). Tout format nouveau ou changé (blob,
  `coffre.json`, sauvegarde, export) se décrit dans `docs/FORMATS.md` et se
  relit par `gv recover` (`guivault-cli/src/recover.rs`). Versions des crates crypto alignées
  sur celles de Guiterm (`argon2 0.5`, `chacha20poly1305 0.10`, …) pour
  qu'elles s'unifient dans son binaire.
- `crates/guivault-protocol` — types JSON. Même contrainte de compatibilité.
- **Manifeste de vault** (`guivault-crypto/src/manifest.rs`, web
  `lib/manifest.ts` + `session.ts`, alerte `components/IntegrityBanner.tsx`) : **actif**
  depuis le 2026-10-26 (`AUTO_ENABLE_MANIFEST`, Guiterm ≥ 4.2.0 pour écrire
  dans un vault qui en a un), détail dans `docs/MANIFESTE.md`. Toute nouvelle
  route qui écrit ou supprime un item doit porter le manifeste
  (`db::next_manifest` / `store_manifest` côté serveur, `withManifest` côté
  web), sinon elle casse sur tout vault existant.
- `crates/guivault-items` — formats en clair des secrets (`login`, `note`,
  `card`, `identity`, `aws`, `api-key`, `account`), miroir Rust de `web/src/lib/types.ts`, à consommer
  par Guiterm le jour de l'intégration (plan dans `docs/ITEMS.md`). Champs
  inconnus conservés (`flatten extra`), tout absent = défaut. Fixtures
  `tests/web-items.json` écrites par `GUIVAULT_WRITE_VECTORS=1 npx vitest
  run` : changer un type ici, c'est le changer là-bas, et régénérer.
  `references.rs` : les `{REF:…}`, miroir de `web/src/lib/references.ts`
  (même règle des deux côtés), dont se sert `gv`.
- `crates/guivault-cli` — `gv`, le coffre en ligne de commande
  (`docs/CLI.md`) : une bibliothèque (`login`, `unlock`, `sync`, `resolve`,
  `aws_credential_process`, `git_credential`, `download_attachment`, `set`
  (un champ), `create`, `delete` — les écritures, toutes par `write` : avec
  le manifeste, d'après le serveur ;
  `recover.rs` = `gv recover`, lit coffre local, sauvegarde du serveur et
  export **sans serveur**, d'après `docs/FORMATS.md` ; `store.rs` ce qui est gardé
  sur le disque, `vault.rs` les champs lus (et écrits) génériquement dans le JSON des
  items, `completion.rs` les scripts bash/zsh/fish — une commande ou une
  option nouvelle s'y ajoute) et `main.rs` (arguments à la main, invites sur le terminal). Son
  test `tests/cli.rs` lance un vrai serveur, comme `tests/api.rs`.
- `crates/guivault-local` — le coffre local de l'app (`docs/APP.md`) : un
  dossier qui garde **exactement ce que garde le serveur** (mêmes types
  `guivault-protocol`, mêmes règles de révision, manifeste, corbeille,
  historique, mêmes codes d'erreur), sans clé ni crypto — la règle n°1 y
  vaut comme au serveur. Tout dans un `coffre.json` réécrit atomiquement
  sous `.lock`, pièces jointes à côté. **Une règle qui change dans
  `routes/items.rs`, `history.rs`, `attachments.rs` ou `validate.rs` change
  ici aussi.** `rpc.rs` : ce que l'interface de l'app lui envoie (une
  opération par méthode d'`api`, mêmes corps JSON que HTTP) ; la liste est
  dans `ops.json`, vérifiée par `tests/local.rs` et `web/src/lib/localHost.test.ts`.
- `crates/guivault-server` — `routes/` (une route par domaine), `db.rs`
  (lignes et requêtes partagées), `auth.rs` (extracteur `AuthUser`,
  jetons), `sessions.rs`, `validate.rs` (tailles des blobs), `audit.rs`,
  `admin.rs` (`guivault admin grant|revoke|list` : le rôle d'administrateur
  ne se donne que depuis le shell ; les routes sont dans `routes/admin.rs`),
  `webauthn.rs` (vérification WebAuthn en Rust pur, et un authentificateur
  logiciel pour les tests) et `routes/passkeys.rs` (connexion par passkey,
  `docs/PASSKEYS.md`), `routes/pin.rs` (le PIN de l'extension : une part
  par session, rendue contre un vérificateur, effacée au 5ᵉ mauvais essai
  ou quand la session est révoquée — `docs/DEVERROUILLAGE.md`),
  `mail.rs` (e-mails facultatifs : envoyés après la transaction, en
  arrière-plan — **rien ne doit en dépendre**, une route n'attend jamais
  un envoi ; ni secret, ni nom de vault, ni autre lien que
  `GUIVAULT_PUBLIC_URL` dans un message ; chaque message s'écrit en
  français **et** en anglais, `text(fr, en)`, le destinataire reçoit la
  langue de son compte — `users.language`, `PUT /users/me/language` —, les
  deux sinon),
  `backup.rs` (sauvegardes vérifiées, `guivault backup` ; **une migration
  qui crée une table l'ajoute à `backup::TABLES`**, dans l'ordre des clés
  étrangères — sinon les sauvegardes échouent, c'est voulu),
  `migrations/` (sqlx, embarquées, appliquées au démarrage), `web.rs`
  (sert `web/dist` embarqué par `include_dir!`, CSP stricte ; `build.rs`
  crée le dossier vide s'il manque pour que ça compile sans Node).
- `app-tauri/` — l'application (Windows d'abord, `docs/APP.md`) : Tauri 2,
  **workspace Cargo à part** (`cargo test` à la racine ne le construit pas),
  quatre commandes qui passent le coffre local à `guivault_local::rpc`.
  L'agent SSH (`src/ssh_agent/`, `docs/APP.md` « Agent SSH ») est la seule
  crypto de l'app, avec Windows Hello (`src/hello.rs`, `docs/APP.md`
  « Windows Hello ») : `protocol.rs`/`purpose.rs` copiés de Guiterm (à garder
  identiques), les clés confiées par `components/SshAgent.tsx`.
  Son interface est `web/app/` (`AppWelcome` : serveur ou coffre local,
  puis `App` tel quel), construite dans `web/dist-app` par `npm run build:app`.
  Après un changement de comportement de l'app, passer `npm run test:app`
  (vrai binaire piloté par WebDriver ; un scénario de plus dans
  `web/app/e2e/run.mjs` pour une fonction nouvelle), puis construire et
  lancer le vrai `.exe` Windows (recettes dans `docs/APP.md`). Publier une
  version de l'app : tag `app-v<version>`, puis `node
  scripts/verify-app-release.mjs app-v<version>` **avant** de publier le
  brouillon (`docs/APP.md`, « Mises à jour » — clé de signature hors du
  dépôt, `latest.json` servi par la pré-release `app-updater`). Ce qu'un
  coffre local n'a pas se masque par `supports(méthode)` ; `session.local`
  sert aux libellés (nom du coffre au lieu de l'e-mail, « Fermer le coffre »).
  **Android** (`docs/ANDROID.md`) : le crate est une bibliothèque (`lib.rs`,
  `mobile_entry_point`), ce qui n'existe qu'au bureau est sous
  `cfg(desktop)` ; `gen/android` est versionné (Kotlin de la bulle :
  `BubblePlugin.kt`, `BubbleService.kt`, de la biométrie :
  `BiometricPlugin.kt`, des archives de coffre : `CoffreFilePlugin.kt`,
  des icônes des sites : `SiteFetchPlugin.kt`,
  du remplissage des autres applications :
  `GuiVaultAutofillService.kt`, `AutofillIndex.kt`, `AutofillActivity.kt` —
  `docs/REMPLISSAGE.md`, marges : `MainActivity.kt`) ; on
  construit depuis une copie Windows (`scripts/android-sync.sh`,
  `scripts/android/*.ps1`). Côté interface : `web/app/src/mobile.ts`
  (`isMobile`, coffres de l'appareil, marges), `android.ts` (interface
  `GuiVaultAndroid` de `MainActivity.kt` : écran caché aux captures,
  presse-papiers sensible), `bubbleBridge.ts`,
  `biometricBridge.ts` (→ `src/lib/biometric.ts`, `BiometricSetting` ; sous
  Windows, le même pont mène à Windows Hello),
  `siteFetchBridge.ts` (icônes des sites : `site_fetch.rs` au bureau,
  `SiteFetchPlugin.kt` sous Android),
  `android.ts` pose aussi l'`OtpauthBridge` (un lien `otpauth://` ouvert
  avec GuiVault : `OtpauthActivity.kt` → `components/OtpauthHost.tsx`,
  `lib/otpauthOpen.ts` ; le scan par caméra est `components/QrScanner.tsx`,
  la lecture `lib/qr.ts`, `docs/ANDROID.md` « Codes 2FA »),
  `coffreFileBridge.ts` (exporter / importer un coffre en `.zip` :
  `CoffreFilePlugin.kt`, `guivault_local::export_coffre`/`import_coffre`,
  `CoffreExport`),
  `autofillBridge.ts` (→ `src/lib/autofill.ts`, `AutofillSetting` dont
  `AutofillFeeder`, qui confie l'index du coffre ouvert, et
  `AutofillSaveHost` : « Enregistrer dans GuiVault ? », `PendingSave.kt` →
  `lib/autofillSave.ts` → formulaire pré-rempli par `lib/pendingDraft.ts`).
- `web/` — l'interface web, Vite + React 19 + TypeScript + Tailwind 3.
  **Refonte (2026-10-21) : on se sépare de la charte de Guiterm.** Faite
  pour le web, l'extension et le mobile (le web sous 768 px : barre
  d'onglets `MobileNav`, onglet « Réglages » = `#/more` / `MobileMenu`,
  styles `m-*` dans `src/touch.css`, transitions et glisser entre onglets
  dans `MobilePager.tsx`). Maquettes, jetons,
  briques (`Page`, `SettingRow`, `InfoTip`, `ItemTile`) et règles (pas de
  paragraphes, troncature, responsive) dans `docs/DESIGN.md` et
  `docs/design/canvas/` ; tout nouvel écran suit ce design. `src/index.css`
  (jetons et primitives `.btn`, `.input`, `.card`, `.tile`, `.nav-item`…)
  et `src/touch.css` (le tactile ; `hooks/useMediaQuery.ts`) sont désormais
  propres à GuiVault, comme `EntityRow.tsx` (prop `tile`). Restent copiés
  de `~/gui-termius/src`, à garder identiques (re-copier plutôt que
  diverger) : `components/ui-icons.tsx` (les icônes propres à GuiVault vont
  dans `secret-icons.tsx`), `components/icons.tsx` (banque d'icônes
  d'hôte), `ConfirmDialog.tsx`, `hooks/useModalSurface.ts`,
  `hooks/useResizablePane.ts` (poignées de redimensionnement ;
  `usePersistedPane.tsx` le complète en retenant la largeur dans
  `localStorage`), `lib/focusTrap.ts` et `lib/hostKinds.ts`.
  `lib/vaultTree.ts` en est une copie avec deux écarts documentés en tête.
  `lib/preferences.ts` garde les accents nommés et les tailles de ligne de
  Guiterm (les dossiers s'y colorent par nom d'accent), avec ses propres
  défauts (fond « Graphite », accent « Pervenche », Geist) et pose les
  variables CSS sur `<html>` ; `components/AppearanceSettings.tsx` est sa page de réglages,
  partagée par `SettingsPage` et le popup de l'extension. Le logo est
  `src/assets/logo.png` (+ `logo-gray.png`, la version « verrouillé »),
  généré avec les icônes de l'extension depuis `logo_GuiVault.png` à la
  racine. Le reste :
  - `lib/crypto.ts` — port de `guivault-crypto` (`@noble/*`). Tout
    changement de format doit passer par les deux vecteurs d'interop :
    `cargo run -p guivault-crypto --example vectors > web/src/lib/crypto.vectors.json`
    et `GUIVAULT_WRITE_VECTORS=1 npx vitest run` (écrit
    `crates/guivault-crypto/tests/web-vectors.json`).
  - `lib/offline.ts` — la copie hors ligne (IndexedDB, par appareil,
    désactivée par défaut) : ce que le serveur garde, ouvert par
    `session.openOffline` en lecture seule (rôles `reader`) ; `public/sw.js`
    garde l'interface web pour qu'elle s'ouvre sans le serveur (réseau
    d'abord, jamais l'API). `OfflineSetting` : le réglage, web et popup.
  - `lib/persist.ts` — la session mise à plat, même format pour l'extension
    (`chrome.storage.session`) et le web (`sessionStorage` : survit au
    rechargement, pas à l'onglet), avec le délai d'inactivité « Verrouiller
    après » (Paramètres › Sécurité, `localStorage`).
  - `lib/api.ts` (HTTP, rafraîchissement des jetons, SSE via `fetch`) —
    `api` est une **façade** sur le transport actif (`setTransport`) ; une
    méthode que le transport n'a pas répond `501 local_unsupported`, et
    l'interface demande `supports(méthode)` avant de la proposer.
    `lib/localHost.ts` : le transport du coffre local de l'app (hôte Tauri,
    `docs/APP.md`), ouvert par `session.createLocal` / `openLocal` (avec
    son fichier clé s'il en a un : `KeyFileNeeded` sinon ; `setLocalKeyFile`,
    composant `KeyFileField`) ;
    une méthode ajoutée à `api` qui a un sens sans serveur s'ajoute là, à
    `rpc.rs` et à `ops.json`. `serverConnection` : une seconde connexion
    HTTP (ses jetons à elle), pour `lib/transfer.ts` — copier un coffre
    local vers un serveur et l'inverse (`docs/TRANSFERT.md`,
    `TransferDialog`, pont `coffreBridge` de l'app), par `POST
    /vaults/{id}/import` (miroir `LocalVault::import_items`).
    `lib/coffreSync.ts` : synchroniser avec une copie du même coffre
    (`SyncCoffreDialog`), ouverte dans le « pair » de l'app
    (`coffreBridge.peer`, commandes `peer_*`) ; fausse extrémité partagée
    des tests : `lib/memoryEnd.testing.ts`.
    `lib/session.ts` (compte déverrouillé, vaults, items, partage),
    `lib/types.ts` (protocole en snake_case + entités Guiterm en camelCase,
    **même JSON que `termius_core::guivault::entity::Payload`** : un item
    écrit ici doit être relu par Guiterm — les champs inconnus sont
    conservés via `[extra: string]: unknown`).
  - `lib/syncedSettings.ts` — les réglages qui suivent le compte (blob
    sous la user key, `/users/me/settings`), en sections :
    `lib/settingsSections.ts` (apparence, générateurs) ; le popup ajoute
    `extension`. Un nouveau réglage partagé = une section, et
    `settingsChanged(key)` là où il s'enregistre.
  - `lib/reprompt.ts` + `components/Reprompt.tsx` — les éléments protégés
    (`SecretBase.reprompt`) : **tout nouvel endroit qui affiche, copie,
    remplit, tape ou modifie un secret passe par `useReprompt()`** (ou
    `Guarded` pour un code 2FA) ; le popup héberge la question par
    `useRepromptHost`, le service worker de l'extension refuse de remettre un
    élément protégé à la page.
  - `lib/clipboard.ts` — tout ce que l'app copie passe par `copyText` et
    s'efface au bout du délai réglé (section synchronisée `clipboard`),
    seulement s'il est encore dans le presse-papiers ; le popup de
    l'extension confie l'effacement au service worker (`setClearScheduler`,
    document hors écran dans Chrome).
  - `lib/attachments.ts` — les pièces jointes (`docs/PIECES-JOINTES.md`) :
    une clé par fichier dans l'item (`SecretBase.attachments`), morceaux de
    1 Mio (`crypto.ts`), joindre/retirer = une écriture de l'item à elle
    seule, hors du formulaire (`AttachmentsPanel` sous la fiche). Côté
    serveur `routes/attachments.rs` ; un item déplacé emmène ses fichiers
    (`moveItem`), les exports ne les contiennent pas.
  - `lib/autotype.ts` — la saisie automatique à la KeePass (séquences,
    fenêtres ; pur, testé) ; `lib/platform.ts` le pont que **seule
    l'application** pose (`web/app/src/autotypeBridge.ts` → commandes de
    `app-tauri/src/autotype.rs`, Windows) ; `components/AutoType.tsx`
    (raccourci global, bouton de la fiche, section du formulaire,
    Paramètres › Saisie automatique). Sans pont (web, extension, Linux),
    rien n'en est montré. `Login.autoType` est dans `guivault-items`.
    Même schéma pour le reste de ce que seule l'application sait faire
    (`docs/APP.md`, « Le poste ») : presse-papiers natif (`clipboardBridge`,
    `app-tauri/src/clipboard.rs`), verrouillage par le système et zone de
    notification (`systemBridge`, `system.rs`, `tray.rs`, réglages
    `lib/appSettings.ts` / `components/AppSettings.tsx`), sauvegardes du
    coffre local (`backupBridge`, `components/LocalBackups.tsx`,
    `crates/guivault-local/src/backup.rs`).
  - `lib/accountPasskeys.ts` — se connecter avec une passkey (PRF de
    WebAuthn, `docs/PASSKEYS.md`) ; `components/PasskeySettings.tsx`
    (Paramètres › Sécurité) et le bouton de `LoginScreen`. À ne pas
    confondre avec les passkeys rangées dans un identifiant (`Passkey`).
  - `lib/sends.ts` — les liens de partage, texte, élément ou fichier
    (secret dans le fragment `#/send/<id>/<secret>`, jamais vu par le
    serveur ; un fichier se télécharge avec le jeton d'une heure que donne
    l'ouverture) ; `SendView` est la
    page publique qui les ouvre (hors session, avant l'écran de connexion),
    `SendsPage` la liste de l'auteur et le dialogue « Partager par lien ».
  - Accès d'urgence : dans `lib/session.ts` (`emergencyVaults`, à part des
    vaults dont on est membre, lecture seule ; `findVault` pour les deux),
    `components/EmergencySettings.tsx` (Paramètres › Accès d'urgence, et le
    bandeau du donneur).
  - `lib/accounts.ts` — les comptes enregistrés (`account`) : un
    identifiant ou un hôte du même vault en garde une copie (`accountId`),
    réécrite par `syncLinked` **à chaque écriture d'un compte** (page du
    vault, `vaultops.savePayload` de l'extension) ; `AccountCallout` montre
    une copie en retard.
  - `lib/rights.ts` + `components/RightsDialog.tsx` — les droits par
    élément (`docs/DROITS.md`) : groupes du vault (`VaultGroups.tsx`),
    règles d'écriture (même règle que `db::require_item_write`), lecture
    restreinte (`setItemReaders`, `repairItemKeys` dans `session.ts`).
    **Toute écriture d'un item passe par `putPayload` / `sealingKey`** : un
    élément restreint se scelle sous sa clé propre, jamais sous celle du
    vault.
  - `lib/siteIcon.ts` — les icônes des sites (`Login.favicon`) : choisies
    et redessinées ici, demandées au site par l'app de bureau (pont
    `siteFetchBridge`, `app-tauri/src/site_fetch.rs`) ou le service worker
    de l'extension (`extension/src/siteIcons.ts`), sinon par le relais du
    serveur (`siteIconSource`, `routes/site_icons.rs` : adresses privées
    refusées, seuls des octets d'image en sortent). Réglage par appareil,
    désactivé par défaut ; afficher seulement ce que rend `faviconOf` (une
    image `data:` matricielle).
  - `lib/references.ts` — les références `{REF:…}` de KeePass entre
    champs, résolues dans le même vault à l'usage (`resolveAll` /
    `forUse` : fiche, copie, extension, Android, saisie automatique),
    jamais à l'écriture : **tout nouvel endroit qui se sert d'un secret
    prend l'élément résolu** ; le formulaire et les écritures, l'élément tel
    quel. Le formulaire les insère par `forms/ReferencePicker.tsx` ; une
    règle qui change ici change dans `guivault-items/src/references.rs`.
  - `lib/duplicates.ts` — les doublons (onglet « Doublons » de la santé,
    fusion par `MergeDuplicates`) et « Dupliquer » (copie sans pièces
    jointes ni passkeys).
  - `lib/health.ts` — le rapport de santé (`HealthPage`, « Santé du
    coffre ») : tout est calculé ici ; les fuites (k-anonymat) et la liste
    des sites à 2FA passent par les relais du serveur (`routes/lookups.rs`).
  - `lib/items.ts` (secrets vides, ligne secondaire, recherche, `~/.aws/config`),
    `lib/generator.ts` (+ `wordlist.ts`, liste EFF), `lib/sshkey.ts` (clés
    OpenSSH, testées contre `ssh-keygen`), `lib/totp.ts`, `lib/qr.ts`,
    `lib/csv.ts`, `lib/bitwarden.ts` (JSON en clair ou protégé, CSV),
    `lib/kdbx.ts` (bases KeePass, chargé à la demande ; `kdbxweb`, dont
    `@xmldom/xmldom` est forcé en version corrigée par `overrides` dans
    `package.json` — fixtures réelles dans `lib/fixtures/kdbx/`),
    `lib/importers.ts` / `lib/exporters.ts` (formats dans `docs/ITEMS.md`).
  - `extension/` — l'extension de navigateur (MV3), même `node_modules`,
    importe `../../src/lib/*` et quelques composants. `docs/EXTENSION.md`.
    Verrouiller garde la session du serveur (`store.ts`, `locked`) ; on la
    rouvre par `Unlock.tsx` / `unlockFlow.ts` — mot de passe, passkey propre à
    l'extension, PIN adossé au serveur (`docs/DEVERROUILLAGE.md`, clés dans
    `src/lib/unlockKeys.ts`) ; rien de ce qui reste verrouillé n'est une clé.
    Ce que l'extension ne peut pas signer elle-même (clé de sécurité au
    second facteur, passkey d'un téléphone) passe par la **page relais** du
    serveur (`#/relay/…`, `src/lib/relay.ts`, `RelayView`, côté extension
    `relay.ts`), dans une fenêtre que l'extension ouvre et lit.
    Coffre local : `nativeHost.ts` (canal vers l'hôte natif de l'app,
    `app-tauri/src/native_host.rs`) + `backend.ts` (serveur ou coffre local,
    à appeler partout où la session revient) ; inscription de l'hôte :
    `app-tauri/src/browser.rs` ; test : `e2e/native.spec.ts`.
    Le script de page (`content.ts`) voit la page par `dom.ts` (shadow
    roots, y compris fermées) ; ce qui décide pour un cadre — son URL à lui,
    jamais celle de l'onglet sans confirmation — est dans `frames.ts`.
    Ce qu'il injecte a ses styles à lui (en tête de `content.ts`, mêmes
    teintes que `index.css`, thème du système), la police du système et le
    logo en SVG en ligne : rien n'est chargé depuis l'extension, qu'une page
    pourrait sonder.
    **Corpus** : `extension/e2e/` (pages piégeuses sous de faux domaines
    `*.test`, l'extension réelle chargée, session amorcée sans serveur),
    `npm run test:ext`, dans le CI ; un site qui résiste = une page de plus
    dans `e2e/fixtures/` et un cas dans `autofill.spec.ts`. Le popup ouvert
    comme une page n'a pas `activeTab` : pour un test Playwright du popup,
    ouvrir `popup.html?tab=<id>`.
  - `components/` — une page par route (`VaultPage`, `VaultSettings`,
    `ToolsPage` import/export, `TrashPage` corbeille, `SettingsPage`
    apparence/compte/sécurité/sessions, `InvitationsPage`, `GeneratorPanel`,
    `AdminPage` administration du serveur, si `user.is_admin`),
    `SearchPalette` (Ctrl+K, tous les vaults), `ItemHistory` (versions d'un
    élément), `MergeDialog` (+ `useMerge`, logique dans `lib/merge.ts` : un
    enregistrement refusé pour modification concurrente se fusionne champ
    par champ — page du vault et popup ; une nouvelle écriture depuis un
    formulaire de modification passe par lui ; une *petite* écriture — un champ, hors formulaire — passe par
    `session.changeItem`, rejouée sur la version du serveur), `ShortcutsHelp` (« ? ») — les raccourcis à une touche passent
    par `lib/keyboard.ts` (`plainShortcut` : ni en saisie, ni sous une
    fenêtre). Un `onClose` passé à une fenêtre (`useModalSurface`) doit être
    stable (`useCallback`) : le hook rend le focus à l'ouvreur quand il
    change. `forms/` : un formulaire par type d'item (`SecretBits.tsx` = tronc commun des secrets ;
    `common.tsx` : `FormShell`, et `useSeed` qui reprend un brouillon —
    un nouveau formulaire lit ses valeurs de départ par `useSeed`),
    `IconPicker.tsx` (le sélecteur de Guiterm, sans Tauri : « Mes icônes »
    sont les items `icon` du vault), `secret-icons.tsx` pour les icônes
    qui ne sont pas dans Guiterm. Un dossier a pour couleur un **nom
    d'accent** (`ACCENT_COLORS`), comme dans Guiterm — pas un hexadécimal.

Requêtes sqlx sans macros `query!` (pas de `DATABASE_URL` à la compilation,
build Docker sans base). Les colonnes `citext` se lisent avec `::text`.

## Vérifier

```bash
scripts/test-db.sh                   # Postgres jetable (Docker, port 55432)
cargo test                           # unitaires + tests/api.rs bout en bout
cargo clippy --all-targets           # doit être vide
cargo fmt --all --check              # le CI le bloque (max_width = 120)
cd web && npm test && npm run lint && npm run build   # Node 20 via nvm (`source ~/.nvm/nvm.sh`)
cd web && npm run build:ext                           # extension (dist-extension/, non embarquée)
cd web && npm run build:app                           # interface de l'app (dist-app/, embarquée par app-tauri)
cd app-tauri && cargo clippy --all-targets && cargo fmt --check   # l'app, workspace à part
cd app-tauri && cargo build && cd ../web && npm run test:app   # E2E de l'app : vrai binaire, WebDriver (Windows : docs/APP.md)
cd web && npm run test:ext                            # corpus de remplissage (Playwright, Chromium)
docker build -f docker/Dockerfile -t guivault:dev .
scripts/verify-web.sh <url> [commit]  # la page servie = le build reproductible de ce commit
```

`npm run build` produit `web/dist`, que `cargo build` embarque ensuite ;
pour voir l'interface, construire le web **avant** le serveur. En dev :
`cargo run` + `cd web && npm run dev` (port 1430, `/api` proxifié vers
8080). Pour un test navigateur réel, Playwright et son Chromium sont
installés dans `~/gui-termius/node_modules` (`import { chromium } from
"/home/glorin/gui-termius/node_modules/playwright/index.mjs"`).

`tests/api.rs` lance un vrai serveur sur un port libre contre une base
créée pour l'occasion, avec des clients qui font la vraie crypto. C'est là
qu'ajouter un scénario quand on ajoute une route — sans base joignable, les
tests s'ignorent avec un avertissement, ils n'échouent pas.

## Conventions

- Erreurs via `AppError` (`error.rs`) : code stable + message humain, 404
  plutôt que 403 quand l'existence d'une ressource est elle-même une
  information. Documenter tout nouveau code dans `docs/API.md`.
- Chaque action sensible écrit une ligne d'audit (`Audit::new("…")`),
  dans la même transaction que l'écriture.
- Ids de vaults et d'items choisis par le client (ils sont dans l'AAD).
- Commentaires en français, code et identifiants en anglais, comme Guiterm.
- Côté web : libellés en français, mêmes mots que Guiterm (« vault »,
  « hôte », « épingler », rôles `lecteur/éditeur/admin/propriétaire`),
  **toujours** passés par `t("…")` (`lib/i18n.ts` : le français est la
  clé ; paramètres `{0}` ; `plural(n, "…", "…")` pour un nombre ; une table
  de libellés au niveau du module : `translated(table, ["label"])`, jamais
  sans liste de champs si elle porte aussi des identifiants). Leur anglais
  va dans `src/i18n/en.json` — `node scripts/i18n.mjs` dit ce qui manque,
  `i18n.test.ts` le bloque ; le script de page de l'extension a son
  sous-catalogue (`--content`). Pas de phrase coupée en morceaux autour
  d'une variable ni d'accord fait à la main (`n > 1 ? "s" : ""`). Erreurs du
  serveur : par code (`lib/errorText.ts`, une phrase par nouveau code).
  L'aide d'un champ va *hors* du `<label>` (sinon elle entre dans son nom
  accessible) ; un éditeur composite prend `<Field group>`.
