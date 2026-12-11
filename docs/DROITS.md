# Droits par élément

Dans un vault partagé, chaque membre a un rôle (`reader`, `writer`,
`admin`, `owner`) qui vaut pour tous les éléments. On veut qu'un **admin du
vault** puisse, élément par élément, changer qui peut **lire** et qui peut
**modifier** : pour des membres, ou pour des **groupes** de membres. Sans
réglage, rien ne change : le rôle s'applique.

Exemple : le compte de service LDAP du vault « Infra » n'est lisible que du
groupe « Admins système » ; la page de procédure, lisible de tous, n'est
modifiable que par deux personnes.

## Les règles

Décidées le 27 novembre 2026 : admins et propriétaire toujours tout, lecture
restreinte par une liste de qui lit, groupes propres au vault.

- **Admins et propriétaire lisent et modifient tout.** Ce sont eux qui
  posent les règles : une règle contre eux se contournerait (ils changent
  les règles, font la rotation de clé). Les règles visent les `reader` et
  les `writer`.
- **Lecture** : un élément est lisible de tous les membres (défaut), ou
  **restreint** à une liste de membres et de groupes. Une liste plutôt que
  des refus : un nouveau membre, ou un membre ajouté à un groupe sans
  rapport, ne lit pas un élément restreint par défaut.
- **Écriture** : le rôle par défaut, et des exceptions par membre ou par
  groupe — **accorder** (un `reader` peut modifier cet élément) ou
  **retirer** (un `writer` ne peut pas). Qui ne lit pas un élément ne peut
  pas le modifier.
- **Priorité** : une règle qui nomme le membre l'emporte sur celle d'un de
  ses groupes ; entre deux groupes, l'accord l'emporte sur le retrait.
- **Groupes** : propres à un vault, gérés par ses admins (nom chiffré sous
  la clé du vault, membres pris parmi ceux du vault).

## Comment c'est garanti

Les deux droits ne se protègent pas de la même façon.

**L'écriture est une règle du serveur.** Il refuse `PUT` / `DELETE` d'un
élément à qui n'en a pas le droit (`403 item_forbidden`), comme il le fait
déjà d'un `reader`. Pas de crypto nouvelle : le serveur sait déjà qui écrit
quoi. Règles stockées en clair côté serveur (qui, quel élément, accord ou
retrait), c'est de la métadonnée comme les rôles.

**La lecture est garantie par le chiffrement**, pas par le serveur : sinon
un serveur compromis, ou la base volée, la contournerait (règle n°1).

- Un élément restreint est scellé sous **sa propre clé** (32 octets
  aléatoires), avec le même format et la même AAD qu'aujourd'hui
  (`seal_item`, `0x01` inchangé) — seule la clé change.
- Cette clé est **enveloppée pour chaque lecteur** (et chaque admin) comme
  l'est la clé du vault (`wrap_vault_key`, format `0x02`, avec une AAD qui
  la lie au vault **et** à l'élément : une enveloppe ne se replace pas sur
  un autre élément). Le serveur garde les enveloppes et ne remet à chacun
  que la sienne.
- Le chiffré est servi **à tous les membres** : le manifeste ne change pas
  (empreinte du chiffré), et les autres voient une ligne « Élément
  restreint », sans nom ni contenu — son type est déjà visible du serveur.
- **Restreindre** un élément le re-chiffre sous une clé neuve, **versions
  précédentes comprises** (elles étaient lisibles de tous) ; **retirer un
  lecteur** fait de même (il a pu garder la clé) : une rotation, mais pour
  un élément. Ce qu'un membre a déjà lu ou copié avant ne s'efface pas.
- **Les groupes bougent les clés** : ajouter un membre à un groupe qui lit
  des éléments restreints lui enveloppe leurs clés ; l'en retirer les
  re-chiffre. C'est le client d'un admin qui le fait (il a les clés), dans
  la même opération.

## Ce que ça touche

| Où | Quoi |
|---|---|
| Serveur | Migrations : groupes du vault (`vault_groups`, `vault_group_members`), règles par élément (`item_rules`), enveloppes de clés d'élément (`item_keys`) — dans `backup::TABLES`. Routes des groupes et des règles (admins), refus d'écrire, enveloppes servies avec les items. Audit de chaque changement. `tests/api.rs`. |
| `guivault-crypto` | Envelopper une clé d'élément (AAD propre), vecteurs d'interop avec le web. |
| Web, extension | Groupes dans les réglages du vault ; panneau « Droits » sur la fiche (admins) ; ligne « Élément restreint » ; ouvrir un élément restreint avec sa clé ; boutons d'écriture masqués quand on ne peut pas. |
| Rotation de clé du vault | Les clés d'élément ne changent pas ; retirer un membre du vault re-chiffre les éléments restreints qu'il lisait. |
| Invitations, rôles, groupes | Rien pour un nouveau membre (liste explicite). Un nouvel admin, un membre ajouté à un groupe lecteur attend sa clé : le client d'un admin la lui pose à l'ouverture du vault (`repairItemKeys`, empreinte vérifiée). Qui sort d'un groupe ou n'est plus admin perd son enveloppe (`prune_item_keys`) ; il a pu garder la clé : « Renouveler sa clé ». |
| Accès d'urgence | Le propriétaire (qui lit tout) enveloppe la clé de chaque élément restreint pour ses contacts d'urgence (`wrap_emergency_item_key`, table `emergency_item_keys`), remise avec le vault une fois l'accès accordé. Son client le fait à chaque synchronisation (`repairEmergencyItemKeys`) ; une clé renouvelée efface l'enveloppe, refaite à sa prochaine connexion — d'ici là, l'élément reste fermé au contact. |
| Déplacer, copier vers un autre vault | L'élément y arrive sous la clé de ce vault, sans restriction : ses lecteurs et ses règles ne suivent pas, et le vault de départ les oublie (avec ses versions précédentes, scellées sous sa clé propre) — ramené, c'est un élément ordinaire. |
| Le dernier lecteur listé s'en va | Membre parti, groupe supprimé : l'élément reste restreint, lisible des admins et du propriétaire seuls (restreint = des lecteurs listés **ou** une clé à lui, `db::RESTRICTED_ITEMS`). Un admin lui choisit d'autres lecteurs, ou le rend à tous. |
| Corbeille | Un élément restreint y garde ses lecteurs et ses clés, que la corbeille remet à ses lecteurs : il se relit et se restaure comme avant. Effacé pour de bon, ses droits partent avec lui (`db::forget_gone_rights`). |
| Coffre local, transfert | Pas de membres, donc pas de règles : copier un vault vers un coffre local garde les éléments pour soi, sans leurs règles (dit dans le dialogue) : un élément restreint y est re-scellé sous la clé du vault, et un élément dont on n'est pas lecteur n'est pas copié (dit dans le bilan). |
| `gv`, `gv recover` | Ouvrir un élément restreint avec son enveloppe ; `gv set` le re-scelle sous sa clé propre, et laisse le serveur juger des règles d'écriture ; `FORMATS.md` décrit l'enveloppe et la table. |
| Extension | Le service worker n'a pas déchiffré l'élément : il reprend sa clé du cache, reposée à chaque chargement (`loadItemsCache` → `rememberItemKeys`), pour l'écriture demandée comme pour celles qu'elle entraîne (un compte et ce qui le reprend, une icône de site). Testé par `web/extension/src/vaultops.test.ts`. |
| Guiterm | Ouvre un élément restreint avec son enveloppe et le re-scelle sous sa clé propre (`core/src/guivault/restricted.rs`) ; sans enveloppe, l'élément quitte le poste sans être supprimé en face. Une écriture refusée (`item_forbidden`) est dite, comme dans un vault en lecture seule, sans arrêter la synchronisation. Sa rotation laisse les éléments restreints tels quels et re-scelle les noms des groupes. |

## Étapes

1. **Groupes du vault** — fait : `routes/groups.rs` (migration `0017`,
   noms re-scellés par la rotation), `components/VaultGroups.tsx` dans les
   réglages du vault, test `vault_groups_are_set_by_admins_and_follow_membership_and_rotation`.
   Sans effet tant qu'aucune règle ne les cite.
2. **Écriture par élément** — fait : migration `0018` (`item_rules`),
   `routes/rules.rs`, refus dans `db::require_item_write` (items, purge,
   pièces jointes) ; côté web `lib/rights.ts` (la même règle, testée),
   boutons d'écriture selon l'élément, « Droits… » (admins,
   `RightsDialog.tsx`) et l'étiquette « droits particuliers » sur la fiche.
   Test `item_rules_grant_and_deny_writes_member_over_group_and_grant_over_deny`.
   Le popup de l'extension s'en tient au rôle (le serveur refuse le reste).
3. **Lecture restreinte** — fait : migration `0019` (`item_readers`,
   `item_keys`), `routes/readers.rs`, `wrap_item_key` / `wrapItemKey`
   (vecteurs dans les deux sens) ; le client scelle chaque écriture sous la
   bonne clé (`sealingKey`, refus plutôt que la clé du vault), la rotation
   du vault laisse les éléments restreints tels quels, « Qui peut le lire »
   dans « Droits… », clés posées par les admins ; `gv` et `gv recover` les
   ouvrent. Tests `restricted_items_open_only_for_their_readers_and_follow_groups`,
   `restricted_items_keep_their_key_when_their_last_reader_goes`,
   `restricted_items_come_back_from_the_trash_and_forget_once_gone`,
   `restricted.test.ts`.
4. **Accès d'urgence** — fait : migration `0020` (`emergency_item_keys`),
   `GET /emergency/item-keys/missing` et `POST /emergency/item-keys`
   (donneur), enveloppes jointes aux items remis au contact, qui vérifie
   qu'elles viennent du donneur. Test
   `emergency_access_opens_restricted_items_with_their_own_envelope`.

Chaque étape se livre seule, avec ses tests (`tests/api.rs`, unitaires
web, scénario E2E de l'app pour les étapes 2 et 3).
