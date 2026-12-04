-- L'accès d'urgence ouvre aussi les éléments à lecture restreinte
-- (`docs/DROITS.md`) : leur clé propre, enveloppée par le donneur (le
-- propriétaire du vault, qui les lit toujours) pour son contact, avec
-- `wrap_emergency_item_key`. Remise comme l'enveloppe du vault, une fois
-- l'accès accordé. Une clé d'élément renouvelée efface l'enveloppe : le
-- client du donneur la refait (`GET /emergency/item-keys/missing`).
CREATE TABLE emergency_item_keys (
    grant_id    uuid NOT NULL,
    vault_id    uuid NOT NULL,
    item_id     uuid NOT NULL,
    wrapped_key bytea NOT NULL,
    PRIMARY KEY (grant_id, vault_id, item_id),
    FOREIGN KEY (grant_id, vault_id) REFERENCES emergency_vault_keys(grant_id, vault_id) ON DELETE CASCADE
);
CREATE INDEX emergency_item_keys_item_idx ON emergency_item_keys(vault_id, item_id);
