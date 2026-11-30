-- Les groupes d'un vault partagé (`docs/DROITS.md`) : des membres du vault,
-- que les règles d'un élément citeront. Le nom est scellé sous la clé du
-- vault (type `vault-group`) ; NULL après une rotation faite par un client
-- qui ne l'a pas re-scellé (à renommer). L'id est choisi par le client (il
-- est dans l'AAD du nom).
CREATE TABLE vault_groups (
    vault_id    uuid NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    id          uuid NOT NULL,
    name_enc    bytea,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (vault_id, id)
);

-- Un membre retiré du vault quitte ses groupes (clé étrangère vers
-- `vault_members`).
CREATE TABLE vault_group_members (
    vault_id    uuid NOT NULL,
    group_id    uuid NOT NULL,
    user_id     uuid NOT NULL,
    PRIMARY KEY (vault_id, group_id, user_id),
    FOREIGN KEY (vault_id, group_id) REFERENCES vault_groups(vault_id, id) ON DELETE CASCADE,
    FOREIGN KEY (vault_id, user_id) REFERENCES vault_members(vault_id, user_id) ON DELETE CASCADE
);
CREATE INDEX vault_group_members_user_idx ON vault_group_members(vault_id, user_id);
