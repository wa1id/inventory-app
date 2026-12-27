-- Identity: sign-in with Pocket ID is gone.
--
-- Owner: identity (range 1100-1199). See CONVENTIONS.md, AREA MAP, "identity".
--
-- People get in with an invite (a QR code scanned in the app), the console
-- with a QR code approved in the app or a login link. Nothing signs in
-- through Pocket ID any more, so what only it used goes:
--
--   core.auth_flows                       OIDC sign-ins in progress (1100)
--   core.users.oidc_sub                   the Pocket ID account a person signed in with (1001)
--   core.app_auth_codes.passkey_setup     "add a passkey" after Thuis made a Pocket ID account (1100)
--   core.invites.provider_user_id         the Pocket ID account an invite made (1100)
--   core.invites.login_code_browser_hash  the one browser that got its one-time codes (1101)
--
-- core.app_auth_codes itself stays: app builds up to 20 still swap a code
-- for the invite they opened in a web sheet.
--
-- The predump before every migration (deploy/README.md) keeps the dropped
-- values. Policies and grants of the remaining tables are unchanged.

DROP TABLE core.auth_flows;

-- 1004's rule for the system identity, without the subject it no longer has.
ALTER TABLE core.users DROP CONSTRAINT users_system_cannot_sign_in;
ALTER TABLE core.users
    ADD CONSTRAINT users_system_cannot_sign_in
    CHECK (kind = 'person' OR (status = 'disabled' AND NOT is_admin));
ALTER TABLE core.users DROP COLUMN oidc_sub;

ALTER TABLE core.app_auth_codes DROP COLUMN passkey_setup;

-- As in 1100: no rule about the browser an invite was bound to (1101).
CREATE OR REPLACE FUNCTION core.invites_guard() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.used_at IS NOT NULL AND NEW.used_at IS DISTINCT FROM OLD.used_at THEN
        RAISE EXCEPTION 'a used invite stays used'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS DISTINCT FROM OLD.revoked_at THEN
        RAISE EXCEPTION 'a revoked invite stays revoked'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF (NEW.id, NEW.user_id, NEW.purpose, NEW.code_hash, NEW.created_at)
       IS DISTINCT FROM (OLD.id, OLD.user_id, OLD.purpose, OLD.code_hash, OLD.created_at)
    THEN
        RAISE EXCEPTION 'an invite''s person, purpose and code never change'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
END
$$;
ALTER TABLE core.invites
    DROP COLUMN provider_user_id,
    DROP COLUMN login_code_browser_hash;
