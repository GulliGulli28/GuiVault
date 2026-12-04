# Modèle de sécurité

## Objectif

Un administrateur du serveur — ou quiconque a volé la base, les sauvegardes
ou la machine — **ne doit pas pouvoir lire un seul secret**, ni se faire
passer pour un utilisateur, ni modifier silencieusement des données
chiffrées.

## Menaces couvertes

| Menace | Réponse |
|---|---|
| Fuite de la base (dump, sauvegarde, disque) | Aucune clé côté serveur. Les blobs sont XChaCha20-Poly1305 sous des clés dérivées d'un mot de passe maître via Argon2id (64 MiB, 3 passes). La clé d'authentification est re-hachée (Argon2id) : le dump ne permet pas non plus de se connecter. Les jetons sont stockés hachés (SHA-256). |
| Serveur malveillant qui **modifie** des données | Chaque blob est AEAD. L'AAD lie un item à son vault, son id et son type : un item déplacé, renommé ou substitué ne s'ouvre plus. Un morceau de pièce jointe est lié à sa pièce jointe, à sa place et au fait d'être le dernier : ni réordonné, ni tronqué, ni emprunté à un autre fichier. |
| Serveur malveillant qui **rejoue** une ancienne version d'un vault (ou base restaurée depuis une sauvegarde) | Les clients retiennent la dernière révision vue de chaque vault (web et extension : `web/src/lib/vaultRevisions.ts`, `localStorage` ; Guiterm : `SyncState::vault_revisions`) et, si le serveur en annonce une plus basse, le disent en rouge jusqu'à ce que l'utilisateur en prenne acte. Guiterm **suspend** en plus la synchronisation de ce vault (ni pull, ni push, ni suppression) jusqu'à reprise explicite, où sa version fait foi. Au-delà de la révision, le **manifeste de vault** (`MANIFESTE.md`, scellé sous la clé du vault : compteur et empreinte de chaque item vivant) rend détectable un item rejoué, retenu ou ressuscité, et un manifeste qui recule : le web, l'extension et Guiterm cessent d'écrire dans le vault et le disent jusqu'à prise d'acte ; `gv` avertit. Reste ouvert : voir « Limites ». |
| Serveur malveillant qui **substitue une clé publique** pour lire un vault partagé | C'est l'attaque principale contre tout système de partage E2E. Défense : l'**empreinte** de la clé publique (`fingerprint`) est renvoyée partout où une clé publique apparaît ; le client DOIT l'afficher et demander une vérification hors bande (voix, messagerie interne) avant le premier partage vers une personne, puis épingler la clé (TOFU) et alerter si elle change. Dans l'autre sens, l'enveloppe de la clé de vault est authentifiée (format 2) : le destinataire voit l'empreinte de qui la lui a remise et la vérifie de même. |
| Vol du mot de passe maître seul (hameçonnage, épaule) | Second facteur TOTP optionnel : sans le code, pas de session. Une **clé de sécurité** (WebAuthn) peut le remplacer à la connexion — signature liée à l'origine du serveur, qu'un site d'hameçonnage ne peut pas relayer ; le code reste accepté (recours), donc l'hameçonnage du code reste possible — sauf à **exiger la clé** (option, mot de passe maître redemandé) : le code est alors refusé, seuls les codes de récupération la remplacent, et la dernière clé ne se retire pas tant que c'est exigé. Ne protège pas contre un vol de mot de passe **plus** un dump de base. |
| Vol d'un jeton d'accès | Durée 15 min. Révocable (sessions). |
| Connexion par passkey (`PASSKEYS.md`) | La passkey remplace mot de passe **et** second facteur : sa signature WebAuthn est vérifiée (site, origine, défi à usage unique, utilisateur vérifié exigé, compteur qui doit monter), et la user key ne revient que sous une clé tirée de sa PRF, que le serveur n'a jamais. Un serveur compromis ne peut ni fabriquer une connexion qui ouvre le coffre, ni rouvrir l'enveloppe. En ajouter une redemande le mot de passe maître : une session volée ne plante pas de porte d'entrée durable. |
| Vol d'un jeton de rafraîchissement | Rotation à chaque usage ; le rejeu de l'ancien révoque la session entière. |
| Force brute sur le mot de passe (en ligne) | Rate-limit par IP sur `/auth/*` ; réponses 401 uniformes ; hachage à coût constant même pour un e-mail inconnu (pas de différence de temps mesurable). |
| Force brute (hors ligne, avec le dump) | Argon2id 64 MiB côté client **puis** Argon2id 19 MiB côté serveur sur la clé d'auth. La clé d'auth est dérivée par HKDF *à côté* de la clé de chiffrement : la casser ne donne rien sur les données sans refaire toute la dérivation depuis le mot de passe. |
| Énumération des comptes | `prelogin` renvoie des paramètres déterministes (HMAC du secret serveur) pour un e-mail inconnu, identiques d'un appel à l'autre. `login` renvoie le même 401 dans les deux cas. `register` renvoie 409 sur doublon (assumé : un serveur d'équipe, les adresses des collègues ne sont pas secrètes). `users/lookup` est réservé aux utilisateurs authentifiés. |
| Accès à un vault dont on n'est pas membre | 404 — sans distinguer « n'existe pas » de « pas à toi ». |
| Escalade de rôle | Un admin ne confère pas plus que son rôle ; ne touche pas au propriétaire ; ne change pas son propre rôle. Un seul propriétaire (contrainte en base). |
| Ancien membre qui garde la clé | Rotation de clé : le serveur exige une enveloppe pour **chaque** membre restant et un chiffré pour **chaque** item vivant, et refuse si la révision a bougé (personne n'écrit avec l'ancienne clé pendant la rotation). Les invitations en attente sont révoquées. |
| Paramètres KDF affaiblis par un client hostile (compte cassable) ou absurdes (DoS du client) | Bornes vérifiées côté serveur (`KdfParams::is_sane`). |
| Serveur malveillant qui **dicte des paramètres KDF faibles** au prelogin (`m_cost = 8, t_cost = 1` : la clé d'auth reçue se casse hors ligne, et le mot de passe maître avec) | Les clients appliquent les mêmes bornes avant de dériver (`MasterKey::derive` côté Rust, `deriveMasterKey` / `deriveExportKey` côté web) : hors bornes, rien n'est calculé ni envoyé. Plancher = minimum OWASP (19 MiB, 2 passes). Au-dessus du plancher, les paramètres sont **épinglés** par appareil (serveur + e-mail) après chaque déverrouillage réussi — qui prouve qu'ils sont les vrais — et un prelogin qui les fait baisser (moins de mémoire ou de passes) est refusé avant de dériver (`KdfParams::weaker_than` ; web : `web/src/lib/kdfPins.ts` ; Guiterm : `KnownAccount::kdf` dans `accounts.json`). Aucun client ne choisit de paramètres plus faibles que les précédents : une baisse ne peut venir que du serveur. Première connexion depuis un appareil : seul le plancher protège. |
| Lien de partage intercepté ou transféré | Le lien porte la clé (fragment `#…`, jamais envoyé au serveur ni dans un `Referer` : `Referrer-Policy: no-referrer`). Expiration obligatoire (`GUIVAULT_SEND_MAX_DAYS`), nombre d'ouvertures borné, et un **mot de passe** facultatif qui entre dans la dérivation des clés : sans lui, le lien seul n'ouvre rien. La page n'ouvre le contenu qu'au clic (« Ouvrir ») — l'aperçu d'une messagerie ne consomme pas de vue — puis retire le secret de la barre d'adresse. |
| Serveur (ou voleur de la base) qui veut lire un lien de partage | Il n'a que le chiffré et `SHA-256(access_key)` ; la clé de contenu et la clé d'accès sont tirées d'un secret de 128 bits qu'il ne voit jamais. Avec un mot de passe, même le lien complet ne suffit pas : il faudrait aussi casser un Argon2id 64 MiB. Il ne remet le chiffré qu'à qui présente `access_key` (qui n'a que l'identifiant ne peut ni lire, ni consommer une vue), efface le chiffré à la dernière vue et la ligne à l'expiration. Mot de passe deviné en ligne : frein par IP des routes d'authentification. |
| **Code PIN de l'extension** lu ou deviné | La user key est scellée dans le navigateur (mémoire de session, jamais sur disque) sous une clé qui mêle le PIN et une **part de 32 octets gardée par le serveur** pour cette session seulement (`docs/DEVERROUILLAGE.md`, `routes/pin.rs`). Qui lit la mémoire de l'extension (outils de développement) a le scellé, pas la part : il doit deviner le PIN **en ligne**, et le serveur efface la part au 5ᵉ mauvais essai (frein par IP en plus) — reste le mot de passe maître. Le serveur voit un vérificateur dérivé du PIN (il n'en garde que le SHA-256 ; un PIN étant court, un serveur malveillant pourrait le retrouver) et la part, qui sans le scellé resté dans le navigateur n'ouvre rien. Une session révoquée perd sa part (déclencheur sur `sessions.revoked_at`). Le PIN lui-même est gardé sur le disque, scellé sous la user key, pour être réarmé après une ouverture par mot de passe ou passkey : il ne s'ouvre qu'une fois le compte déjà ouvert. |
| **Extension verrouillée** laissée ouverte sur un poste | Verrouiller efface les clés et les items déchiffrés ; restent en mémoire de session les jetons, le profil et le compte enveloppé — ce que verrait aussi un voleur de la base : rien ne s'ouvre sans le mot de passe maître, la passkey ou le PIN. Rouvrir ne redemande pas le second facteur : la session du serveur continue, comme dans l'interface web ; « Se déconnecter » la ferme, et fermer le navigateur efface tout. La **passkey de l'extension** (identifiant de site = l'extension, ignorée du serveur) scelle la user key sous la clé que tire sa PRF : l'enveloppe est sur le disque, mais sans l'authentificateur et sa vérification (empreinte, code) elle n'ouvre rien. |
| **Accès d'urgence** détourné par le serveur | Le serveur garde des enveloppes (`wrap_emergency_key`) qu'il ne sait pas ouvrir : au pire, il les remet **au contact choisi** avant la fin du délai — jamais à lui-même ni à un tiers. Le donneur enveloppe vers une clé dont il a vérifié l'empreinte (comme pour un partage), et le contact n'ouvre qu'une enveloppe dont l'expéditeur est l'empreinte qu'il a épinglée en acceptant : un vault fabriqué par le serveur « au nom » du donneur est écarté. Le contexte propre à l'urgence (HKDF et AAD) empêche d'installer l'enveloppe comme appartenance au vault. Les éléments à lecture restreinte suivent : leur clé est enveloppée par le propriétaire pour le contact, sous un contexte à elle (`guivault/v2/emergency-item-key`), remise avec le vault, et le contact vérifie qu'elle vient du donneur. Rien de comparable à la récupération de compte critiquée chez Bitwarden, où le serveur garde de quoi rouvrir le coffre. |
| Recherche de fuites (rapport de santé) qui livrerait les mots de passe | Coffre local (l'application, sans serveur) : la même requête part directement chez Have I Been Pwned, qui voit alors l'adresse IP de l'appareil — dit sur la page, sur demande seulement. Sinon, k-anonymat : le client n'envoie que les 5 premiers caractères hexadécimaux du SHA-1 d'un mot de passe (un préfixe partagé par des centaines de mots de passe connus), reçoit tous les suffixes de ce préfixe — **avec remplissage**, pour que la taille de la réponse ne dise pas combien il y en a — et cherche le sien lui-même. Ni le serveur ni Have I Been Pwned ne voient le mot de passe ou son empreinte ; le relais cache en plus l'adresse de l'utilisateur au service. Seulement sur demande (« Rechercher les fuites »), désactivable pour tout le serveur (`GUIVAULT_HEALTH_LOOKUPS=false`). |
| Icône des sites qui trahirait les comptes de l'utilisateur | Désactivée par défaut (réglage par appareil). L'application et l'extension demandent la page d'accueil et l'icône **au site lui-même**, sans cookies ni référent : le site voit l'adresse de l'appareil, le serveur rien. L'interface web, qui ne peut pas lire un autre site, passe par le **relais du serveur** (`GET /lookups/site-icon`) : le serveur voit alors les adresses des sites demandés (`GUIVAULT_SITE_ICONS=false` le coupe). Aucun service tiers. L'icône est redessinée en PNG de 64 px (aucun SVG ni script gardé) et rangée chiffrée dans l'identifiant ; un client n'affiche qu'une image `data:` matricielle (`faviconOf`). Un script de page ne peut pas déclencher la récupération (message réservé au popup). |
| Membre qui lit un élément qu'un admin lui a fermé (lecture restreinte) | L'élément est chiffré sous sa propre clé, enveloppée pour ses seuls lecteurs (X25519 comme la clé du vault, contexte `guivault/v2/item-key`, liée au vault et à l'élément) : sans enveloppe, ni la clé du vault ni la base volée ne l'ouvrent. Ses versions précédentes sont re-chiffrées avec lui. Le client refuse de re-sceller un élément restreint sous la clé du vault (`sealingKey`). Ce qu'un membre a lu avant reste lu ; qui sort d'un groupe lecteur perd son enveloppe, et « Renouveler sa clé » re-chiffre l'élément. Le serveur peut refuser de servir une enveloppe, pas en fabriquer une valide. |
| Relais d'icônes détourné pour lire le réseau du serveur (SSRF) | Le serveur ne rend que des octets d'image reconnus à leur signature, jamais une page ; adresses privées, locales, de lien, réservées refusées (sauf `GUIVAULT_SITE_ICONS_PRIVATE=true`), vérifiées sur les adresses résolues avec connexion épinglée à l'adresse vérifiée, à chaque redirection ; `GET` sans cookies, 8 s et 512 Kio par réponse, 8 recherches à la fois, session obligatoire. |
| **Administrateur du serveur** (rôle `is_admin`, ou sa session volée) | Il voit ce que voit déjà le serveur — adresses, dates, tailles, nombre d'items — et rien de plus : aucune route d'administration ne rend un chiffré, et il n'a aucune clé. Il peut désactiver ou supprimer un compte (déni de service assumé, audité `admin.*`), pas un autre administrateur. Le rôle ne se donne que depuis le shell du serveur (`guivault admin grant`) : une session volée ne s'en fabrique pas d'autres. `GUIVAULT_ADMIN_ALLOWED_IPS` restreint d'où il agit. |
| Appareil inspecté (frontière, appareil prêté) | **Mode voyage** : seuls les vaults marqués sûrs en voyage restent sur les appareils ; le serveur ne sert plus les autres, que chaque client retire à sa synchronisation. Le couper redemande le mot de passe maître. Ne vaut que pour un appareil synchronisé après l'activation. |
| Serveur exposé à tout Internet | `GUIVAULT_ALLOWED_IPS` : hors des plages, `403 ip_not_allowed` sur tout (API, interface, liens) sauf la sonde de santé — sur l'adresse du client selon `GUIVAULT_TRUST_PROXY`. Défense en profondeur, pas un substitut au mot de passe maître. |
| E-mails (facultatifs) détournés pour hameçonner ou spammer | Aucun message ne contient de secret, de nom de vault (chiffré) ni de lien autre que l'adresse publique du serveur ; chacun rappelle que GuiVault ne demande jamais le mot de passe maître. Au plus 30 e-mails par heure vers d'autres adresses par compte. L'alerte de connexion depuis une IP inconnue et celles de changement de mot de passe ou de second facteur signalent un vol de mot de passe maître. Rien ne dépend de leur arrivée. |
| Sauvegarde volée | Même contenu que la base (voir la première ligne) : rien de lisible sans les mots de passe maîtres. Fichiers `0600`, dossier `0700` dans l'image. `GUIVAULT_SECRET` n'y est pas (à garder à part). |
| Sauvegarde corrompue ou incomplète découverte le jour où on en a besoin | Chaque sauvegarde est relue (gzip, lignes, SHA-256 par table) et, avec une base d'essai, restaurée puis re-sauvegardée à l'identique ; une table du schéma inconnue du format fait échouer la sauvegarde plutôt que de l'omettre. L'échec est visible dans l'administration. |
| Compte qui remplit le disque | Quota par compte (`GUIVAULT_QUOTA_MB`, ou fixé par un administrateur) sur les chiffrés vivants des vaults qu'il possède ; `507 quota_exceeded`. |
| Blobs de taille arbitraire | Tailles bornées par champ ; taille max d'item configurable ; limite globale du corps. |
| Mutex empoisonné, panique, surcharge | Runtime tokio, timeouts de 30 s, arrêt gracieux SIGTERM. |

## Ce que le serveur voit (assumé)

Adresses e-mail, appartenance aux vaults et rôles, nombre et **types**
d'items (`host`, `ssh-key`, `password`…), dates, révisions, IP/user-agent
des sessions, journal d'audit. Ces métadonnées suffisent à dire « Alice
partage 12 hôtes et 3 clés avec Bob », jamais lesquels. Des **passkeys**
du compte, il garde la clé publique, le nom, le compteur de signatures et
les dates d'usage — et une enveloppe de la user key qu'il ne sait pas
ouvrir. Des **pièces
jointes**, il voit la taille chiffrée (donc, à 41 octets par Mio près, la
taille du fichier), quand elles sont ajoutées, et à quel item elles
appartiennent — ni leur nom, ni leur type, ni leur contenu : chacune est
chiffrée sous une clé propre, gardée dans l'item. Des réglages
synchronisés, il voit la taille du blob et quand il change (chaque réglage
d'apparence modifié en est un) — pas son contenu. De l'historique et de la
corbeille, il garde les versions précédentes **chiffrées** (combien, quand,
remplacées par qui) : un item supprimé reste récupérable `GUIVAULT_TRASH_DAYS`
jours, y compris par qui obtiendrait la base **et** la clé du vault — ce que
« Supprimer définitivement » (corbeille) efface tout de suite. Un ancien
membre n'y a plus accès (404), et la rotation qui suit son départ
re-chiffre les versions sous la nouvelle clé.

Des **liens de partage**, il voit qui en crée, quand, leur taille, s'ils ont
un mot de passe, leurs expirations et chaque ouverture (date, IP) — pas leur
contenu ni leur nom (dans la fiche de l'auteur, sous sa user key). D'un lien
avec un fichier, il voit en plus la taille du fichier et chaque morceau
téléchargé ; le jeton de téléchargement qu'une ouverture donne (une heure,
seul son SHA-256 gardé) ne sert qu'à ce lien. Du **rapport de santé**, rien, sauf s'il relaie la recherche de fuites :
alors des préfixes de 5 caractères de SHA-1 (et leur nombre, à peu près
celui des mots de passe distincts du coffre), et qui demande la liste des
sites à 2FA. De
l'**accès d'urgence**, il voit qui a désigné qui, pour quels vaults, le
délai, et chaque étape (acceptation, demande, accord, refus) — ce qu'il faut
pour appliquer le délai.

## Limites connues

- **Pas de protection cryptographique contre le rejeu/rollback par le
  serveur** : un serveur malveillant peut renvoyer une ancienne version
  chiffrée d'un item (l'AAD ne contient pas la révision, pour que la
  rotation reste possible sans re-chiffrer sous une révision). Les clients
  détectent une **révision de vault qui recule** — ce que produit une base
  restaurée, ou un serveur qui rejoue sans maquiller — mais la révision
  n'est pas authentifiée : un serveur qui sert d'anciens chiffrés sous des
  révisions qui montent passait. Le **manifeste de vault** (`MANIFESTE.md`,
  actif depuis le 26 octobre 2026) le couvre pour tout vault qui en a un.
  Restent deux limites assumées : n'importe quel membre (lecteur compris)
  peut écrire un manifeste valide, et un serveur peut servir à un appareil
  qui n'a jamais rien vu de ce vault un état ancien mais cohérent (le
  compteur n'est retenu que par appareil).
- **Vault fabriqué par le serveur.** Un serveur malveillant peut créer un
  vault avec une clé à lui et y inscrire un utilisateur, pour qu'il y range
  des secrets. Les enveloppes de format 2 sont authentifiées : il ne peut
  pas en produire une au nom d'un membre — seulement sous sa propre clé, ou
  sous une clé qu'il ferait passer pour celle d'un membre dans la liste des
  membres. Le client montre donc qui a remis la clé (réglages du vault) et
  signale « clé non vérifiée » tant que l'empreinte de l'expéditeur n'est
  pas épinglée : c'est la **vérification de cette empreinte**, par le
  destinataire, qui ferme la porte — dès l'invitation : l'enveloppe y est
  jointe et s'ouvre avant d'accepter, et une clé différente de celle déjà
  vérifiée pour l'inviteur bloque l'acceptation. Une enveloppe de format 1
  (anonyme, d'avant) ne dit rien de son auteur ; une rotation de clé la
  remplace.
  Contrairement à une signature, l'authentification X25519 ne prouve rien
  à un tiers (le destinataire aurait pu fabriquer l'enveloppe lui-même) —
  inutile ici, où seul le destinataire a besoin de savoir.
- **Le délai de l'accès d'urgence est appliqué par le serveur**, pas par la
  cryptographie : un serveur compromis peut remettre les enveloppes au
  contact sans attendre (le contact étant, par construction, quelqu'un à qui
  le donneur a déjà confié ses clés). Le donneur est prévenu par e-mail
  d'une demande si le serveur a un SMTP ; sinon, ou si l'e-mail se perd, il
  la découvre à sa connexion suivante : le délai doit en tenir compte. Ce que le contact a lu pendant un accès
  accordé, il a pu le garder : reprendre la main n'efface pas sa mémoire,
  une rotation de clé si.
- **Le client est dans la base de confiance.** Un Guiterm compromis a le
  mot de passe maître. Rien côté serveur n'y peut quoi que ce soit.
- **Le mot de passe maître est irrécupérable.** Pas de réinitialisation, par
  construction.
- **Le second facteur TOTP protège la session, pas les données.** Son
  secret est déchiffrable par le serveur (il doit vérifier les codes) : un
  serveur compromis peut le lire — mais un serveur compromis n'a de toute
  façon rien d'autre à lire.
- **`users/lookup` et le 409 d'inscription** confirment l'existence d'un
  compte à un utilisateur authentifié (lookup) ou à n'importe qui (409).
  Acceptable pour un serveur d'équipe ; à revoir avant une offre publique
  (e-mail de confirmation à la place du 409).

## Interface web

L'interface servie à `/` fait la même cryptographie que Guiterm, dans le
navigateur (`web/src/lib/crypto.ts`, port de `guivault-crypto`). Le serveur
ne reçoit toujours que la clé d'auth et des enveloppes. Mais le code qui
manipule le mot de passe maître est **livré par le serveur à chaque
chargement** : c'est un cran de moins que le client de bureau, dont le code
est installé une fois et vérifiable.

- **Un serveur (ou un proxy) compromis peut servir une page modifiée** qui
  exfiltre le mot de passe maître. C'est le compromis classique des coffres
  web (même limite que Bitwarden ou Proton) : l'interface web ne protège
  pas contre un opérateur malveillant, seulement contre un opérateur honnête
  dont la base fuit. Qui veut cette garantie-là utilise Guiterm.
- **Vérifiable** : le build de l'interface est reproductible (mêmes
  sources, même `package-lock.json`, mêmes octets), et le serveur annonce
  le commit dont il est construit (`build_commit` de `/api/v1/health`).
  `scripts/verify-web.sh https://vault.example.com` reconstruit l'interface
  de ce commit et compare chaque fichier servi ; le CI le fait pour chaque
  image publiée (`server-image.yml`, job `verify`). Cela prouve ce qui a été
  servi *à ce poste, à ce moment* — pas à tout le monde : un serveur
  malveillant peut servir une autre page à une victime choisie. Contre ça,
  seul un client installé (l'application, Guiterm) protège.
- L'**extension**, elle, ne charge pas de code du serveur, sauf la **page
  relais** (`#/relay/…`, `docs/DEVERROUILLAGE.md`, étape 4) qu'elle ouvre
  pour signer avec la clé de sécurité au second facteur (rien de secret n'y
  passe : un défi signé) ou pour déverrouiller avec une passkey du compte
  (« Téléphone ») : là, la page voit la PRF de la passkey, et une page
  modifiée pourrait, pendant le même geste, lire aussi celle de la
  connexion. Même limite que l'interface web ; la passkey propre à
  l'extension (« Cet appareil ou une clé ») n'y passe pas. La réponse ne
  sort que vers la page elle-même (`postMessage`), où seul le script que
  l'extension y injecte la lit : un site tiers qui ouvrirait le relais n'en
  reçoit rien.
- Pour que *rien d'autre* que le binaire ne puisse injecter du code, la page
  est servie avec une CSP stricte (`script-src 'self'`, pas d'inline, pas
  de domaine tiers, `frame-ancestors 'none'`), sans referrer, et le binaire
  n'embarque aucun script externe — l'application est entièrement dans
  `web/dist`, compilée dans l'image.
- **Copie hors ligne** (Paramètres › Sécurité, et réglages du popup de
  l'extension ; **désactivée par défaut, par appareil**) : pour ouvrir le
  coffre quand le serveur ne répond pas, en lecture seule. Elle contient ce
  que le serveur garde, rien de plus — le compte enveloppé (paramètres
  Argon2id, user key et clé privée scellées), les clés de vault enveloppées,
  les noms et items chiffrés — dans l'IndexedDB de l'origine (le serveur
  pour le web, l'extension pour elle). Elle s'ouvre comme la connexion :
  Argon2id sur le mot de passe maître (plancher compris), puis
  déchiffrement. Sur le disque, elle vaut une copie de la base : rien
  d'exploitable sans le mot de passe maître, mais attaquable hors ligne —
  c'est le compromis de Bitwarden, à ne pas activer sur un ordinateur
  partagé. Le second facteur ne la protège pas (il protège la session au
  serveur). Pour que la page s'ouvre sans le serveur, l'interface web
  garde aussi son code dans le cache du navigateur (`public/sw.js`,
  service worker) : réseau d'abord pour les pages, cache seulement s'il ne
  répond pas, jamais l'API — une page en ligne est toujours celle du
  serveur ; un `sw.js` modifié remplace l'ancien au chargement suivant.
- **Rien n'atteint le disque et rien ne survit à l'onglet** (hors copie
  hors ligne activée, ci-dessus) : jetons et
  clés sont dans le `sessionStorage` de l'onglet — la page peut donc se
  recharger sans redemander le mot de passe maître, mais fermer l'onglet
  efface tout, et un autre onglet n'y a pas accès. Un délai d'inactivité
  réglable (Paramètres › Sécurité, 15 min par défaut) les efface avant
  cela ; `0` ne garde la session que le temps de l'onglet. Le
  `sessionStorage` est lisible par un script de cette origine, mais la CSP
  n'en laisse tourner aucun d'autre que l'application, et un script injecté
  dans l'application aurait de toute façon les clés en mémoire. Les items
  déchiffrés, eux, ne sont jamais stockés. Seules les empreintes épinglées,
  les paramètres Argon2id épinglés, la dernière révision vue de chaque
  vault et les préférences d'affichage sont en `localStorage`, ils ne sont
  pas secrets.
- La dérivation Argon2id (64 MiB, 3 passes) tourne en JavaScript : une à
  deux secondes à la connexion, comme dans Guiterm.
- **Éléments protégés** (`reprompt`, « Redemander le mot de passe maître »
  dans le formulaire) : avant d'afficher, copier, remplir, modifier,
  partager ou taper un tel élément, l'interface redemande le mot de passe
  maître et le vérifie sans le serveur (Argon2id, puis la user key doit
  s'ouvrir et être celle de la session) ; cinq minutes de grâce par élément,
  tout oublié au verrouillage. C'est un **garde de l'interface**, pas un
  chiffrement de plus : l'élément est déjà déchiffré en mémoire avec le
  reste du coffre. Il protège d'un regard ou d'une session laissée ouverte,
  pas d'un code qui tournerait dans la page. Le menu que l'extension pose
  dans les pages n'en reçoit rien (le service worker refuse ; on le remplit
  depuis le popup, qui demande), le remplissage d'Android non plus (il n'est
  pas dans l'index confié au service). Une session ouverte par passkey ne
  peut pas vérifier un mot de passe : elle demande de se reconnecter avec.
  `gv` les lit comme les autres, comme la CLI de Bitwarden.
- Les mêmes règles d'empreinte s'appliquent : inviter quelqu'un ou faire
  tourner une clé exige que son empreinte ait été vérifiée hors bande et
  épinglée dans *ce* navigateur.

- **CORS ouvert sur `/api/v1`** (pour l'extension de navigateur) : sans
  cookie ni session ambiante, une page tierce ne peut rien faire sans le
  jeton porteur ; l'en-tête `Access-Control-Allow-Origin: *` n'expose donc
  rien. Voir `docs/EXTENSION.md` pour le modèle de menace de l'extension.

## Ligne de commande (`gv`)

Même cryptographie, même plancher Argon2id et mêmes paramètres épinglés
que les autres clients. Ce qu'elle garde sur le disque (`0700`/`0600`,
détail dans `docs/CLI.md`) : le compte **enveloppé** et les jetons
(`account.json`), un cache des vaults **chiffré** (lisible sans le serveur),
et la user key + clé privée scellées sous une clé de session aléatoire
(`session.json`) que seule la coquille détient (`GUIVAULT_SESSION`, comme
`BW_SESSION` chez Bitwarden). Qui lit l'environnement de vos processus, ou
d'une commande lancée par `gv run`, lit ces secrets : c'est le prix d'une
session sans mot de passe à chaque commande. `gv lock` rend la clé de
session inutile, `gv logout` révoque la session au serveur et efface tout.
Les jetons de rafraîchissement tournent à chaque usage ; un verrou empêche
deux `gv` de faire tourner le même (le serveur y verrait un vol et
révoquerait la session). `gv set` écrit comme l'interface web : manifeste
porté, élément restreint scellé sous sa clé propre, élément protégé qui
redemande le mot de passe maître (refusé sans terminal) ; la valeur arrive
par l'entrée standard, jamais en argument sauf `--value`, qui avertit.

## Application (`docs/APP.md`)

**Coffre local** : un dossier qui garde ce que garderait le serveur, sans
clé — le crate `guivault-local` ne chiffre ni ne déchiffre rien, la crypto
est celle de l'interface. Qui copie le dossier peut attaquer le mot de
passe maître hors ligne, comme qui volerait la base du serveur : même
Argon2id, même plancher. Écritures atomiques sous verrou ; un `coffre.json`
illisible n'est jamais réécrit.

**Saisie automatique** (Windows, à la KeePass) : pour taper un identifiant,
l'interface en remet le texte en clair au processus de l'application
(`app-tauri/src/autotype.rs`), qui l'efface après la frappe. Il ne quitte
pas le poste. Garde-fous : rien n'est tapé tant que Ctrl, Alt, Maj ou
Windows sont enfoncés ; avant **chaque** caractère, la fenêtre cible doit
avoir le focus, sinon la saisie s'arrête (`autotype_focus_lost`) ; sans
cible, ni GuiVault, ni le bureau, ni la barre des tâches. Limites
assumées, les mêmes que KeePass : un enregistreur de frappe, ou une
application qui imite le titre d'une autre fenêtre, voit ce qui est tapé —
la correspondance se fait sur le titre, que toute application choisit pour
la sienne. D'où le choix explicite quand plusieurs identifiants
correspondent, et la possibilité de désactiver la saisie automatique par
identifiant. Pas encore d'« obfuscation à deux canaux » (KeePass : une
partie par le presse-papiers).

**Agent SSH** (`docs/APP.md`, « Agent SSH ») : les clés SSH cochées sont
déchiffrées dans le processus de l'application tant que le coffre est ouvert
(jamais écrites sur le disque), retirées au verrouillage. N'importe quel
processus de la session peut s'adresser à l'agent (tube nommé : l'utilisateur
et les administrateurs ; socket en `0600` ailleurs) : chaque signature est
donc **confirmée** dans la fenêtre, avec ce qui est signé et le programme
qui le demande ; l'accord « 10 minutes » par clé n'existe pas pour un agent
transféré sur un serveur distant. L'agent refuse d'ajouter ou de retirer des
clés, et le SHA-1 de `ssh-rsa`. Les éléments protégés n'y sont pas confiés.
Un logiciel malveillant qui tourne sous la session peut demander une
signature au mauvais moment et compter sur un clic distrait : la question
dit quel programme demande.

**Presse-papiers de l'application** (Windows) : exclu de l'historique et
du presse-papiers cloud de Windows, effacé par l'application au délai réglé
s'il n'a pas changé. Ce qu'une autre application lit pendant ce délai, elle
le lit — comme partout.

**Sauvegardes du coffre local** : des copies de `coffre.json`, chiffrées
comme lui, et ouvrables avec le mot de passe maître **de leur date** —
changer de mot de passe ne protège pas les sauvegardes d'avant d'un
mot de passe déjà compromis ; les effacer (dossier `backups/`) le fait.

**Archive d'un coffre** (Android, « Exporter le coffre ») : le dossier du
coffre en zip, chiffré comme lui — qui la trouve peut attaquer le mot de
passe maître hors ligne, comme avec le dossier. Les sauvegardes de
l'appareil n'y sont pas (elles s'ouvrent avec d'anciens mots de passe).
L'import refuse une archive dont un nom sort de son dossier, ne décompresse
que dans le cache de l'application, et n'adopte qu'un `coffre.json` que
cette version sait lire. La **sauvegarde Google** n'emporte pas les
coffres ; le transfert direct vers un nouveau téléphone, si
(`docs/ANDROID.md`).

**Copier entre un coffre et un serveur** (`docs/TRANSFERT.md`) : tout passe
chiffré, tel quel ; seules les clés de vault sont ré-enveloppées, dans
l'interface, pour le compte d'arrivée. Un compte créé depuis un coffre en
reprend le compte entier (même mot de passe maître, mêmes clés) : un
mot de passe compromis l'est des deux côtés — le changer sur l'un ne change
pas l'autre. La route d'import (`POST /vaults/{id}/import`) accepte des
dates fournies par le client, mais seulement du propriétaire, seulement pour
des ids jamais vus dans le vault, et plus du tout une fois le vault doté
d'un manifeste : elle ne peut ni écraser un item ni réécrire son histoire.

**Extension sur un coffre local** (`docs/EXTENSION.md`, « Coffre local ») :
l'hôte natif ne sert que des blobs ; l'extension déchiffre avec le mot de
passe maître. Le navigateur ne lance l'hôte que pour cette extension
(origines du manifeste). Un processus local qui atteindrait l'hôte
n'obtiendrait que ce qu'il lit déjà dans le dossier du coffre, et
pourrait y écrire comme il le peut déjà sur le fichier — avec le même
utilisateur, le dossier n'est pas une frontière ; le manifeste de vault
détecte un item rejoué ou retenu. L'hôte n'ouvre que les coffres déjà
ouverts dans l'application. L'inscription est un choix explicite, désactivé
par défaut.

## Déploiement

- **TLS obligatoire** devant le serveur. Sans TLS, les jetons et la clé
  d'auth passent en clair (les données restent chiffrées, mais une session
  volée permet de supprimer des vaults ou d'injecter des invitations) — et
  surtout, n'importe qui sur le chemin peut remplacer le JavaScript de
  l'interface par une version qui exfiltre le mot de passe maître. Servie
  ailleurs qu'en HTTPS (ou que depuis `localhost`), la page le dit en
  rouge : le navigateur la place hors « contexte sécurisé », ce qui lui
  retire au passage `crypto.randomUUID` et le presse-papiers.
- `GUIVAULT_TRUST_PROXY` : y mettre **l'adresse ou le réseau du proxy**
  plutôt que `true`. L'en-tête `X-Forwarded-For` est écrit par le client
  comme n'importe quel autre ; le croire sans condition laisse choisir son
  IP de rate-limit à qui peut joindre le port directement, donc
  brute-forcer des mots de passe maîtres sans jamais être limité. Avec une
  liste, l'en-tête n'est lu que si l'adresse de la connexion TCP — la seule
  chose qu'un client ne choisit pas — en fait partie. La chaîne est alors
  lue par la droite en sautant les proxys connus : que le proxy écrase
  l'en-tête ou qu'il l'ajoute à la suite, c'est l'adresse qu'il a réellement
  vue qui compte. `true` garde l'ancien comportement (première entrée, sans
  vérification) et suppose le port injoignable autrement.
- **Filtrer sur le nom d'hôte ne remplace pas un port fermé** : `Host` est
  choisi par le client au même titre que `X-Forwarded-For`. Ce qui restreint
  l'accès, c'est le réseau — publication sur `127.0.0.1`, réseau Docker
  privé, ou pare-feu.
- `GUIVAULT_SECRET` ne chiffre rien mais doit rester secret : il rend les
  sels de prelogin fictifs prévisibles s'il fuit (oracle d'existence).
- La base ne contient rien d'exploitable sans mots de passe maîtres, mais
  contient les métadonnées ci-dessus : à traiter comme confidentielle.

## Signaler une vulnérabilité

Voir la [politique de sécurité](../SECURITY.md) : *security advisory*
privée sur GitHub, délais, périmètre. Chaque serveur sert aussi
`/.well-known/security.txt` (RFC 9116) : le contact de son opérateur
(`GUIVAULT_SECURITY_CONTACT`) puis celui du projet.
