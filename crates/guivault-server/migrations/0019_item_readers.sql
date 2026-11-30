-- La lecture restreinte d'un élément (`docs/DROITS.md`, étape 3).
--
-- `item_readers` : la liste de qui le lit (membres, groupes) ; vide, tous
-- les membres. Admins et propriétaire le lisent toujours, sans y figurer.
-- `item_keys` : la clé propre de l'élément, enveloppée pour chacun de ses
-- lecteurs effectifs (`wrap_item_key`) ; le serveur ne sait pas l'ouvrir.
-- Un élément est restreint s'il a des lecteurs listés ; son chiffré est
-- servi à tous les membres (le manifeste n'en dépend pas), seuls ses
-- lecteurs reçoivent leur enveloppe.
CREATE TABLE item_readers (
    vault_id    uuid NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    item_id     uuid NOT NULL,
    user_id     uuid,
    group_id    uuid,
    CHECK ((user_id IS NULL) <> (group_id IS NULL)),
    FOREIGN KEY (vault_id, user_id) REFERENCES vault_members(vault_id, user_id) ON DELETE CASCADE,
    FOREIGN KEY (vault_id, group_id) REFERENCES vault_groups(vault_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX item_readers_subject_idx ON item_readers(vault_id, item_id, COALESCE(user_id, group_id));

-- Un membre qui quitte le vault perd ses enveloppes ; il a pu garder la
-- clé, d'où « Renouveler la clé » (un nouveau chiffrement de l'élément).
CREATE TABLE item_keys (
    vault_id    uuid NOT NULL,
    item_id     uuid NOT NULL,
    user_id     uuid NOT NULL,
    wrapped_key bytea NOT NULL,
    PRIMARY KEY (vault_id, item_id, user_id),
    FOREIGN KEY (vault_id, user_id) REFERENCES vault_members(vault_id, user_id) ON DELETE CASCADE
);
