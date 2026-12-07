# `gv` — le coffre en ligne de commande

`crates/guivault-cli`, binaire `gv` (`guivault` est le serveur). Un client
comme Guiterm, l'interface web et l'extension : même cryptographie
(`guivault-crypto`), le serveur ne voit que la clé d'auth et des blobs. Il
lit, modifie un champ d'un élément existant (`gv set`), crée un secret
(`gv create`) et l'envoie à la corbeille (`gv delete`) ; pour le reste
(dossiers, déplacer, partager, restaurer), l'interface web ou Guiterm.

```bash
cargo install --path crates/guivault-cli      # ou : cargo build --release -p guivault-cli
gv login --server https://vault.example.com --email vous@example.com
eval "$(gv unlock)"                            # une fois par coquille
gv get gv://Personnel/GitHub/password
printf %s "$NOUVEAU" | gv set gv://Personnel/GitHub/password
```

## Commandes

| | |
|---|---|
| `gv login --server URL --email E` | mot de passe maître (et second facteur) sur le terminal ; imprime `export GUIVAULT_SESSION=…` |
| `eval "$(gv unlock)"` | déverrouille dans cette coquille — sans le serveur (`--raw` : la clé seule, pour fish ou PowerShell) |
| `gv lock` | ferme la session : `GUIVAULT_SESSION` ne vaut plus rien |
| `gv logout` | révoque la session au serveur et efface tout de ce poste |
| `gv status`, `gv sync [--accept]` | compte, session, fraîcheur du cache ; relire le serveur maintenant (`--accept` : voir « Manifestes ») |
| `gv list [--vault V] [--type T] [--json]` | les éléments (vault, type, nom, id) |
| `gv get <réf \| élément> [champ] [--vault V] [-n]` | un secret sur la sortie (`-n` : sans retour à la ligne) |
| `gv set <réf \| élément> [champ] [--vault V]` | écrit un champ d'un élément existant — voir « Écrire » ; la valeur sur l'entrée standard, sinon demandée deux fois sans écho (`--value V` existe, avec un avertissement) ; `--generate [--length N] [--no-symbols]` : un mot de passe tiré au hasard |
| `gv create <type> <nom> [champ=valeur]… [--vault V] [--generate …]` | crée un élément — voir « Créer et supprimer » ; l'id sur la sortie |
| `gv delete <réf \| élément> [--vault V] [--yes]` | l'envoie à la corbeille, après confirmation sur le terminal (`--yes` sans terminal) |
| `gv run [--env-file F]… -- cmd…` | lance `cmd` avec les variables dont la valeur est une référence `gv://` remplacées par le secret |
| `gv attachment list <réf \| élément> [--vault V]` | les pièces jointes d'un élément (nom, taille, id) |
| `gv attachment get <réf \| élément> [pièce jointe] [--vault V] [-o fichier \| -]` | la télécharge et la déchiffre : par défaut un fichier à son nom dans le dossier courant (`0600`, jamais par-dessus un existant), `-o -` sur la sortie ; `gv://vault/élément/pièce jointe` marche aussi |
| `gv ssh [arguments de ssh…]` | `ssh`, à qui le coffre donne le mot de passe de l'hôte et le code 2FA du moment — voir « SSH » |
| `gv completion bash \| zsh \| fish` | le script de complétion — voir « Complétion » |
| `gv aws credential-process <accès \| réf>` | le JSON attendu par `credential_process` (accès AWS par clés) |
| `gv git-credential get` | credential helper Git |
| `gv recover <source> [--email E] [--key-file F] [--out DOSSIER] [--password-stdin]` | tout ressortir en clair **sans serveur ni réseau**, d'un coffre local, d'une sauvegarde du serveur ou d'un export — voir « Récupération » |

Sans `GUIVAULT_SESSION`, une commande qui lit demande le mot de passe
maître si un terminal est là.

## Références

`gv://<vault>/<élément>[/<champ>]`, ou `gv://<élément>` (tous les vaults) :
noms (sans tenir compte de la casse) ou ids, `%20` pour une espace. Le vault
personnel répond aussi à `personal` / `perso`. Deux éléments de même nom :
`gv` les liste avec leur id.

Champ par défaut : le secret de l'élément — mot de passe (identifiant,
compte, hôte, connexion SQL), `secret` (clé d'API), `secret-access-key` (AWS),
contenu (note), numéro (carte), clé privée (clé SSH), commande (snippet).
Sinon : `password`, `username`, `totp` (le code du moment), `uri`, `notes`,
n'importe quel champ de l'élément en kebab-case (`access-key-id`,
`key-id`, `port`…) ou un champ personnalisé par son nom.

Un champ qui contient une référence KeePass `{REF:P@I:<id>}` vaut la
valeur visée, résolue dans le même vault comme l'interface web
([`ITEMS.md`](ITEMS.md), « Références entre champs ») — `get`, `run`,
`aws credential-process` et `git-credential`. Une référence sans cible,
circulaire ou trop profonde dans le champ lu est une erreur : `gv` ne
rend jamais le texte de la référence à la place du secret. `gv set` écrit
le champ tel quel : y mettre une référence la garde.

## Écrire

`gv set` modifie un champ d'un élément qui existe, avec les mêmes noms que
`gv get` (champ par défaut : le secret) :

```bash
printf %s "$NOUVEAU" | gv set gv://Personnel/GitHub/password   # pas de retour à la ligne en trop
gv set gv://Équipe%20infra/Base%20prod/password                  # demandé deux fois, sans écho
openssl rand -base64 32 | gv set gv://Stripe                     # un retour à la ligne final est retiré
gv set gv://Personnel/GitHub --generate                          # 20 caractères, jamais affiché
gv set Wi-Fi password --generate --length 32 --no-symbols
```

`--generate` tire la valeur comme le générateur de l'interface web
(minuscules, majuscules, chiffres et symboles, au moins un de chaque, de
4 à 128 caractères, 20 par défaut ; `--no-symbols` pour un site qui les
refuse). Elle n'est écrite que dans l'élément : `gv get` la relit.

L'écriture part de ce que sert le serveur à l'instant, pas du cache, et se
fait comme dans l'interface web :

- le manifeste du vault suit l'écriture ; un vault en écart
  ([Manifestes](#manifestes)) n'est pas écrit tant qu'on n'en a pas pris
  acte depuis l'interface web ;
- un élément à lecture restreinte reste scellé sous sa clé propre
  ([`DROITS.md`](DROITS.md)) ; le serveur refuse ce que les droits de
  l'élément interdisent (`item_forbidden`), un vault où l'on est lecteur est
  refusé avant ;
- modifié entre-temps par quelqu'un d'autre, l'élément est relu et le
  changement rejoué sur sa version (il ne touche qu'un champ) ;
- le JSON de l'élément garde tout ce que `gv` ne connaît pas ; un mot de
  passe remplacé passe dans l'historique de l'élément (les 10 derniers) ;
- un élément protégé (`reprompt`) redemande le mot de passe maître sur le
  terminal ; sans terminal, il est refusé ;
- l'identifiant ou l'hôte qui reprend un compte enregistré n'en garde que
  la copie : on modifie le compte, et `gv set` réécrit ses copies.

Refusé : une valeur vide (`gv set` ne vide pas un champ), un champ qui
n'existe pas (il n'en crée pas), la structure de l'élément (id, dossier,
compte relié, protection, étiquettes, URI au-delà de la première, champs
personnalisés comme liste) et un champ qui n'est pas une valeur simple. Un
nombre ou un booléen (le port d'un hôte) doit en être un. `totp` reçoit le
secret (base32 ou URI `otpauth://`), vérifié avant d'écrire.

## Créer et supprimer

```bash
gv create login GitHub username=alice uri=https://github.com --generate
printf %s "$JETON" | gv create api-key "Stripe prod" key-id=pk_live_1 url=https://dashboard.stripe.com
gv create aws Prod access-key-id=AKIA… < secret.txt            # un accès par clés
gv create note "Code du portail" --vault "Équipe infra" < note.txt
id=$(gv create account LDAP username=jdupont --generate)       # l'id sur la sortie
gv delete gv://Personnel/GitHub                                 # confirmation demandée
```

Types : `login`, `note`, `card`, `identity`, `aws`, `api-key`, `account`,
commencés vides comme le formulaire de l'interface web, dans le vault
personnel sauf `--vault`, à la racine (sans dossier). Les champs prennent
les noms de `gv set`, une valeur vide est passée. Le secret (mot de passe,
secret d'une clé d'API, clé secrète AWS, contenu d'une note, numéro de
carte) se lit sur l'entrée standard, sinon il est demandé deux fois sans
écho (Entrée : aucun), ou `--generate` le tire au hasard ; en argument
(`password=…`), `gv` avertit qu'il se voit. Un accès AWS qui reçoit une clé
est un accès par clés (`auth-type` sinon). L'écriture porte le manifeste du
vault, comme `gv set`.

`gv delete` envoie l'élément à la corbeille, d'où il se restaure depuis
l'interface web pendant `GUIVAULT_TRASH_DAYS` jours ; ses pièces jointes
restent avec lui, et ce qui reprenait un compte supprimé garde sa dernière
copie.

## Intégrations

```bash
# .env avec des références, jamais de secret en clair
DATABASE_PASSWORD=gv://Équipe%20infra/Base%20prod/password
STRIPE_KEY=gv://Stripe
gv run --env-file .env -- ./manage.py migrate
```

```ini
# ~/.aws/config : plus d'identifiants AWS en clair sur le disque
[profile prod]
credential_process = gv aws credential-process "Prod"
```

```bash
git config --global credential.helper '!gv git-credential'
```

Git demande `host` (et le port), `protocol`, parfois `username` : `gv`
répond avec l'identifiant dont une URI a cet hôte ; `store` et `erase` ne
font rien (le coffre s'écrit ailleurs).

### SSH

```bash
gv ssh ops@bastion.example                  # le mot de passe et le code 2FA viennent du coffre
GIT_SSH_COMMAND="gv ssh" git pull           # pareil pour Git par SSH
```

`gv ssh` lance `ssh` (ou `GV_SSH`) avec ses arguments, en se donnant comme
son askpass (`SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE=force`, OpenSSH ≥ 8.4) :
chaque question de ssh passe par `gv`, qui la reconnaît au texte qu'écrit
OpenSSH (`user@hôte's password: `, `(user@hôte) <question du serveur>`).

- Un mot de passe : celui d'un hôte du coffre (adresse et utilisateur) ou
  d'un identifiant dont une URI a cet hôte (`ssh://bastion.example`,
  `bastion.example:2222` — le port ne compte pas).
- Un code (« Verification code », « One-time password », Duo, pam_oath…) :
  le code TOTP du moment d'un identifiant dont une URI a cet hôte.
- L'utilisateur doit être le même, sauf élément sans utilisateur. Plusieurs :
  le premier par nom, les hôtes avant les identifiants. La sortie d'erreur
  dit quel élément a répondu.
- Le reste (empreinte d'un nouvel hôte, phrase de passe d'une clé, question
  inconnue, rien dans le coffre) est demandé sur le terminal, comme ssh
  l'aurait fait.

Sans session (`eval "$(gv unlock)"`), le mot de passe maître est demandé à
chaque question.

### Complétion

```bash
source <(gv completion bash)                              # dans ~/.bashrc
source <(gv completion zsh)                               # dans ~/.zshrc, après compinit
gv completion fish > ~/.config/fish/completions/gv.fish   # remplace celle du « gv » de GhostView
```

Commandes, options, types de `gv create`, et les noms des éléments et des
vaults (`--vault`). Les noms viennent de `gv __complete items|vaults`, qui
ne lit que le cache avec la session de la coquille : sans réseau, sans
invite, et rien sans `GUIVAULT_SESSION`. Après `gv ssh` et `gv run … --`,
la complétion de la commande lancée.

## Sécurité

Les éléments protégés par « Redemander le mot de passe maître »
(`reprompt`) se lisent avec `gv` comme les autres : la session (`gv unlock`)
a déjà demandé le mot de passe maître — c'est aussi le choix de la CLI de
Bitwarden. Les modifier (`gv set`) le redemande, sur le terminal.

Le modèle de la CLI de Bitwarden. Dans le dossier de `gv` (`GV_HOME`, sinon
`~/.config/guivault-cli`, `%APPDATA%\guivault-cli`), `0700`/`0600` :

- `account.json` — le compte **enveloppé** tel que le serveur le garde
  (paramètres Argon2id, user key et clé privée scellées : illisibles sans
  le mot de passe maître) et les jetons de session. Le jeton de
  rafraîchissement donne accès aux blobs chiffrés, pas aux secrets ; `gv
  logout` le révoque.
- `session.json` — la user key et la clé privée, scellées sous une clé de
  session aléatoire que seule la coquille a (`GUIVAULT_SESSION`). Qui lit
  l'environnement de vos processus a vos secrets : c'est le prix d'une
  session sans mot de passe à chaque commande, comme `BW_SESSION`.
  `gv unlock` en ouvre une nouvelle et rend l'ancienne clé inutile ; `gv
  lock` la ferme.
- `cache.json` — les vaults et leurs items, **chiffrés** comme sur le
  serveur, relus quand il a plus de cinq minutes. Serveur injoignable : le
  cache sert tel quel (avec un avertissement) — `gv` lit ses secrets
  hors ligne.
- `manifests.json` — par serveur, le plus grand compteur de manifeste vu
  pour chaque vault (voir plus bas). Pas secret, et gardé après `gv
  logout`.
- `sync.lock` — pendant une synchronisation. Les jetons de
  rafraîchissement tournent à chaque usage et le serveur prend la
  re-présentation d'un ancien pour un vol (la session est révoquée) : deux
  `gv` lancés en même temps ne rafraîchissent donc pas en même temps ;
  celui qui trouve le verrou lit le cache.

Comme les autres clients : plancher Argon2id avant de dériver, et
paramètres épinglés — un `gv login` à qui le serveur demande moins de
mémoire ou de passes que la dernière fois est refusé avant d'envoyer quoi
que ce soit. `gv run` passe les secrets dans l'environnement de la
commande, qui en fait ce qu'elle veut ; `gv get` les écrit sur la sortie.

### Pièces jointes

La clé d'un fichier est dans son élément, donc dans le cache ; le fichier
lui-même n'y est pas : `gv attachment get` demande le serveur. Chaque
morceau est vérifié (sa place, le fait d'être le dernier) : un fichier
tronqué, réordonné ou altéré ne se déchiffre pas. Voir
[`PIECES-JOINTES.md`](PIECES-JOINTES.md).

### Manifestes

Chaque lecture vérifie que le serveur sert chaque vault tel que ses membres
l'ont laissé, contre son manifeste ([`MANIFESTE.md`](MANIFESTE.md)) : ni
ancienne version d'un élément rejouée, ni élément retenu ou revenu après
suppression, ni manifeste plus ancien que le dernier vu d'ici. Un écart est
dit sur la sortie d'erreur, élément par élément, et **la lecture continue** —
un script qui dépend de `gv get` ne casse pas, mais son journal le montre.
`gv set`, lui, n'écrit pas dans ce vault ; quand il écrit, il réécrit le
manifeste avec l'élément, dans la même requête. L'écart se règle depuis l'interface web (« Prendre
acte »), où un membre qui écrit réécrit le manifeste. Après une
restauration connue du serveur, `gv sync --accept` fait des manifestes
servis la référence de ce poste (les écarts d'éléments, eux, restent
jusqu'à la réécriture).

## Récupération

`gv recover` ne parle à aucun serveur et n'a besoin d'aucune session :
seulement d'un fichier et d'un mot de passe. C'est la sortie de secours si
le serveur est perdu, si GuiVault n'est plus maintenu, ou pour vérifier
qu'une sauvegarde contient bien ce qu'on croit. Les formats qu'il lit sont
décrits dans [`FORMATS.md`](FORMATS.md) ; le code
(`crates/guivault-cli/src/recover.rs`) n'utilise que `guivault-crypto`.

```bash
gv recover ~/GuiVault/Maison                                     # un coffre local (son dossier)
gv recover "Maison.zip"                                          # un coffre exporté de l'application Android
gv recover ~/GuiVault/Banque --key-file ~/clés/Banque.keyx       # un coffre local à fichier clé
gv recover guivault-20261025-….jsonl.gz --email vous@example.com  # une sauvegarde du serveur
gv recover export-chiffré.json --out ./récupéré                   # un export protégé par mot de passe
```

| Source | Reconnue à | Mot de passe |
|---|---|---|
| Coffre local | un dossier avec `coffre.json`, ou l'archive `.zip` exportée par l'application Android | le mot de passe maître du coffre, et `--key-file` s'il a un fichier clé |
| Sauvegarde du serveur (`guivault backup`) | le gzip | le mot de passe maître du compte `--email` ; seuls ses vaults sont relus |
| Export JSON | `"format": "guivault-export-encrypted"` (ou `guivault-export`, en clair : sans mot de passe) | celui de l'export |

Le résultat est un dossier (`--out`, par défaut `guivault-recover-<date>`,
refusé s'il existe et n'est pas vide), en `0700`, fichiers en `0600` :

- `<vault>.json` par vault — un export GuiVault **en clair**, réimportable
  par Outils › Importer (ou relu par `gv recover` lui-même) ;
- `<vault>/<élément>/<fichier>` — les pièces jointes déchiffrées (pas
  dans un export chiffré, qui n'en contient pas).

Les manifestes sont vérifiés comme à chaque lecture : un écart est signalé,
la récupération continue. Un élément ou un fichier qui ne s'ouvre pas est
nommé sur la sortie d'erreur, le reste est écrit. `--password-stdin` lit le
mot de passe sur la première ligne de l'entrée standard (scripts, tests).
**Le dossier est en clair** : importez-le puis effacez-le.

