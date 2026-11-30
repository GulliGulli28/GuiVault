# Architecture

## Vue d'ensemble

```
┌──────────────────────────┐      HTTPS (JSON)      ┌──────────────────────┐
│  Clients                 │ ◀────────────────────▶ │  guivault-server     │
│  Guiterm · web ·         │                        │  (axum)              │
│  extension · gv (CLI)    │  blobs chiffrés,       │                      │
│                          │  jetons opaques,       │  aucune clé          │
│  mot de passe maître     │  métadonnées           │  ▼ sqlx              │
│  ▼ guivault-crypto       │                        │  PostgreSQL          │
│  clés en mémoire         │                        └──────────────────────┘
└──────────────────────────┘
```

Cinq crates dans un workspace Cargo, une application web et son extension
de navigateur — quatre clients, une seule cryptographie :

| Crate | Rôle | Qui l'utilise |
|---|---|---|
| `guivault-crypto` | dérivation de clés, enveloppes (dont celles des vault keys, authentifiées), cycle de vie du compte | client **et** serveur (le serveur n'en utilise que le hachage des jetons/clé d'auth) |
| `guivault-protocol` | structs JSON des requêtes/réponses | client et serveur |
| `guivault-items` | formats en clair des secrets (`login`, `note`, `card`, `identity`, `aws`, `api-key`) — voir `docs/ITEMS.md` | clients seulement (le serveur ne les voit jamais) |
| `guivault-server` | routes, base, sessions, audit, historique et corbeille ; sert aussi `web/dist` à `/` | serveur |
| `guivault-cli` | `gv`, le coffre en ligne de commande : lire un secret par référence, `gv run`, `credential_process` AWS, credential helper Git — voir `docs/CLI.md` | développeurs, scripts, CI |
| `web/` | client dans le navigateur (Vite + React) ; `src/lib/crypto.ts` porte `guivault-crypto` en TypeScript | utilisateur sans Guiterm sous la main ; gestionnaire de mots de passe |
| `web/extension/` | extension de navigateur (MV3) : remplissage, TOTP, passkeys — le code de `web/src/lib` — voir `docs/EXTENSION.md` | navigation de tous les jours |

Les clients sont interchangeables : mêmes formats de blobs
(vérifiés par des vecteurs croisés, `crates/guivault-crypto/examples/vectors.rs`
et `tests/web_interop.rs`), même JSON d'items (celui de
`termius_core::guivault::entity::Payload`), même règle d'empreintes. Ce que
l'un écrit, l'autre le lit à la synchronisation suivante.

Chacun peut garder une copie **chiffrée** de ce que le serveur garde, pour
lire sans lui : Guiterm son workspace, l'interface web et l'extension leur
copie hors ligne (IndexedDB, à activer par appareil), `gv` son cache. Aucun
ne garde de secret en clair sur le disque.

## Hiérarchie de clés

```
mot de passe maître
  │  Argon2id(sel utilisateur, 64 MiB / 3 passes)         ← côté client
  ▼
master key (32 o) ─ jamais stockée, jamais envoyée
  ├─ HKDF "guivault/v1/auth" ─▶ auth key ──▶ envoyée au serveur
  │                                          re-hachée Argon2id (19 MiB / 2) → auth_hash
  └─ HKDF "guivault/v1/enc"  ─▶ stretched key
                                    │ enveloppe (XChaCha20-Poly1305)
                                    ▼
                               user key (32 o, aléatoire) ─ protected_user_key
                                    │ enveloppe
                                    ▼
                               clé privée X25519 ─ protected_private_key
                                    │ ouvre (X25519 avec l'expéditeur, HKDF, XChaCha20-Poly1305)
                                    ▼
                               vault key (32 o, une par vault) ─ wrapped_vault_key (par membre)
                                    │ enveloppe, AAD = "guivault/v1/item" ‖ vault_id ‖ item_id ‖ type
                                    ▼
                               items (JSON chiffré), nom du vault

                               clé d'élément (32 o, un élément à lecture restreinte) ─ item_keys (par lecteur,
                                    │ même enveloppe X25519, contexte "guivault/v2/item-key", liée au vault et à l'élément)
                                    ▼
                               cet item seul (même format, même AAD) — docs/DROITS.md
```

La *user key* scelle aussi les **réglages synchronisés** (AAD
`guivault/v1/user-settings`) : apparence, générateur, remplissage de
l'extension — un blob par utilisateur (`/users/me/settings`) que ses
autres appareils relisent. Le client le découpe en sections
(`web/src/lib/syncedSettings.ts`) ; un client réécrit telles quelles celles
qu'il ne connaît pas, et le dernier qui écrit l'emporte, section par
section.

Conséquences pratiques :

- **Changer de mot de passe** ré-enveloppe la *user key* et rien d'autre.
  Aucun item n'est re-chiffré. Les autres sessions sont révoquées.
- **Partager un vault** = envelopper sa *vault key* pour la clé publique du
  membre. Le serveur voit passer une enveloppe de 106 octets :
  `0x02 ‖ clé publique de l'expéditeur ‖ enveloppe symétrique`, sous une
  clé tirée (HKDF) d'un X25519 entre l'expéditeur et le destinataire, liée
  au vault par l'AAD. Seul le détenteur de la clé privée de l'expéditeur a
  pu la produire : le destinataire sait **qui** lui a remis la clé (son
  empreinte, affichée dans les réglages du vault), et le serveur ne peut ni
  en fabriquer une au nom d'un membre, ni reposer une enveloppe sur un
  autre vault. Le format 1 (boîte scellée libsodium, anonyme, 81 octets)
  se lit encore et s'affiche comme tel.
- **Retirer un membre** supprime son enveloppe, mais il a pu copier la clé :
  le client enchaîne sur une **rotation** (nouvelle vault key, tous les
  items **et leurs versions précédentes** re-chiffrés, nouvelles
  enveloppes pour chaque membre restant), appliquée atomiquement par le
  serveur. Un client qui ne sait pas re-chiffrer l'historique voit la
  corbeille et l'historique effacés plutôt que gardés illisibles.
- **AAD** : le serveur ne peut ni déplacer un item d'un vault à l'autre, ni
  en changer le type, ni échanger deux noms de vaults : le tag AEAD ne
  vérifierait plus.

## Modèle de données

```
users ──┬── sessions (jetons hachés, rotation, révocation)
        ├── vault_members ── vaults ──┬── items (blobs, révision, tombale)
        │                             ├── item_versions (historique, corbeille)
        │                             ├── invitations
        │                             └── emergency_vault_keys ─┐
        ├── emergency_grants (donneur → contact, délai, demande) ┘
        ├── sends (liens de partage : chiffré, empreinte d'accès, vues)
        └── audit_log
```

- `item_versions` : ce qu'un item était avant chaque modification, et la
  dernière version d'un item supprimé — des blobs chiffrés comme les items
  (même clé, même AAD), que le serveur garde sans les lire. Restaurer, c'est
  renvoyer une version telle quelle. `GUIVAULT_ITEM_HISTORY` versions par
  item, `GUIVAULT_TRASH_DAYS` jours dans la corbeille (effacement horaire).
  Un déplacement vers un autre vault (`DELETE …?moved=true`) n'y laisse
  rien.

- `users` : e-mail (citext), paramètres KDF + sel, `auth_hash` (PHC
  Argon2id), `protected_user_key`, `public_key`, `protected_private_key`.
- `vaults` : `kind` (`personal` : un par utilisateur, créé à l'inscription,
  non partageable ; `shared`), `name_enc`, `revision`.
- `vault_members` : rôle + `wrapped_vault_key`. Un seul `owner` par vault
  (index unique partiel).
- `items` : `item_type` en clair (pour filtrer sans déchiffrer — mais lié
  par l'AAD), `ciphertext`, `revision` (celle du vault au moment de
  l'écriture), `deleted_at` (pierre tombale, `ciphertext` vidé).
- `invitations` : `wrapped_vault_key` nullable (invité pas encore inscrit),
  statut `pending → accepted` ou `pending → awaiting_key → accepted`.
- `sends` : un lien de partage — `ciphertext` (vidé à la dernière vue),
  `access_hash` (SHA-256 de la clé d'accès), `owner_blob` (nom et secret du
  lien sous la user key de l'auteur), paramètres Argon2id du mot de passe
  facultatif, `max_views`/`views`, `expires_at` (effacement horaire).
- `emergency_grants` / `emergency_vault_keys` : l'accès d'urgence. Une
  désignation par couple (donneur, contact), `wait_days` (1 à 90),
  `accepted_at`, `requested_at`, `approved_at` ; l'état (`invited`,
  `accepted`, `requested`, `granted`) en découle. Une enveloppe par vault
  confié (`wrap_emergency_key`, format 2 sous le contexte
  `guivault/v2/emergency-key`), `NULL` quand une rotation l'a rendue caduque
  sans que le propriétaire la refasse (à renouveler).

## Synchronisation

Chaque vault porte un compteur `revision`, incrémenté à chaque écriture
d'item (`FOR UPDATE` sur la ligne du vault : deux écrivains concurrents ne
partagent jamais une révision). Un item mémorise la révision de sa dernière
écriture.

Protocole client :

1. `GET /sync` → profil, vaults (avec `revision`), invitations en attente.
2. Pour chaque vault dont la révision a bougé depuis le cache local :
   `GET /vaults/{id}/items?since=<révision connue>` → items modifiés
   (tombales comprises), triés par révision.
3. Écriture : `PUT /vaults/{id}/items/{item_id}` avec `base_revision` = la
   révision de l'item telle que le client la connaît (`null` pour une
   création). Le serveur répond **409 `revision_mismatch`** avec l'item
   courant dans `current` si quelqu'un est passé avant : le client déchiffre
   les deux versions, fusionne (ou demande à l'utilisateur), réessaie.

Les ids d'items et de vaults sont choisis **par le client** (UUID v4) :
ils font partie de l'AAD, il faut les connaître avant de chiffrer. Un id
d'item n'a de sens que dans son vault (clé primaire `(vault_id, id)`) :
déplacer une entité d'un vault à l'autre = tombale dans l'ancien, création
dans le nouveau, même id — les références entre entités (groupe d'un hôte,
clé d'un hôte) restent valables.

## Sessions

Jetons opaques (32 octets aléatoires, base64url). La base ne contient que
leur SHA-256 : une lecture de la base ne donne aucune session utilisable.

- **Accès** : 15 min. Une requête = une lecture indexée sur `sessions`.
- **Rafraîchissement** : 30 jours, **tourné à chaque usage**. Le hash du
  jeton précédent est conservé : le représenter (rejeu d'un jeton volé)
  révoque la session entière — ni le voleur ni la victime ne continuent,
  la victime se reconnecte.
- Révocation immédiate : déconnexion, liste des sessions, changement de
  mot de passe (toutes les autres sessions).

Pas de JWT : rien à signer, pas d'algorithme à confondre, révocation
instantanée.

## Invitations

| Cas | Flux |
|---|---|
| L'invité a un compte | `GET /users/lookup?email=` → clé publique + empreinte → l'inviteur vérifie l'empreinte hors bande, enveloppe la vault key → `POST /vaults/{id}/invitations` avec la clé → l'invité accepte → membre. |
| L'invité n'a pas de compte | `POST /vaults/{id}/invitations` sans clé → l'invité s'inscrit (l'invitation l'y autorise en mode `invite_only`) → accepte → `awaiting_key` → l'inviteur voit sa clé publique dans la liste, vérifie l'empreinte, `POST /invitations/{id}/complete` → membre. |

Une invitation porte un rôle ≤ celui de l'inviteur, expire (14 j), et est
révoquée automatiquement par une rotation de clé (elle portait l'ancienne).

## Rôles

| | reader | writer | admin | owner |
|---|:-:|:-:|:-:|:-:|
| lire les items | ✓ | ✓ | ✓ | ✓ |
| écrire / supprimer des items | | ✓ | ✓ | ✓ |
| membres, invitations, renommer, rotation, audit | | | ✓ | ✓ |
| supprimer le vault, transférer la propriété | | | | ✓ |

Un admin ne confère pas un rôle supérieur au sien et ne touche pas au
propriétaire. Le propriétaire ne quitte pas un vault : il transfère ou
supprime.

## Liens de partage

Un texte ou un élément (sans son rangement) confié à quelqu'un sans compte.
Le client tire un secret de 16 octets, en dérive (avec le mot de passe
facultatif, Argon2id) la clé du contenu et une clé d'accès, envoie le
chiffré et le SHA-256 de la clé d'accès, et donne
`https://<serveur>/#/send/<id>/<secret>`. Le destinataire ouvre la page (le
fragment ne quitte pas le navigateur), `GET /sends/{id}/access` dit s'il
faut un mot de passe, et « Ouvrir » présente la clé d'accès contre le
chiffré — une vue de consommée. Détail des formats dans `API.md`.

## Rapport de santé

Calculé par le client sur les items déchiffrés (`web/src/lib/health.ts`) :
faibles (`estimateStrength`), réutilisés, anciens (dernier changement du
mot de passe, sinon création de l'item), qui expirent. Deux questions
passent par des relais du serveur (`routes/lookups.rs`) : les fuites (Have
I Been Pwned, k-anonymat, un préfixe de 5 caractères par requête, jamais le
même deux fois) et la liste des sites qui acceptent un code TOTP
(2fa.directory, gardée 24 h en mémoire).

## Accès d'urgence

Le donneur désigne un contact (inscrit, empreinte vérifiée) et lui
enveloppe la clé de vaults dont il est propriétaire. Le contact accepte
(après avoir vérifié l'empreinte du donneur), puis peut demander l'accès ;
le serveur lui remet enveloppes et items au bout du délai sans refus, ou dès
l'accord du donneur. Côté web, ces vaults s'ajoutent à la session à part
(`emergencyVaults`), en lecture seule, sans corbeille ni historique ni
réglages ; l'export reste possible. Une rotation faite par le propriétaire
ré-enveloppe pour ses contacts ; faite par un autre (admin, Guiterm), elle
marque les enveloppes à renouveler, ce que la page « Accès d'urgence » du
propriétaire refait d'elle-même.

## Mode voyage

Avant de passer une frontière (ou de prêter un appareil), le compte ne garde
sur ses appareils que les vaults qu'il a marqués **sûrs en voyage**
(réglages du vault, par membre : chacun choisit pour lui). Le serveur
l'applique à la source : `db::VAULT_SELECT`, par lequel passe toute route
d'un vault, joint `users.travel_mode` et `vault_members.travel_safe` — un
vault non marqué n'existe plus pour ce compte (absent de `/sync`, 404
partout, comme un vault dont il ne serait pas membre). Chaque client le
retire à sa synchronisation suivante : la page et ses caches, la copie hors
ligne et le cache de l'extension (reconstruits à partir des vaults servis),
le cache de `gv` (remplacé à chaque `sync`).

- **L'activer** est immédiat (Paramètres › Sécurité › Mode voyage) ; le
  **couper** redemande le mot de passe maître (`auth_key` vérifiée) — sinon
  qui tient l'appareil déverrouillé n'aurait qu'à le couper — et prévient
  par e-mail.
- En voyage, un vault non marqué est introuvable : on ne peut pas le
  **ré-exposer** avant d'être rentré.
- C'est une protection de l'**appareil**, pas du serveur : les vaults restent
  sur le serveur, chiffrés comme toujours. Un appareil qui ne s'est pas
  synchronisé depuis l'activation les a encore (l'ouvrir en ligne suffit).
- Routes : `GET`/`PUT /users/me/travel`, `PUT /vaults/{id}/travel` ;
  migration `0015` ; test `travel_mode_keeps_only_the_vaults_marked_safe`.
  Web : `TravelSettings.tsx`, réglage « Sûr en voyage » de `VaultSettings`,
  bandeau tant qu'il est actif. Coffre local : sans objet.

## Ce que le serveur sait

Métadonnées visibles côté serveur, assumées : adresses e-mail, qui est
membre de quel vault avec quel rôle, nombre et types d'items, dates de
modification, IP et user-agent des sessions, journal d'audit. **Jamais** :
un nom de vault, un nom d'hôte, un identifiant, une clé, un mot de passe.

## Second facteur (TOTP)

Optionnel, par utilisateur. Le secret (RFC 6238, SHA-1, 6 chiffres, 30 s)
est chiffré au repos sous une clé HKDF du secret serveur (AAD = id
utilisateur) : un dump de base ne fabrique pas de codes. Huit codes de
récupération hachés (salés par le secret serveur), à usage unique.

Connexion en deux temps : `/auth/login` répond `202` avec un jeton de défi
(5 min, 5 essais) au lieu de la session ; `/auth/totp/verify` l'échange
contre la session. Activer le second facteur révoque les autres sessions.

Ce que ça protège : la **session**. Un attaquant avec le mot de passe
maître *et* un dump de base a tout, 2FA ou pas — voir `SECURITY.md`.

## Notifications temps réel

`GET /events` est un flux SSE. Un canal broadcast en mémoire (256
événements de profondeur) reçoit chaque écriture d'item, rotation,
changement d'appartenance et invitation, avec ses destinataires ; le flux
de chaque utilisateur filtre les siens. L'événement dit *que* quelque chose
a changé (`vault_changed` porte la révision, `settings_changed` celle des
réglages synchronisés, au seul utilisateur concerné), jamais quoi : le client
resynchronise. Rien n'est persisté — un client déconnecté rate des
événements et compare les révisions à la reconnexion, comme avant.

## Administration et sauvegardes

Le rôle d'administrateur du serveur (`users.is_admin`) se donne depuis le
shell (`guivault admin grant`) ; `routes/admin.rs` lui montre des
métadonnées (comptes, tailles, activité), jamais un chiffré, et lui permet
de désactiver, supprimer, fixer un quota ou ouvrir l'inscription à une
adresse. Les sauvegardes (`src/backup.rs`) sont un instantané
`REPEATABLE READ` de toutes les tables, écrit ligne par ligne tel que
PostgreSQL le rend (`row_to_json`) et relu tel quel
(`json_populate_recordset`), avec un SHA-256 par table ; la restauration
recrée le schéma de la sauvegarde (migrations jusqu'à sa version), charge
les lignes dans l'ordre des clés étrangères, remet les compteurs, puis
applique les migrations suivantes. `backup::TABLES` doit connaître chaque
table : une migration qui en crée une l'y ajoute.

## Ce qui n'est pas encore là

- **WebAuthn / clés de sécurité** en second facteur.
- **E-mails** : facultatifs (`src/mail.rs`, `GUIVAULT_SMTP_URL`) —
  invitations, inscriptions ouvertes, connexion depuis une IP nouvelle,
  mot de passe et second facteur, étapes de l'accès d'urgence — y compris
  son ouverture au bout du délai, guettée toutes les cinq minutes
  (`routes::emergency::notify_opened`, colonne `opened_notice_at`).
  Envoyés après la transaction, en arrière-plan ; rien n'en dépend.
- **Vérification d'e-mail** à l'inscription.
- **Vault personnel** : il ne se supprime qu'avec le compte
  (`DELETE /users/me`).
