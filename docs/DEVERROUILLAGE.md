# Déverrouiller l'extension : PIN et passkey

Rouvrir l'extension sans retaper le mot de passe maître, comme Bitwarden et
1Password : un **code PIN** ou une **passkey** (Windows Hello, Touch ID,
clé de sécurité). Code : `web/extension/src/Unlock.tsx` (écran et
réglages), `unlockFlow.ts` (WebAuthn, PIN), `store.ts` (`lock`, `locked`,
`pin`), `web/src/lib/unlockKeys.ts` (les clés, testé), `resumeWithPassword`
dans `session.ts` ; formats dans [`FORMATS.md`](FORMATS.md), « Autres
blobs ».

## Le problème de départ

Avant ce travail, verrouiller (bouton, « Verrouiller après ») **effaçait tout**
`chrome.storage.session`, jetons compris. Rouvrir était
une connexion complète : mot de passe maître, puis second facteur. Avec
« Exiger la clé de sécurité » (`docs/PASSKEYS.md`), que l'extension ne sait
pas signer, c'était même un **code de récupération** à chaque fois — à usage
unique. L'interface web, elle, garde ses jetons au verrouillage et rouvre
avec le mot de passe seul (`App.lockNow`, `rememberLocked`).

## Étape 1 — un vrai état « verrouillé » (fait)

Comme l'interface web : au verrouillage, les clés (user key, clé privée,
clés des vaults) et les items déchiffrés s'effacent ; restent, dans
`chrome.storage.session` (mémoire du navigateur, jamais sur disque), les
jetons, le profil et le compte enveloppé (`AccountBlobs`, déjà chiffré).

- Rouvrir avec le **mot de passe maître** : dérivation locale (paramètres
  épinglés), `unlockAccount`, puis `resumeWithUserKey` (`session.ts`, déjà
  utilisé par la biométrie de l'application). Pas de second facteur : la
  session du serveur continue, comme sur le web.
- « Se déconnecter » efface tout, comme aujourd'hui « Verrouiller ».
- Fermer le navigateur efface tout (c'est `storage.session`) : la
  connexion suivante redemande le second facteur.
- Le script de page et le service worker voient « verrouillé » comme
  aujourd'hui « déconnecté » (`reason: "locked"`).

Cette étape seule règle déjà le problème des codes de récupération.

## Étape 2 — passkey (PRF) (fait)

Vérifié le 4 décembre 2026 : Chromium accepte WebAuthn **avec PRF** depuis
une page `chrome-extension://` (identifiant de site = l'id de l'extension,
fixe grâce à `key` dans le manifeste ; authentificateur virtuel, 32 octets
de PRF).

- Activer (réglages du popup, mot de passe maître redemandé) : créer un
  identifiant WebAuthn propre à l'extension (`rp.id` = id de l'extension,
  vérification de l'utilisateur exigée), lire la PRF sur un sel aléatoire,
  `K = HKDF(prf, "guivault/v1/extension-unlock")`, ranger dans
  `chrome.storage.local` : id de l'identifiant, sel, compte (serveur +
  user id) et `seal(K, user_key)`.
- Déverrouiller : assertion avec PRF → `K` → user key → vérifiée par
  l'enveloppe de la clé privée (`unlockAccountWithUserKey`) →
  `resumeWithUserKey`. Une user key qui ne va plus (rotation) efface
  l'inscription et renvoie au mot de passe.
- Sur le disque sans risque : sans l'authentificateur (et son empreinte ou
  son code), l'enveloppe ne s'ouvre pas. Mais il faut des jetons vivants :
  après un redémarrage du navigateur, connexion complète.
- Le serveur n'en sait rien (aucune route).
- Fenêtre détachée (`detached.ts`, comme Bitwarden) : la fenêtre du
  système (Windows Hello, Touch ID, QR code d'un téléphone) prend le focus,
  et Chrome ferme un popup qui le perd. Depuis le popup de la barre
  d'outils, « Déverrouiller avec une passkey » et « Ajouter » ouvrent donc
  `popup.html?action=unlock-passkey|enroll-passkey` dans une petite fenêtre
  de l'extension, qui fait le geste (le déverrouillage se lance seul) puis
  se referme ; elle ne touche pas à l'état du popup. Ouverte comme une page
  (onglet, tests), l'extension fait le geste sur place. Essayée le 4 décembre 2026
  dans Chrome sous Windows : une **YubiKey** marche (inscription et
  déverrouillage) ; un **téléphone** (QR code, hybride) échoue sur le
  téléphone (« une erreur s'est produite ») — sans doute parce que le site
  de la passkey est l'id de l'extension, pas un domaine, ce que le
  gestionnaire de passkeys d'Android refuse. D'où le choix « Téléphone »,
  par le relais du serveur (étape 4). Windows Hello : pas essayé.
- Firefox : WebAuthn depuis `moz-extension://` non vérifié ; l'option ne
  s'y montre que si `PublicKeyCredential` et la PRF répondent.

## Étape 3 — code PIN adossé au serveur (fait)

Le problème : quiconque est devant le poste peut ouvrir les outils de
développement du service worker de l'extension (`chrome://extensions`) et
lire `chrome.storage.session`. Une user key scellée sous un PIN de 4 à 6
chiffres s'y casse **hors ligne** : 10⁴ à 10⁶ essais d'Argon2id, de
quelques minutes à quelques jours.

**A. PIN local** (Bitwarden) : `seal(Argon2id(PIN), user_key)` en mémoire
seulement (`storage.session`), 5 erreurs = tout effacé. Simple, sans
serveur. Ne protège que contre quelqu'un qui n'ouvre pas les outils de
développement ; à dire tel quel dans `SECURITY.md`.

**B. PIN adossé au serveur** : la clé du PIN mêle `Argon2id(PIN)` et un
**secret de 32 octets que garde le serveur**, attaché à la session (le
jeton de rafraîchissement). Le serveur ne le rend qu'à qui présente un
vérificateur dérivé du PIN (il en garde le SHA-256) et l'efface au 5ᵉ
mauvais essai. Les outils de développement ne suffisent plus : il faut
deviner **en ligne**, 5 essais. Ce que voit le serveur : un vérificateur
de PIN (qu'il pourrait casser) et une part qui, seule, n'ouvre rien — la
user key scellée ne quitte jamais le navigateur. Coût : une table, deux
routes, l'audit, un scénario `tests/api.rs` ; pas de PIN sans serveur
(coffre local de l'application, copie hors ligne).

**Décidé le 4 décembre 2026 : B**, PIN d'au moins 6 caractères.

- Définir (Réglages › Sécurité du popup, mot de passe maître redemandé) :
  sel neuf, `Argon2id(PIN)` → secret et vérificateur, part de 32 octets
  tirée ici et confiée au serveur avec le vérificateur
  (`PUT /sessions/current/pin`), user key scellée en mémoire
  (`storage.session`, `pin`).
- Le PIN lui-même est gardé scellé sous la user key (`storage.local`) :
  après une ouverture par mot de passe, passkey ou connexion, l'extension le
  **réarme** pour la nouvelle session (sel et part neufs). On ne le retape
  pas à chaque démarrage du navigateur, mais il faut le mot de passe (ou la
  passkey) une fois par session.
- Rouvrir : vérificateur → le serveur rend la part (5 essais, puis il
  l'efface : `pin_locked`) → clé → user key → `resumeWithUserKey`.

## Étape 4 — relais du serveur (fait)

Les pages de l'extension ont leur propre origine (`chrome-extension://…`) :
elles ne peuvent pas faire de geste WebAuthn au nom du domaine du serveur.
Deux choses en dépendent : signer avec la **clé de sécurité à la
connexion** (comptes qui l'exigent, `docs/PASSKEYS.md`), et une passkey de
**téléphone**, que le gestionnaire de passkeys n'accepte que pour un vrai
domaine. Comme le « connecteur » de Bitwarden, une page du serveur fait le
geste à sa place : `#/relay/<demande>` (`web/src/lib/relay.ts`,
`components/RelayView.tsx`), hors session, comme un lien de partage.

- L'extension ouvre `<serveur>/#/relay/<demande>` dans une petite fenêtre
  (`extension/src/relay.ts`). La demande (JSON en base64url) dit le but, le
  défi, le site, les identifiants permis et, pour déverrouiller, le sel de
  la PRF ; et un `nonce` choisi par l'extension.
- La page n'agit qu'au clic sur « Continuer » (le domaine du serveur est
  affiché), puis rend la réponse par `window.postMessage` **vers
  elle-même** ; l'extension y a injecté (`chrome.scripting`, permission
  d'hôte déjà là) un script qui attend la réponse à son `nonce`, puis ferme
  la fenêtre. Fermer la fenêtre ou « Annuler » annule.
- **Second facteur** : l'extension demande elle-même le défi
  (`/auth/2fa/webauthn/start`, avec le jeton du second facteur, qui ne
  quitte pas l'extension), la page signe, l'extension envoie la signature
  (`/auth/2fa/webauthn`). Depuis le popup de la barre d'outils, la
  connexion arrêtée au second facteur (`PendingLogin` de `session.ts`, avec
  la clé étirée du mot de passe) est confiée à la fenêtre détachée
  (`?action=second-factor`) par `chrome.storage.session` — en mémoire, cinq
  minutes au plus, retirée dès la lecture — et c'est elle qui ouvre le
  relais.
- **Déverrouiller par téléphone** : « Téléphone » à l'ajout d'une passkey
  (Réglages › Sécurité du popup) prend une **passkey du compte**, ajoutée
  dans l'interface web (Paramètres › Sécurité › Passkeys). La page lit sa
  PRF sur un sel propre à l'extension (pas celui de la connexion) ; la
  suite est celle de l'étape 2 (`PasskeyUnlock.relay`). Le serveur n'en
  sait rien de plus : la page ne fait aucun appel à l'API.
- Il faut un serveur à jour (la page relais est dans son interface web) et
  joignable à l'adresse que connaît l'extension, qui doit être celle de
  `GUIVAULT_PUBLIC_URL` (le site des passkeys).
- Ce qu'on accepte : la page est du **code servi par le serveur**, comme
  l'interface web (`SECURITY.md`). Pour le second facteur elle ne voit rien
  de secret ; pour « Téléphone » elle voit la PRF. La passkey propre à
  l'extension (« Cet appareil ou une clé ») ne passe pas par elle.

## Hors de ce plan

- Se **connecter** avec une passkey du compte depuis l'extension, sans mot
  de passe : le relais le permettrait (assertion et PRF de connexion), pas
  fait.
- Un PIN ou une passkey dans l'interface web : elle rouvre déjà avec le
  mot de passe ; la passkey du serveur y sert à la connexion.

## Tester

`web/src/lib/unlockKeys.test.ts` (les clés), `web/extension/src/store.test.ts`
(ce que garde le verrouillage), `tests/api.rs`
(`session_pin_gives_its_share_for_five_tries_then_forgets_it`). Le parcours
complet (connexion, verrouillage, mot de passe, passkey sur un
authentificateur virtuel de Chromium, PIN, cinq erreurs, réarmement, « Se
déconnecter ») a été déroulé dans un vrai Chromium contre un serveur local
le 4 décembre 2026, ainsi que la fenêtre détachée (ouverte par
`chrome.windows.create`, refermée une fois le geste fait ; le popup de la
barre d'outils lui-même ne s'ouvre pas sous Playwright) ; il n'est pas dans le corpus (`npm run test:ext` tourne
sans serveur). Le relais (`web/src/lib/relay.test.ts` pour la demande) a
été déroulé de même : compte qui exige sa clé, connexion de l'extension
par le relais, depuis une page puis par la fenêtre détachée, « Téléphone »
inscrit puis déverrouillage, annulation. Les clés virtuelles de Chromium
sont propres à chaque fenêtre et une copie perd sa PRF : dans les fenêtres
du relais, la signature était vraie, la PRF simulée. Reste à l'essayer
avec un vrai téléphone.
