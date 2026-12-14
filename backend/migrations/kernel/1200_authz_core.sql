-- Authz, part 1: permission retirement, effective permissions, versioned
-- memberships, the last-admin guard and the seeded presets.
--
-- Range 1200-1299 (authz). Runs as thuis_owner.
--
-- What changes:
--   * core.permissions gets retired_at: the start hook marks keys that no
--     module or kernel area declares any more as retired instead of deleting
--     them, so grants (core.user_permissions, ON DELETE CASCADE) survive a
--     module being switched off and come back when it is switched on again;
--   * core.effective_permissions(person): preset plus extra grants, limited
--     to registered, unretired keys (a preset may name keys of a module that
--     is not registered; those are ignored until the module appears);
--   * core.space_members gets a version column (If-Match on role and expiry
--     changes), bumped by core.touch_versioned();
--   * an admin acting through the API cannot take away the last active
--     household admin (demote, disable or delete). Kernel code (system) and
--     maintenance without a session context are not affected; the API's own
--     check holds a row lock so two admins cannot demote each other at once;
--   * the presets of the sample household: Partner, Kid, House-sitter.

------------------------------------------------------------------------------
-- core.permissions: retired keys
------------------------------------------------------------------------------
ALTER TABLE core.permissions ADD COLUMN retired_at timestamptz;
COMMENT ON COLUMN core.permissions.retired_at IS
    'Set by the start-up sync when no module or kernel area declares the key any more. '
    'Grants are kept; retired keys grant nothing until they are declared again.';

------------------------------------------------------------------------------
-- core.effective_permissions: what a person holds (not expanded for the admin)
--
-- SECURITY INVOKER like every function here: a member calling it for
-- someone else sees only that person's preset (core.user_permissions shows
-- people their own rows). Kernel code calls it as system or admin.
------------------------------------------------------------------------------
CREATE FUNCTION core.effective_permissions(person uuid) RETURNS text[]
LANGUAGE sql STABLE
AS $$
    SELECT coalesce(array_agg(p.key ORDER BY p.key), '{}')
    FROM core.permissions p
    WHERE p.retired_at IS NULL
      AND (EXISTS (
               SELECT 1
               FROM core.users u
               JOIN core.presets pr ON pr.id = u.preset_id
               WHERE u.id = effective_permissions.person
                 AND p.key = ANY (pr.permissions))
           OR EXISTS (
               SELECT 1
               FROM core.user_permissions up
               WHERE up.user_id = effective_permissions.person
                 AND up.permission = p.key))
$$;
COMMENT ON FUNCTION core.effective_permissions(uuid) IS
    'Registered, unretired permission keys a person holds through their preset or extra grants. '
    'The admin passes every check regardless; this list is not expanded for them.';

------------------------------------------------------------------------------
-- core.space_members: version for If-Match
------------------------------------------------------------------------------
ALTER TABLE core.space_members ADD COLUMN version integer NOT NULL DEFAULT 1;
DROP TRIGGER space_members_touch ON core.space_members;
CREATE TRIGGER space_members_touch BEFORE UPDATE ON core.space_members
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();

------------------------------------------------------------------------------
-- core.users: never remove the last active admin
------------------------------------------------------------------------------
CREATE FUNCTION core.users_keep_an_admin() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    -- Kernel code and maintenance without a person are trusted; the API acts
    -- as a person (the admin) and is checked.
    IF core.is_system() OR core.current_user_id() IS NULL THEN
        RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
    END IF;
    IF OLD.kind = 'person' AND OLD.is_admin AND OLD.status = 'active'
       AND (TG_OP = 'DELETE'
            OR NOT (NEW.kind = 'person' AND NEW.is_admin AND NEW.status = 'active'))
       AND NOT EXISTS (
           SELECT 1
           FROM core.users u
           WHERE u.id <> OLD.id
             AND u.kind = 'person'
             AND u.is_admin
             AND u.status = 'active')
    THEN
        RAISE EXCEPTION 'the household needs at least one active admin'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END
$$;
COMMENT ON FUNCTION core.users_keep_an_admin() IS
    'BEFORE UPDATE OR DELETE on core.users: a person (the admin, through the API) cannot demote, '
    'disable or delete the last active admin. Backstop for the locked check in thuis_kernel::authz::people.';
CREATE TRIGGER users_keep_an_admin BEFORE UPDATE OR DELETE ON core.users
    FOR EACH ROW EXECUTE FUNCTION core.users_keep_an_admin();

------------------------------------------------------------------------------
-- Presets of the sample household (architecture: "Who sees what").
-- Keys of modules that are not registered yet are stored as they are and
-- ignored until the module declares them (core.effective_permissions). The
-- admin edits these in the console (PUT /api/v1/presets/{id}).
------------------------------------------------------------------------------
-- core.presets is FORCE row-level security; act as system for these inserts
-- (transaction-local, like SystemDb), as 1004 does for the system identity.
SELECT set_config('app.system', 'on', true);
INSERT INTO core.presets (name, description, permissions) VALUES
    ('Partner', 'Inventory, returns and printing labels',
     ARRAY['inventory.read', 'inventory.write',
           'returns.read', 'returns.write', 'returns.print',
           'printing.print']),
    ('Kid', 'Inventory',
     ARRAY['inventory.read', 'inventory.write']),
    ('House-sitter', 'Looking at the inventory',
     ARRAY['inventory.read'])
ON CONFLICT (name) DO NOTHING;
SELECT set_config('app.system', 'off', true);
