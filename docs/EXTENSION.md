# Extension de navigateur

`web/extension/` — une extension MV3 (Chrome, Edge, Chromium ; Firefox ≥ 115
via `browser_specific_settings`) qui réutilise tel quel le code de
l'interface web (`web/src/lib/*` : crypto, API, session, TOTP, générateur,
correspondance d'URI) et ses formulaires : on y consulte, crée, modifie et
supprime les éléments de ses vaults. Le partage, l'import/export et les
réglages du compte restent dans l'interface web du serveur, qu'« Ouvrir le
coffre » ouvre.

## Construire et charger

```bash
cd web && npm run build:ext      # → web/dist-extension/
```

Chrome / Edge : `chrome://extensions` → mode développeur → « Charger
l'extension non empaquetée » → `web/dist-extension`. Firefox :
`about:debugging` → « Charger un module temporaire » → `manifest.json`.

Au premier clic : l'adresse du serveur GuiVault, l'e-mail, le mot de passe
maître et le délai de verrouillage.

## Ce qu'elle fait

- **Vaults** : « Identifiants sur cette page » quand une URI correspond à
  l'onglet actif (`uris[].match`, sémantique de Bitwarden — `domain` par
  défaut), puis chaque vault en section repliable, **tous types confondus**
  (identifiants, notes, cartes, identités, hôtes, dossiers, connexions,
  clés, snippets, icônes) avec des filtres par type. Sur un identifiant :
  « Remplir », copier l'utilisateur, copier le mot de passe ; en ouvrant un
  item : sa fiche (celle de l'interface web), **Modifier**, **Supprimer**,
  et ses **pièces jointes** à télécharger (`AttachmentsPanel`, en lecture :
  joindre un fichier se fait dans l'interface web, un sélecteur de fichier
  fermerait le popup).
  « Nouveau » propose tous les types, avec les formulaires de l'interface
  web, dans le vault de son choix ; un identifiant sans site reçoit l'URI de
  la page courante.
- **Enregistrer ce qu'on saisit** : à la soumission d'un formulaire de
  connexion, si le couple n'est pas dans le coffre, la page suivante montre
  une bannière « Enregistrer l'identifiant pour <site> ? » (avec le vault) ;
  si un identifiant du site a ce nom mais un autre mot de passe : « Mettre à
  jour ? » (l'ancien passe dans l'historique). Celui qu'on met à jour : le
  dernier rempli dans l'onglet s'il a ce nom, sinon le plus proche de la
  page ; jamais celui d'un autre sous-domaine (un autre compte : la bannière
  propose d'en enregistrer un nouveau), et rien du tout si l'un des
  identifiants du domaine a déjà ce couple (`extension/src/capture.ts`). La
  saisie attend deux minutes dans la mémoire de session du worker, jamais
  dans la page.
- **Ordre des identifiants** (menu, popup, raccourci) : le plus proche de la
  page d'abord — règle précise (exacte, préfixe, expression), puis même
  hôte, puis domaine parent, puis un autre sous-domaine du même domaine
  (`loginScore`, `src/lib/urimatch.ts`) ; à égalité, favoris puis nom.
- **Dans la page** : un bouton GuiVault sur le champ utilisateur (sinon un
  champ e-mail, sinon le mot de passe) de tout formulaire de connexion — y
  compris les connexions en deux étapes (champ utilisateur seul). Il ouvre
  toujours le menu des identifiants du site — même s'il n'y en a qu'un :
  on voit lequel avant de remplir, un clic le remplit. Le menu défile quand
  la liste est longue, s'ouvre au-dessus du champ quand la place manque en
  dessous, et suit le champ quand la page défile. Aucun compte → un menu
  « Enregistrer un identifiant pour <site>… » qui ouvre **« Nouvel
  identifiant »** dans la page : nom et site préremplis, utilisateur repris
  du champ, mot de passe tapé ou généré par le générateur avec ses réglages
  (les mêmes que le popup, dans les deux sens), vault au choix — enregistré
  puis rempli. Coffre verrouillé → il le dit.
  **Ctrl+Maj+L** remplit sans ouvrir le popup (un seul compte → rempli,
  plusieurs → le menu, ou le premier si le bouton des champs est coupé ; un
  champ de code visible → le code), dans le cadre qui a le focus ; coffre
  verrouillé → le popup s'ouvre. Chrome n'attribue pas le raccourci quand
  une autre extension l'a déjà : les réglages du popup montrent celui qui
  est attribué (« Non attribué » sinon) et ouvrent
  `chrome://extensions/shortcuts` pour le choisir. Désactivable (« Proposer
  le remplissage dans les pages »).
- **Pages modernes** : les champs sont cherchés à travers les **shadow
  roots**, ouvertes et fermées (`chrome.dom.openOrClosedShadowRoot`, les
  composants web des design systems), imbriquées, ou créées après le
  chargement ; leurs libellés sont lus dans leur propre arbre. La saisie
  produit les événements d'une frappe (`input` `composed`, clavier,
  `change`) par le setter natif : un composant ou un champ contrôlé (React)
  voit la valeur. **Inscription** (mot de passe + confirmation, ou
  `autocomplete="new-password"`) : un identifiant choisi remplit les deux,
  et le menu propose « Générer un mot de passe et enregistrer… » (le
  générateur ouvert, sa valeur déjà dans le formulaire). **Changement de
  mot de passe** : seul le mot de passe actuel est rempli, jamais le
  nouveau.
- **Cadres** (connexion servie par un fournisseur d'identité, widget,
  publicité) : chaque cadre est **son propre site**. Il ne reçoit que les
  identifiants de *son* URL — celle que le navigateur connaît du cadre. Les
  identifiants de la page qui l'héberge lui sont proposés à part, « à
  confirmer » : les choisir ouvre une confirmation qui nomme les deux sites.
  « Remplir » dans le popup ne vise qu'**un** cadre (celui qui a le focus,
  sinon celui qui a le formulaire) : la page elle-même ou un cadre dont
  l'URL correspond à l'identifiant ; un formulaire seul dans le cadre d'un
  autre site demande confirmation dans le popup. Un identifiant enregistré
  depuis un cadre vaut pour le cadre et pour la page.
- **Codes à usage unique** (2FA, SSO) : un champ de code reçoit son propre
  bouton, qui propose les codes TOTP des identifiants du site. Reconnu par
  `autocomplete="one-time-code"`, par ses mots (« code de vérification »,
  « 2FA », « OTP », « authenticator », « 6 chiffres »… — `OTP_RE` dans
  `content.ts`), ou parce qu'il est découpé en cases d'un chiffre (rempli
  case par case). Pour un champ que la détection rate : Réglages › « Champs
  de code supplémentaires », une regex par ligne comparée au nom, à l'id et
  au libellé du champ, ou `regex d'URL => regex de champ`. Un seul
  identifiant du site a un TOTP → le code est **rempli tout seul**
  (réglage « Remplir le code tout seul », actif par défaut), avec un mot
  près du champ pour le dire. **Page de SSO sur un autre domaine** : le
  dernier identifiant rempli dans l'onglet (10 min) est proposé aussi —
  proposé seulement, jamais rempli tout seul, puisque son URI ne correspond
  pas à la page.
- **Badge** : le nombre d'identifiants pour l'onglet, seulement quand la
  page a un formulaire de connexion sous les yeux.
- **Codes** : l'authentificateur — tous les codes TOTP du coffre, en
  direct, avec recherche, et le retrait d'un code (confirmé : sans lui, un
  site qui l'exige encore devient inaccessible). Même vue dans l'interface web (« Authentificateur »),
  où un secret TOTP s'ajoute aussi en déposant ou collant l'image du QR code.
- **Vault revenu en arrière** : si le serveur annonce pour un vault une
  révision plus basse que celle déjà vue par l'extension (base restaurée,
  ou serveur qui sert une ancienne version), une alerte rouge le dit en
  tête du popup jusqu'à « J'ai compris » — la même que l'interface web
  (`vaultRevisions.ts`, `RollbackBanner.tsx`).
- **Hors ligne** : avec la copie hors ligne activée (réglages, désactivée
  par défaut), un serveur qui ne répond pas n'empêche plus de
  déverrouiller : « Ouvrir la copie hors ligne » l'ouvre avec le mot de
  passe maître, en lecture seule — liste, fiches, codes TOTP et
  **remplissage des pages** comme d'habitude. Une copie chiffrée du compte
  et des vaults dans l'IndexedDB de l'extension, tenue à jour à chaque
  synchronisation (`lib/offline.ts`, voir `SECURITY.md`).
- **Presse-papiers effacé** : ce que le popup copie (mot de passe, code,
  utilisateur…) s'efface au bout du délai réglé (30 s par défaut, réglage
  qui suit le compte, le même que dans l'interface web) — **seulement s'il
  y est encore** : ce que vous avez copié ailleurs entre-temps n'est pas
  touché. Le popup se ferme au premier clic ailleurs : c'est le service
  worker qui s'en charge, par une alarme, avec un document hors écran dans
  Chrome (un service worker n'a pas de presse-papiers). Il ne garde que
  l'empreinte SHA-256 de ce qui a été copié, en mémoire de session.
- **Icône grise** quand il faut se reconnecter (verrouillé, session
  expirée ou révoquée) ; le popup dit pourquoi.
- **Générateur** : le même que l'interface web.
- **Passkeys** : sur un site qui propose une passkey, GuiVault propose de
  l'enregistrer dans le coffre (dans un identifiant existant du site, ou un
  nouveau) ; à la connexion, il propose celle(s) qu'il a. « Utiliser le
  navigateur » rend la main à l'authentificateur natif (Windows Hello,
  trousseau…). Les passkeys sont synchronisées comme le reste et visibles
  dans l'interface web.
- **Vaults** : le contenu de chaque vault dans son arborescence, la même
  que l'interface web (dossiers repliables, icônes, tags) ; les filtres de
  type masquent les dossiers qui n'ont rien du type voulu.
- **Verrouiller** : efface la session ; le prochain clic redemande le mot
  de passe maître (serveur et e-mail restent mémorisés). L'icône dans la
  barre du navigateur et le logo du popup passent en gris tant que le
  coffre est verrouillé.
- **Réglages** (la roue dentée, une fois connecté) : délai de
  verrouillage, remplissage dans les pages, codes à usage unique, et
  l'apparence — les mêmes réglages que l'interface web et que Guiterm
  (mode, fond, accent, police, tailles des lignes). Sauf le délai de
  verrouillage et le serveur, ils **suivent le compte** : chiffrés sous la
  user key, relus à chaque ouverture du popup et par l'interface web
  (« Synchroniser les réglages entre mes appareils », désactivable par
  appareil).
- **On reprend où on en était** : un clic hors du popup le ferme ; rouvert
  dans les 15 minutes, il revient au même onglet, à la même fiche, à la même
  recherche — et un formulaire commencé (nouvel élément ou modification)
  est toujours repris avec ce qu'on y avait tapé. Gardé dans
  `chrome.storage.session` (un brouillon peut contenir un secret), effacé
  au verrouillage.

## Coffre local (application)

À la connexion, « Serveur » ou **« Coffre local »** : un coffre de
l'application GuiVault ([`APP.md`](APP.md)) de cet ordinateur, sans serveur.
Il faut l'avoir permis dans l'app (Paramètres › Application › « Extension
de navigateur », désactivé par défaut) ; l'app n'a pas besoin d'être
ouverte.

- **L'hôte natif** est l'exécutable de l'application, lancé par le
  navigateur sans fenêtre (`app-tauri/src/native_host.rs`), nommé
  `dev.guivault.client`. Il sert **les mêmes blobs** que l'app sert à son
  interface (`guivault_local::rpc`) : l'extension déchiffre elle-même, avec
  le mot de passe maître tapé dans le popup, exactement comme face à un
  serveur — `localTransport` (`web/src/lib/localHost.ts`) sur un canal
  `connectNative` (`extension/src/nativeHost.ts`), choisi par
  `extension/src/backend.ts` partout où la session revient (popup, service
  worker). La session retient `local: { path }` au lieu de jetons.
- **Inscription** (`app-tauri/src/browser.rs`) : un manifeste par famille de
  navigateurs, origines autorisées = cette extension seulement
  (`chrome-extension://dpfgcnelnadjmggpdchgekenoebmljpc/`, d'où la `key`
  du manifeste de l'extension ; Firefox : `guivault@guiterm.app`). Windows :
  clés de registre (HKCU) de Chrome, Edge, Chromium, Brave et Firefox ;
  Linux : le dossier `NativeMessagingHosts` de chaque navigateur installé.
  Une publication sur le Chrome Web Store donnerait un autre identifiant, à
  ajouter aux origines autorisées.
- **Ce que l'hôte ouvre** : seulement les coffres déjà ouverts dans l'app
  (`coffres.json` de son dossier de configuration, tenu par l'app) — une
  extension compromise ne lui ferait pas sonder un dossier quelconque.
- **Le protocole du navigateur** limite un message de l'hôte à 1 Mo : chaque
  réponse arrive en parties `{ id, part, of, data }`, recollées par
  l'extension. Démarrer l'hôte coûte plus d'une seconde (Windows) : un canal
  durable, pas un processus par requête.
- Sous Windows, Chrome lance l'hôte par `cmd.exe /d /c` : vérifié avec
  l'exécutable de l'app (sous-système graphique), qui reçoit bien ses flux
  et dont `cmd` attend la fin.

## Comment c'est fait

| Morceau | Rôle |
|---|---|
| `src/Popup.tsx` | tout l'écran : connexion (+ TOTP), liste, remplissage, générateur, réglages |
| `src/vaultops.ts` | écrire dans le coffre depuis l'extension (créer, modifier, supprimer, déplacer un identifiant) en tenant le cache d'items à jour |
| `src/store.ts` | la session dans `chrome.storage.session` (jetons, clés du compte, clés et noms des vaults, items déchiffrés), la session verrouillée (`locked`) et le PIN scellé ; réglages et passkeys de déverrouillage dans `chrome.storage.local` |
| `src/Unlock.tsx`, `src/unlockFlow.ts`, `src/detached.ts`, `src/relay.ts` | rouvrir une session verrouillée : mot de passe maître, passkey de l'extension, PIN ; « Se déconnecter » ; la ligne « Déverrouiller avec une passkey » des réglages ; les gestes de passkey dans une fenêtre détachée, que la fenêtre du système ne ferme pas ; la clé de sécurité au second facteur et la passkey d'un téléphone par la page relais du serveur ([`DEVERROUILLAGE.md`](DEVERROUILLAGE.md)) |
| `src/background.ts` | le service worker : badge, messages du script de page, raccourci, alarmes de verrouillage et d'effacement du presse-papiers |
| `offscreen.html`, `src/offscreen.ts`, `src/clipboardDom.ts` | lire et vider le presse-papiers sans focus (`execCommand`) : dans un document hors écran que le worker ouvre le temps de l'opération (Chrome), dans la page d'arrière-plan (Firefox) |
| `src/content.ts` | le script de page, dans chaque cadre : remplit sur ordre (popup, raccourci) et, chargé sur toutes les pages `http(s)`, repère les champs de mot de passe pour y poser le bouton GuiVault ; l'interface injectée vit dans une shadow root fermée et n'obéit qu'aux vrais clics |
| `src/dom.ts` | la page vue par le script : parcours à travers les shadow roots, libellés, élément actif réel, saisie qui ressemble à une frappe, rôle des champs de mot de passe (actuel, nouveau) |
| `src/frames.ts` | quel site décide pour un cadre (`senderUrl`), où remplir un identifiant du popup (`pickFrame`), à quel cadre confier le raccourci — pur, testé par `frames.test.ts` |
| `e2e/` | le corpus de pages piégeuses et son scénario Playwright (voir « Tester ») |
| `src/webauthn-shim.ts` | injecté dans le **monde de la page** avant ses scripts (`world: MAIN`) : remplace `navigator.credentials.create/get`, traduit la demande en JSON pour le script isolé, rend un `PublicKeyCredential` (même prototype, `toJSON()`), ou rappelle l'implémentation native |
| `src/passkeys.ts` | l'authentificateur, côté service worker : ES256/P-256 via WebCrypto, attestation `none` (CBOR maison, `cbor.ts`), assertion signée en DER ; enregistre la passkey dans un identifiant du coffre (`putPayload`) |
| `src/messages.ts` | les messages page ↔ service worker : la page reçoit des *noms* d'identifiants, et le mot de passe d'un seul, à sa demande, après que le worker a revérifié l'URL de l'onglet expéditeur |

Le service worker MV3 meurt au bout de 30 s d'inactivité : il ne peut rien
« garder ». D'où `chrome.storage.session` — mémoire du navigateur, jamais
sur disque, effacée à sa fermeture, réservée aux contextes de l'extension.
Chaque ouverture du popup repousse l'alarme de verrouillage
(`Verrouiller après`). Verrouiller (à l'échéance, ou par le bouton) efface
les clés et les items déchiffrés ; une session du serveur garde ses jetons,
son profil et son compte enveloppé (`locked`) et se rouvre sans second
facteur : mot de passe maître, passkey de l'extension ou PIN
([`DEVERROUILLAGE.md`](DEVERROUILLAGE.md)). « Se déconnecter » (écran
verrouillé) ferme la session du serveur et efface tout ; un coffre local,
une copie hors ligne ou une session expirée aussi.

Le popup fait sa cryptographie lui-même (c'est une page) et parle
directement au serveur : l'API a un CORS ouvert (`routes/mod.rs`) — elle
n'a ni cookie ni session ambiante, tout passe par le jeton porteur, donc une
origine étrangère ne peut rien en faire sans lui. Pas de permission d'hôte
à demander, n'importe quel serveur GuiVault convient.

À chaque ouverture, le popup relit `/sync` et ne re-télécharge que les vaults
dont la révision a bougé ; les items déchiffrés sont gardés dans la session.

### Passkeys, en détail

Une extension ne peut pas être un fournisseur de passkeys du système ;
comme Bitwarden, GuiVault remplace donc l'API WebAuthn dans la page. Le
shim ne voit que les paramètres de la demande ; les clés privées (PKCS#8,
dans `Login.passkeys[].keyValue`) ne quittent jamais le service worker, qui
vérifie que le `rpId` demandé appartient à l'origine de l'onglet (hôte ou
suffixe enregistrable) avant de signer. Compteur à zéro (« non géré »),
drapeaux UP·UV·BE·BS, AAGUID nul — ce que les sites acceptent d'une passkey
synchronisée. Seul ES256 est proposé ; un site qui n'accepte que RS256 (rare)
garde le navigateur. La médiation conditionnelle (« autofill » des
passkeys) n'est pas gérée : le navigateur la fait.

## Permissions

`storage`, `alarms`, `activeTab`, `scripting`, `tabs` (l'URL de l'onglet
actif, pour le badge et le raccourci), `clipboardRead` et `clipboardWrite`
(vérifier que le presse-papiers contient encore ce qu'on y a copié avant de
le vider — comme Bitwarden), `offscreen` (Chrome : le document qui le fait
pour le service worker), et un script sur `http://*/*`,
`https://*/*` (tous les cadres) pour proposer le remplissage dans les champs
de mot de passe — le même périmètre que Bitwarden, pour la même raison.
`nativeMessaging` : parler à l'hôte natif de l'application, pour un coffre
local (ci-dessus) — il ne transmet que du chiffré. Le
script ne lit rien de la page : il cherche des `<input type=password>`,
demande au service worker s'il y a des identifiants pour l'URL de son cadre
(des noms, pas de mot de passe), et ne reçoit le mot de passe d'un compte
que quand on le choisit. Coffre verrouillé ou sans rien pour le site : il
n'ajoute rien à la page. `scripting` sert aussi à demander à chaque cadre
ce qu'il montre (`__guivaultFrameInfo`) avant de remplir depuis le popup.

Les mêmes permissions d'hôte servent aux **icônes des sites**, si on les
active (réglages du popup, désactivé par défaut) : le service worker
demande la page d'accueil et l'icône de chaque site, sans cookies ni
référent (`siteIcons.ts`, `src/lib/siteIcon.ts`), après chaque
synchronisation du popup et chaque identifiant enregistré depuis une page.
Le site voit l'adresse IP du navigateur ; ni le serveur ni un tiers ne
voient la liste.

## Modèle de menace

**Élément protégé** (`reprompt`) : dans le menu de la page, il est marqué
« protégé » et ne se remplit pas — le service worker refuse de remettre ses
secrets (`guivault-credentials`, `guivault-totp` → `{ protected: true }`),
ni le raccourci, ni le code 2FA automatique ne le prennent. Depuis le
popup, remplir, copier, afficher ou modifier demandent le mot de passe
maître (`useRepromptHost`, `src/components/Reprompt.tsx`). Corpus : « identifiant
protégé : le menu de la page ne le remplit pas ».

Comme l'interface web (`docs/SECURITY.md`) avec une différence en faveur
de l'extension : son code est installé une fois, pas livré par le serveur à
chaque chargement. Reste que le mot de passe maître est saisi dans le
navigateur, et que les clés vivent dans sa mémoire tant que la session
n'est pas verrouillée — un navigateur compromis a tout.

Le remplissage n'écrit que dans le cadre visé, après une correspondance
d'URI vérifiée par le service worker sur l'URL que *le navigateur* connaît
**du cadre** (pas celle que la page prétend, ni celle de l'onglet) : un
identifiant `domain example.com` ne sera jamais proposé sur
`example.com.attacker.net` (domaine enregistrable différent), ni dans une
publicité ou un widget d'un autre site hébergé par `example.com` — sauf
confirmation explicite, qui nomme le cadre et la page. Avant, un cadre
tiers recevait les identifiants de l'onglet, et « Remplir » dans le popup
écrivait dans tous les cadres à la fois.

Le bouton dans la page ne remplit qu'au clic, et l'interface injectée est
dans une shadow root **fermée** dont chaque action exige un événement
`isTrusted` : un script de la page ne peut ni y lire les noms des comptes,
ni y cliquer à la place de l'utilisateur, ni déclencher le remplissage. Seule
exception, le **code TOTP** d'un identifiant du site quand il est le seul :
rempli sans clic (réglage), car il ne vaut que 30 secondes et pour ce site.
Le code du « dernier identifiant rempli » sur une page d'un autre domaine
n'est donné qu'au clic de l'utilisateur, et le service worker vérifie que
c'est bien celui qu'il a rempli dans *cet* onglet.

## Ce qui n'est pas là (encore)

- Détection par heuristique : le champ utilisateur est reconnu par ses
  attributs, son libellé (`for`, englobant, `aria-labelledby`, attribut
  `label` de l'hôte d'un composant) et le texte qui le précède, contre une
  liste de mots (`USERNAME_RE` dans `content.ts`) ; un champ qu'elle rate
  est un mot à ajouter là — et une page à ajouter au corpus (`e2e/`).
- Pas de « faire confiance à ce cadre pour ce site » : un fournisseur
  d'identité sur un autre domaine que le site demande confirmation tant
  que son URL n'est pas dans l'identifiant (l'ajouter à l'identifiant la
  supprime).
- Le partage (membres, invitations, rotation), l'import/export, les
  réglages du compte et l'ajout ou le retrait de pièces jointes :
  l'interface web.
- Passkeys : pas de compteur de signatures, pas de médiation
  conditionnelle, pas de suppression depuis l'extension (l'interface web le
  fait).
- Firefox n'a pas été testé en vrai (Chromium seulement, via Playwright).

## Tester

`e2e/native.spec.ts` joue le coffre local de bout en bout : un vrai coffre
(`cargo run -p guivault-local --example make_coffre`), le vrai binaire de
l'app en hôte natif (déclaré dans le profil jetable de Chromium,
`NativeMessagingHosts/`), le popup qui l'ouvre avec le mot de passe puis
remplit une page. Linux seulement, et seulement si `app-tauri` est construit
(`cd app-tauri && cargo build`) ; ignoré sinon — le job `app` du CI le
joue.


**Le corpus** (`web/extension/e2e/`, dans le CI) : l'extension construite
chargée dans un vrai Chromium (Playwright, sans tête), face à des pages de
connexion piégeuses servies sous plusieurs faux domaines — `bank.test`,
`login.provider.test`, `ads.test` pointent tous vers un petit serveur local
(`server.ts`, `--host-resolver-rules`), ce qui donne de vrais cadres d'un
autre site. La session est amorcée directement dans
`chrome.storage.session` (des identifiants déchiffrés), sans serveur
GuiVault. Chaque cas clique le bouton GuiVault là où il est posé et choisit
au clavier — le menu est dans une racine fermée, que le test ne peut pas
plus fouiller qu'une page.

```bash
cd web && npm run test:ext        # construit l'extension puis rejoue le corpus
```

Les cas : formulaire classique ; libellés seuls à côté d'une lettre
d'information ; shadow root ouverte, fermée, imbriquée, créée après le
chargement (le composant doit *voir* la saisie) ; champs contrôlés à la
React ; inscription (mot de passe + confirmation) ; changement de mot de
passe (l'actuel seul) ; connexion en deux étapes ; code à six cases rempli
tout seul ; cadre du même site ; cadre d'un fournisseur d'identité ; cadre
publicitaire (confirmation, Échap n'écrit rien) ; « Remplir » du popup qui
épargne le cadre publicitaire, et qui demande confirmation quand le seul
formulaire y est ; interface injectée hors d'atteinte de la page. Rejoué
contre le code d'avant, 10 des 17 échouent. **Un site qui résiste** : le
réduire à une page dans `e2e/fixtures/<domaine>/`, lui écrire un cas dans
`autofill.spec.ts`, puis corriger.

**À la main** (ce que le corpus ne couvre pas) : Chromium lancé avec
`--load-extension` sur `web/dist-extension` ; connexion, identifiant de la
page, remplissage utilisateur + mot de passe, réouverture sans mot de
passe, badge, remplissage du TOTP, recherche, copie, verrouillage (bouton
et badge disparus) ; puis, sur une page WebAuthn de test, création d'une
passkey, authentification **vérifiée par le site** (signature ECDSA
contrôlée avec la clé publique de l'attestation), passkey visible dans
l'interface web, et retour au natif sans candidat.
