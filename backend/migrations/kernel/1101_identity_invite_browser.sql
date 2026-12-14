-- Identity: a newcomer's Pocket ID one-time code goes to one browser only.
--
-- Owner: identity (range 1100-1199). See CONVENTIONS.md, AREA MAP, "identity".
--
-- With Pocket ID's admin API configured, opening an invite for a newcomer
-- makes their Pocket ID account and a one-time code that signs into it. The
-- first browser that opens the invite gets a random cookie, and its hash is
-- kept here; later opens get a new code only with that cookie. Without it,
-- someone who saw the invite URL could sign into the newcomer's Pocket ID
-- account, add their own passkey, and leave the invite open for the real
-- newcomer, who would notice nothing.
--
-- Policies unchanged (read: own rows, admin, system; write: admin, system).

ALTER TABLE core.invites
    ADD COLUMN login_code_browser_hash bytea
        CHECK (octet_length(login_code_browser_hash) = 32);
COMMENT ON COLUMN core.invites.login_code_browser_hash IS
    'SHA-256 of the cookie of the one browser that may get Pocket ID one-time codes for this invite (set by the first open).';

-- As in 1100, and the browser an invite was bound to never changes.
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
    IF OLD.login_code_browser_hash IS NOT NULL
       AND NEW.login_code_browser_hash IS DISTINCT FROM OLD.login_code_browser_hash
    THEN
        RAISE EXCEPTION 'an invite stays bound to the browser that opened it first'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
END
$$;
