-- Kernel base schema, part 3: spaces, memberships and the access functions
-- every space-scoped policy uses.
--
-- Allowed = admin, or (permission held AND space role high enough):
--   read needs viewer, write needs editor, manage (share, delete) needs owner.
-- Permissions are checked in Rust; the space role is checked in Rust AND here.

------------------------------------------------------------------------------
-- core.spaces: whose data it is. One personal space per person, plus shared
-- spaces such as Home.
------------------------------------------------------------------------------
CREATE TABLE core.spaces (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    kind       text NOT NULL CHECK (kind IN ('personal', 'shared')),
    name       text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 80),
    owner_id   uuid REFERENCES core.users (id) ON DELETE RESTRICT,
    created_by uuid DEFAULT core.current_user_id() REFERENCES core.users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    version    integer NOT NULL DEFAULT 1,
    CONSTRAINT spaces_personal_has_owner CHECK (kind <> 'personal' OR owner_id IS NOT NULL)
);
COMMENT ON COLUMN core.spaces.owner_id IS
    'The person a personal space belongs to. Optional for shared spaces (owners are memberships).';
CREATE UNIQUE INDEX spaces_one_personal_per_owner ON core.spaces (owner_id) WHERE kind = 'personal';
CREATE TRIGGER spaces_touch BEFORE UPDATE ON core.spaces
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();

------------------------------------------------------------------------------
-- core.space_members: who may do what in a space, optionally until a moment.
------------------------------------------------------------------------------
CREATE TABLE core.space_members (
    space_id   uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    user_id    uuid NOT NULL REFERENCES core.users (id) ON DELETE CASCADE,
    role       text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    expires_at timestamptz,
    created_by uuid DEFAULT core.current_user_id() REFERENCES core.users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (space_id, user_id)
);
CREATE INDEX space_members_by_user ON core.space_members (user_id);
CREATE TRIGGER space_members_touch BEFORE UPDATE ON core.space_members
    FOR EACH ROW EXECUTE FUNCTION core.touch();

------------------------------------------------------------------------------
-- Access functions. SECURITY INVOKER on purpose: they read core.space_members
-- through its own policy, which shows each person their own memberships. That
-- is all they need, and it keeps them from becoming a way around RLS.
--
-- RULE: a policy on core.space_members must never call these functions (it
-- would recurse). Owners manage members through kernel code (SystemDb).
------------------------------------------------------------------------------

-- May the current person read (write = false) or change (write = true) rows of
-- this space? The admin always may. Expired memberships grant nothing.
CREATE FUNCTION core.can_access(space uuid, write boolean) RETURNS boolean
LANGUAGE sql STABLE
AS $$
    SELECT core.is_admin()
        OR EXISTS (
            SELECT 1
            FROM core.space_members m
            WHERE m.space_id = can_access.space
              AND m.user_id = core.current_user_id()
              AND (m.expires_at IS NULL OR m.expires_at > now())
              AND (NOT can_access.write OR m.role IN ('editor', 'owner'))
        )
$$;
COMMENT ON FUNCTION core.can_access(uuid, boolean) IS
    'Row-level security backstop: admin, or an unexpired membership (viewer to read, editor/owner to write).';

-- May the current person manage this space (rename, share, delete)? Owner role or admin.
CREATE FUNCTION core.can_manage(space uuid) RETURNS boolean
LANGUAGE sql STABLE
AS $$
    SELECT core.is_admin()
        OR EXISTS (
            SELECT 1
            FROM core.space_members m
            WHERE m.space_id = can_manage.space
              AND m.user_id = core.current_user_id()
              AND (m.expires_at IS NULL OR m.expires_at > now())
              AND m.role = 'owner'
        )
$$;

-- ?scope=mine|shared|all on list endpoints. NULL (no parameter) = mine + shared.
--   mine    the current person's personal space
--   shared  shared spaces they can see (the admin: all shared spaces)
--   all     everything row-level security lets them see (the admin: everyone's)
-- Use as: WHERE core.space_in_scope(t.space_id, $scope)
CREATE FUNCTION core.space_in_scope(space uuid, scope text) RETURNS boolean
LANGUAGE sql STABLE
AS $$
    SELECT CASE coalesce(space_in_scope.scope, 'default')
        WHEN 'all' THEN true
        WHEN 'mine' THEN EXISTS (
            SELECT 1 FROM core.spaces s
            WHERE s.id = space_in_scope.space
              AND s.kind = 'personal'
              AND s.owner_id = core.current_user_id())
        WHEN 'shared' THEN EXISTS (
            SELECT 1 FROM core.spaces s
            WHERE s.id = space_in_scope.space
              AND s.kind = 'shared')
        ELSE EXISTS (
            SELECT 1 FROM core.spaces s
            WHERE s.id = space_in_scope.space
              AND (s.kind = 'shared'
                   OR (s.kind = 'personal' AND s.owner_id = core.current_user_id())))
    END
$$;

------------------------------------------------------------------------------
-- Policies
------------------------------------------------------------------------------
ALTER TABLE core.spaces ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.spaces FORCE ROW LEVEL SECURITY;
CREATE POLICY spaces_read ON core.spaces FOR SELECT
    USING (core.is_system() OR core.can_access(id, false));
-- Personal spaces are created by kernel code (system); shared ones by the admin.
CREATE POLICY spaces_insert ON core.spaces FOR INSERT
    WITH CHECK (core.is_system() OR core.is_admin());
CREATE POLICY spaces_update ON core.spaces FOR UPDATE
    USING (core.is_system() OR core.can_manage(id))
    WITH CHECK (core.is_system() OR core.can_manage(id));
CREATE POLICY spaces_delete ON core.spaces FOR DELETE
    USING (core.is_system() OR core.can_manage(id));
GRANT SELECT, INSERT, UPDATE, DELETE ON core.spaces TO thuis_app;

ALTER TABLE core.space_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.space_members FORCE ROW LEVEL SECURITY;
-- Each person sees their own memberships (what core.can_access needs); the
-- admin and system see all. Listing a space's members for its owners is done
-- by kernel code after a Rust-side owner check.
CREATE POLICY space_members_read ON core.space_members FOR SELECT
    USING (core.is_system() OR core.is_admin() OR user_id = core.current_user_id());
CREATE POLICY space_members_write ON core.space_members FOR ALL
    USING (core.is_system() OR core.is_admin())
    WITH CHECK (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.space_members TO thuis_app;
