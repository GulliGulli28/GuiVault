-- Les droits d'écriture par élément (`docs/DROITS.md`) : pour un membre ou
-- un groupe du vault, accorder (`can_write = true`, un lecteur peut
-- modifier cet élément) ou retirer (`false`, un éditeur ne le peut pas).
-- Sans règle : le rôle. Admins et propriétaire ne sont jamais concernés.
-- Un membre qui quitte le vault, un groupe supprimé emportent leurs règles.
-- Pas de clé étrangère vers l'item : il peut être en corbeille, et ses
-- règles reviennent avec lui.
CREATE TABLE item_rules (
    vault_id    uuid NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    item_id     uuid NOT NULL,
    user_id     uuid,
    group_id    uuid,
    can_write   boolean NOT NULL,
    CHECK ((user_id IS NULL) <> (group_id IS NULL)),
    FOREIGN KEY (vault_id, user_id) REFERENCES vault_members(vault_id, user_id) ON DELETE CASCADE,
    FOREIGN KEY (vault_id, group_id) REFERENCES vault_groups(vault_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX item_rules_subject_idx ON item_rules(vault_id, item_id, COALESCE(user_id, group_id));
