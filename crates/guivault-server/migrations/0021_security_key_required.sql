-- Exiger la clé de sécurité au second facteur (`docs/PASSKEYS.md`) : le
-- code TOTP n'y vaut plus, les codes de récupération restent le recours.
-- Sur `user_totp` : l'option part avec le TOTP, comme les clés de sécurité.
ALTER TABLE user_totp ADD COLUMN security_key_required boolean NOT NULL DEFAULT false;
