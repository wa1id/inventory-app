-- Kernel base schema, part 2: people, their permissions, invites and sessions.
--
-- Policy summary (thuis_app; FORCE also binds thuis_owner):
--   permissions, presets   read: any signed-in person, system   write: admin, system
--   users                  read: any signed-in person, system   write: admin, system
--   user_permissions       read: own rows, admin, system        write: admin, system
--   invites                read: own rows, admin, system        write: admin, system
--   sessions               read: own rows, admin, system        update: own rows, admin, system
--                                                               insert/delete: admin, system

------------------------------------------------------------------------------
-- core.permissions: every permission a registered module checks.
------------------------------------------------------------------------------
CREATE TABLE core.permissions (
    key         text PRIMARY KEY
                CHECK (key ~ '^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$'),
    module      text NOT NULL CHECK (module ~ '^[a-z][a-z0-9_]*$'),
    description text NOT NULL DEFAULT '',
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);
COMMENT ON TABLE core.permissions IS
    'Permissions declared by modules (inventory.read, returns.print). Synced from the module registry.';
CREATE TRIGGER permissions_touch BEFORE UPDATE ON core.permissions
    FOR EACH ROW EXECUTE FUNCTION core.touch();

ALTER TABLE core.permissions ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.permissions FORCE ROW LEVEL SECURITY;
CREATE POLICY permissions_read ON core.permissions FOR SELECT
    USING (core.is_system() OR core.current_user_id() IS NOT NULL);
CREATE POLICY permissions_write ON core.permissions FOR ALL
    USING (core.is_system() OR core.is_admin())
    WITH CHECK (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.permissions TO thuis_app;

------------------------------------------------------------------------------
-- core.presets: named permission bundles (Partner, Kid, House-sitter).
------------------------------------------------------------------------------
CREATE TABLE core.presets (
    id          uuid PRIMARY KEY DEFAULT uuidv7(),
    name        text NOT NULL UNIQUE CHECK (length(btrim(name)) BETWEEN 1 AND 60),
    description text NOT NULL DEFAULT '',
    permissions text[] NOT NULL DEFAULT '{}',
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    version     integer NOT NULL DEFAULT 1
);
COMMENT ON COLUMN core.presets.permissions IS
    'Permission keys. Not a foreign key: a preset may name permissions of a module that is not registered.';
CREATE TRIGGER presets_touch BEFORE UPDATE ON core.presets
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();

ALTER TABLE core.presets ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.presets FORCE ROW LEVEL SECURITY;
CREATE POLICY presets_read ON core.presets FOR SELECT
    USING (core.is_system() OR core.current_user_id() IS NOT NULL);
CREATE POLICY presets_write ON core.presets FOR ALL
    USING (core.is_system() OR core.is_admin())
    WITH CHECK (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.presets TO thuis_app;

------------------------------------------------------------------------------
-- core.users: the people of the household.
------------------------------------------------------------------------------
CREATE TABLE core.users (
    id           uuid PRIMARY KEY DEFAULT uuidv7(),
    display_name text NOT NULL CHECK (length(btrim(display_name)) BETWEEN 1 AND 80),
    oidc_sub     text UNIQUE,
    is_admin     boolean NOT NULL DEFAULT false,
    preset_id    uuid REFERENCES core.presets (id) ON DELETE SET NULL,
    status       text NOT NULL DEFAULT 'active' CHECK (status IN ('invited', 'active', 'disabled')),
    locale       text NOT NULL DEFAULT 'nl' CHECK (locale IN ('nl', 'en')),
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    version      integer NOT NULL DEFAULT 1
);
COMMENT ON COLUMN core.users.oidc_sub IS 'Pocket ID subject; NULL until the first sign-in.';
CREATE TRIGGER users_touch BEFORE UPDATE ON core.users
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();

ALTER TABLE core.users ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.users FORCE ROW LEVEL SECURITY;
-- Every signed-in member sees every person, for display names on shared records.
CREATE POLICY users_read ON core.users FOR SELECT
    USING (core.is_system() OR core.current_user_id() IS NOT NULL);
-- Only the admin and kernel-internal code change people. Self-service profile
-- edits go through kernel code (identity area), which decides which columns.
CREATE POLICY users_write ON core.users FOR ALL
    USING (core.is_system() OR core.is_admin())
    WITH CHECK (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.users TO thuis_app;

------------------------------------------------------------------------------
-- core.user_permissions: extra permissions on top of a person's preset.
------------------------------------------------------------------------------
CREATE TABLE core.user_permissions (
    user_id    uuid NOT NULL REFERENCES core.users (id) ON DELETE CASCADE,
    permission text NOT NULL REFERENCES core.permissions (key) ON DELETE CASCADE ON UPDATE CASCADE,
    granted_by uuid REFERENCES core.users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, permission)
);

ALTER TABLE core.user_permissions ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.user_permissions FORCE ROW LEVEL SECURITY;
CREATE POLICY user_permissions_read ON core.user_permissions FOR SELECT
    USING (core.is_system() OR core.is_admin() OR user_id = core.current_user_id());
CREATE POLICY user_permissions_write ON core.user_permissions FOR ALL
    USING (core.is_system() OR core.is_admin())
    WITH CHECK (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.user_permissions TO thuis_app;

------------------------------------------------------------------------------
-- core.invites: one-time codes (QR invites, admin login links). Stored hashed.
------------------------------------------------------------------------------
CREATE TABLE core.invites (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    user_id    uuid NOT NULL REFERENCES core.users (id) ON DELETE CASCADE,
    purpose    text NOT NULL DEFAULT 'invite' CHECK (purpose IN ('invite', 'login_link')),
    code_hash  bytea NOT NULL UNIQUE CHECK (octet_length(code_hash) = 32),
    created_by uuid REFERENCES core.users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    used_at    timestamptz
);
CREATE INDEX invites_by_user ON core.invites (user_id);

ALTER TABLE core.invites ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.invites FORCE ROW LEVEL SECURITY;
CREATE POLICY invites_read ON core.invites FOR SELECT
    USING (core.is_system() OR core.is_admin() OR user_id = core.current_user_id());
CREATE POLICY invites_write ON core.invites FOR ALL
    USING (core.is_system() OR core.is_admin())
    WITH CHECK (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.invites TO thuis_app;

------------------------------------------------------------------------------
-- core.sessions: one per signed-in device (app), browser (web) or print agent.
-- The bearer token / cookie value is random; only its SHA-256 is stored.
------------------------------------------------------------------------------
CREATE TABLE core.sessions (
    id           uuid PRIMARY KEY DEFAULT uuidv7(),
    user_id      uuid NOT NULL REFERENCES core.users (id) ON DELETE CASCADE,
    kind         text NOT NULL CHECK (kind IN ('app', 'web', 'agent')),
    token_hash   bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    device_name  text,
    platform     text,
    apns_token   text,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz,
    expires_at   timestamptz,
    revoked_at   timestamptz
);
CREATE INDEX sessions_by_user ON core.sessions (user_id);

ALTER TABLE core.sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.sessions FORCE ROW LEVEL SECURITY;
-- Token lookup happens before anyone is known, so it runs as system.
CREATE POLICY sessions_read ON core.sessions FOR SELECT
    USING (core.is_system() OR core.is_admin() OR user_id = core.current_user_id());
-- People may rename or revoke their own sessions; they cannot move one to someone else.
CREATE POLICY sessions_update ON core.sessions FOR UPDATE
    USING (core.is_system() OR core.is_admin() OR user_id = core.current_user_id())
    WITH CHECK (core.is_system() OR core.is_admin() OR user_id = core.current_user_id());
CREATE POLICY sessions_insert ON core.sessions FOR INSERT
    WITH CHECK (core.is_system() OR core.is_admin());
CREATE POLICY sessions_delete ON core.sessions FOR DELETE
    USING (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.sessions TO thuis_app;
