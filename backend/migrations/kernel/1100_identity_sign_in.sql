-- Identity, part 1: sign-in with Pocket ID (OIDC), one-time app sign-in
-- codes, invites that create people, session lifetimes and push tokens.
--
-- Policy summary (thuis_app; FORCE also binds thuis_owner):
--   auth_flows       system only (sign-in happens before anyone is known)
--   app_auth_codes   system only
--   invites          unchanged (read: own rows, admin, system; write: admin, system),
--                    plus a guard: a used or revoked invite stays that way
--   sessions         unchanged policies; the guard now also keeps the
--                    lifetime columns kernel-only

------------------------------------------------------------------------------
-- core.auth_flows: an OIDC sign-in in progress (between /auth/login or
-- /invite/{code} and /auth/callback). Single use, about 10 minutes.
--
-- Only hashes of the state, the nonce and the browser binding cookie are
-- stored. The PKCE verifier is kept as is: it has to be sent to Pocket ID's
-- token endpoint, and is useless without the authorization code and the
-- client secret.
------------------------------------------------------------------------------
CREATE TABLE core.auth_flows (
    id                 uuid PRIMARY KEY DEFAULT uuidv7(),
    state_hash         bytea NOT NULL UNIQUE CHECK (octet_length(state_hash) = 32),
    browser_hash       bytea NOT NULL CHECK (octet_length(browser_hash) = 32),
    nonce_hash         bytea NOT NULL CHECK (octet_length(nonce_hash) = 32),
    pkce_verifier      text NOT NULL CHECK (length(pkce_verifier) BETWEEN 43 AND 128),
    client             text NOT NULL CHECK (client IN ('web', 'app')),
    return_to          text CHECK (return_to IS NULL
                                   OR (left(return_to, 1) = '/' AND length(return_to) <= 512)),
    app_redirect_uri   text CHECK (length(app_redirect_uri) BETWEEN 1 AND 200),
    app_code_challenge text CHECK (length(app_code_challenge) BETWEEN 43 AND 128),
    app_state          text CHECK (length(app_state) <= 200),
    invite_id          uuid REFERENCES core.invites (id) ON DELETE CASCADE,
    created_at         timestamptz NOT NULL DEFAULT now(),
    expires_at         timestamptz NOT NULL,
    used_at            timestamptz,
    CONSTRAINT auth_flows_app_fields CHECK (
        (client = 'app') = (app_redirect_uri IS NOT NULL AND app_code_challenge IS NOT NULL))
);
COMMENT ON TABLE core.auth_flows IS
    'OIDC sign-ins in progress (state, nonce, PKCE, browser binding). Kernel only.';
CREATE INDEX auth_flows_expiry ON core.auth_flows (expires_at);
CREATE INDEX auth_flows_by_invite ON core.auth_flows (invite_id) WHERE invite_id IS NOT NULL;

ALTER TABLE core.auth_flows ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.auth_flows FORCE ROW LEVEL SECURITY;
CREATE POLICY auth_flows_system ON core.auth_flows FOR ALL
    USING (core.is_system())
    WITH CHECK (core.is_system());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.auth_flows TO thuis_app;

------------------------------------------------------------------------------
-- core.app_auth_codes: what the server hands the iPhone app after sign-in
-- (thuis://auth/callback?code=...). 60 seconds, single use, stored hashed,
-- bound to the app's PKCE code challenge and redirect URI.
------------------------------------------------------------------------------
CREATE TABLE core.app_auth_codes (
    id             uuid PRIMARY KEY DEFAULT uuidv7(),
    code_hash      bytea NOT NULL UNIQUE CHECK (octet_length(code_hash) = 32),
    user_id        uuid NOT NULL REFERENCES core.users (id) ON DELETE CASCADE,
    code_challenge text NOT NULL CHECK (length(code_challenge) BETWEEN 43 AND 128),
    redirect_uri   text NOT NULL CHECK (length(redirect_uri) BETWEEN 1 AND 200),
    passkey_setup  boolean NOT NULL DEFAULT false,
    created_at     timestamptz NOT NULL DEFAULT now(),
    expires_at     timestamptz NOT NULL,
    used_at        timestamptz
);
COMMENT ON COLUMN core.app_auth_codes.passkey_setup IS
    'The person has just been given a Pocket ID account and still has to add a passkey.';
CREATE INDEX app_auth_codes_expiry ON core.app_auth_codes (expires_at);
CREATE INDEX app_auth_codes_by_user ON core.app_auth_codes (user_id);

ALTER TABLE core.app_auth_codes ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.app_auth_codes FORCE ROW LEVEL SECURITY;
CREATE POLICY app_auth_codes_system ON core.app_auth_codes FOR ALL
    USING (core.is_system())
    WITH CHECK (core.is_system());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.app_auth_codes TO thuis_app;

------------------------------------------------------------------------------
-- core.invites: revocation, and the Pocket ID account made for a newcomer
------------------------------------------------------------------------------
ALTER TABLE core.invites
    ADD COLUMN revoked_at timestamptz,
    ADD COLUMN provider_user_id text CHECK (length(provider_user_id) BETWEEN 1 AND 100);
COMMENT ON COLUMN core.invites.provider_user_id IS
    'The Pocket ID user created for this invite (its OIDC subject), when Thuis created one.';
CREATE INDEX invites_open ON core.invites (expires_at)
    WHERE used_at IS NULL AND revoked_at IS NULL;

-- A used or revoked invite stays used or revoked, and an invite never
-- changes whose it is, what it is for or its code.
CREATE FUNCTION core.invites_guard() RETURNS trigger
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
CREATE TRIGGER invites_guard BEFORE UPDATE ON core.invites
    FOR EACH ROW EXECUTE FUNCTION core.invites_guard();

------------------------------------------------------------------------------
-- core.sessions: sliding lifetimes and the Apple push environment
--
-- A session with idle_timeout_seconds slides: each use (at most once a
-- minute) moves expires_at to now + idle timeout, never past max_expires_at.
-- App sessions: 90 days idle. Web sessions: 12 hours idle, 7 days at most.
-- Agent sessions: until revoked.
------------------------------------------------------------------------------
ALTER TABLE core.sessions
    ADD COLUMN idle_timeout_seconds integer CHECK (idle_timeout_seconds > 0),
    ADD COLUMN max_expires_at timestamptz,
    ADD COLUMN apns_environment text CHECK (apns_environment IN ('production', 'sandbox'));
ALTER TABLE core.sessions
    ADD CONSTRAINT sessions_apns_token_length
    CHECK (apns_token IS NULL OR length(apns_token) BETWEEN 1 AND 200);
COMMENT ON COLUMN core.sessions.idle_timeout_seconds IS
    'Sliding lifetime: each use moves expires_at to now + this, up to max_expires_at. NULL = fixed.';
COMMENT ON COLUMN core.sessions.apns_environment IS
    'APNs environment of apns_token: production (TestFlight, App Store) or sandbox (Xcode builds).';
CREATE INDEX sessions_with_push ON core.sessions (user_id)
    WHERE apns_token IS NOT NULL AND revoked_at IS NULL;

-- Same rules as 1004, now also covering the lifetime columns: a person may
-- rename their sessions, set the push token and revoke them; everything
-- that decides how long a session lives is kernel business.
CREATE OR REPLACE FUNCTION core.sessions_guard() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS DISTINCT FROM OLD.revoked_at THEN
        RAISE EXCEPTION 'a revoked session stays revoked'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NOT core.is_system()
       AND (NEW.id, NEW.user_id, NEW.kind, NEW.token_hash, NEW.scopes, NEW.expires_at,
            NEW.created_at, NEW.idle_timeout_seconds, NEW.max_expires_at)
           IS DISTINCT FROM
           (OLD.id, OLD.user_id, OLD.kind, OLD.token_hash, OLD.scopes, OLD.expires_at,
            OLD.created_at, OLD.idle_timeout_seconds, OLD.max_expires_at)
    THEN
        RAISE EXCEPTION 'only the kernel may change a session''s owner, kind, token, scopes or lifetime'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
END
$$;
