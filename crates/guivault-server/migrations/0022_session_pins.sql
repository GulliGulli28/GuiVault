-- Le code PIN de l'extension, adossé au serveur (`docs/DEVERROUILLAGE.md`) :
-- par session, le SHA-256 d'un vérificateur dérivé du PIN et une part de
-- 32 octets qui entre dans la clé scellant la user key (seule, elle n'ouvre
-- rien ; la user key scellée ne quitte pas le navigateur). Rendue contre le
-- bon vérificateur ; effacée au 5ᵉ mauvais essai.
CREATE TABLE session_pins (
    session_id      uuid PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    verifier_hash   bytea NOT NULL,
    share           bytea NOT NULL,
    failed_attempts int NOT NULL DEFAULT 0,
    created_at      timestamptz NOT NULL DEFAULT now()
);

-- Une session révoquée (déconnexion, révocation, mot de passe changé,
-- jeton rejoué, administration…) perd sa part : un seul endroit pour tous
-- les chemins, présents et à venir, qui posent `revoked_at`. `OR REPLACE` :
-- la vérification des sauvegardes vide la base d'essai table par table
-- (`backup::restore_check`) puis rejoue les migrations ; la fonction, elle,
-- y reste.
CREATE OR REPLACE FUNCTION session_pins_forget_revoked() RETURNS trigger AS $$
BEGIN
    DELETE FROM session_pins WHERE session_id = NEW.id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER sessions_revoked_forget_pin
    AFTER UPDATE OF revoked_at ON sessions
    FOR EACH ROW
    WHEN (NEW.revoked_at IS NOT NULL AND OLD.revoked_at IS NULL)
    EXECUTE FUNCTION session_pins_forget_revoked();
