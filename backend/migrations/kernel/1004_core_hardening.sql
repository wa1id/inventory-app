-- Kernel base schema, part 5: hardening after the security review.
--
-- 1000-1003 are applied in dev and test databases, so changes to them are made
-- here (CONVENTIONS.md, "Never edit a migration that has been applied").
--
-- What changes:
--   * authorship columns (created_by, actor_id, updated_by) can no longer be
--     claimed for someone else;
--   * core.jobs, core.events and core.audit_log inserts are pinned to the
--     acting person and to spaces they may use;
--   * people cannot un-revoke, re-key, re-kind or extend their own sessions;
--   * space owners cannot change a space's kind, owner or authorship, cannot
--     restore a deleted space and cannot hard-delete a space;
--   * a soft-deleted space grants nothing (core.can_access / can_manage);
--   * unique keys of entity links and jobs are per space, and core.files has a
--     (space_id, id) key for same-space composite foreign keys;
--   * agent sessions carry explicit scopes;
--   * the system identity scheduled work acts as (core.users.kind = 'system').

------------------------------------------------------------------------------
-- Authorship stamps
------------------------------------------------------------------------------

-- created_by is whoever is acting. When a person acts (ScopedDb: a user id,
-- not system), an INSERT always gets their own id whatever the statement
-- said, unless they are the admin (imports, work done for someone); an UPDATE
-- never changes it. Kernel code (system) may set it. Every space-scoped table
-- with created_by uses this (see CONVENTIONS.md, "Every table: the checklist").
CREATE FUNCTION core.stamp_created_by() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF core.is_system() OR core.current_user_id() IS NULL THEN
        RETURN NEW;
    END IF;
    IF TG_OP = 'INSERT' THEN
        IF NOT core.is_admin() THEN
            NEW.created_by := core.current_user_id();
        END IF;
    ELSE
        NEW.created_by := OLD.created_by;
    END IF;
    RETURN NEW;
END
$$;
COMMENT ON FUNCTION core.stamp_created_by() IS
    'BEFORE INSERT OR UPDATE trigger: created_by is the acting person (the admin and system may set it on insert); immutable on update.';

-- updated_by is whoever is acting, when a person acts.
CREATE FUNCTION core.stamp_updated_by() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF NOT core.is_system() AND core.current_user_id() IS NOT NULL THEN
        NEW.updated_by := core.current_user_id();
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER files_created_by BEFORE INSERT OR UPDATE ON core.files
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();
CREATE TRIGGER entity_links_created_by BEFORE INSERT OR UPDATE ON core.entity_links
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();
CREATE TRIGGER settings_updated_by BEFORE INSERT OR UPDATE ON core.settings
    FOR EACH ROW EXECUTE FUNCTION core.stamp_updated_by();

------------------------------------------------------------------------------
-- core.users: kind, and the system identity
------------------------------------------------------------------------------

-- Scheduled and system jobs have no person behind them. They act as this
-- identity, with admin context, so created_by and audit actor_id stay real
-- foreign keys (thuis_kernel::acting). It can never sign in: it stays
-- disabled, is never admin in this table, and has no OIDC subject.
ALTER TABLE core.users
    ADD COLUMN kind text NOT NULL DEFAULT 'person' CHECK (kind IN ('person', 'system'));
ALTER TABLE core.users
    ADD CONSTRAINT users_system_cannot_sign_in
    CHECK (kind = 'person' OR (status = 'disabled' AND NOT is_admin AND oidc_sub IS NULL));
COMMENT ON COLUMN core.users.kind IS
    'person, or system: the identity scheduled work acts as (thuis_kernel::acting::SYSTEM_USER_ID). Hide system users from people lists.';

-- core.users is FORCE row-level security; the migration acts as system for
-- this one insert (transaction-local, like SystemDb).
SELECT set_config('app.system', 'on', true);
INSERT INTO core.users (id, display_name, kind, status, is_admin, locale)
VALUES ('00000000-0000-0000-0000-000000000001', 'Thuis', 'system', 'disabled', false, 'nl');
SELECT set_config('app.system', 'off', true);

------------------------------------------------------------------------------
-- core.sessions: agent scopes, and columns a person may not change
------------------------------------------------------------------------------

ALTER TABLE core.sessions ADD COLUMN scopes text[] NOT NULL DEFAULT '{}';
ALTER TABLE core.sessions
    ADD CONSTRAINT sessions_scopes_only_for_agents CHECK (kind = 'agent' OR scopes = '{}');
COMMENT ON COLUMN core.sessions.scopes IS
    'Agent sessions only: the permissions this credential may use (printing.agent, system.backup_report). '
    'An agent is never admin and never holds more than these, nor more than its user.';

-- A person may rename their sessions, set the push token and revoke them.
-- Who a session belongs to, its kind, token, scopes and expiry are kernel
-- business (system context). A revoked session stays revoked for everyone.
CREATE FUNCTION core.sessions_guard() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS DISTINCT FROM OLD.revoked_at THEN
        RAISE EXCEPTION 'a revoked session stays revoked'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NOT core.is_system()
       AND (NEW.id, NEW.user_id, NEW.kind, NEW.token_hash, NEW.scopes, NEW.expires_at, NEW.created_at)
           IS DISTINCT FROM
           (OLD.id, OLD.user_id, OLD.kind, OLD.token_hash, OLD.scopes, OLD.expires_at, OLD.created_at)
    THEN
        RAISE EXCEPTION 'only the kernel may change a session''s owner, kind, token, scopes or expiry'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER sessions_guard BEFORE UPDATE ON core.sessions
    FOR EACH ROW EXECUTE FUNCTION core.sessions_guard();

------------------------------------------------------------------------------
-- core.spaces: soft-deleted spaces grant nothing; owners manage names only
------------------------------------------------------------------------------

-- spaces_read no longer calls core.can_access, so can_access may read
-- core.spaces (to honour deleted_at) without recursing. Members still see a
-- deleted space's row; what it grants is decided by can_access.
DROP POLICY spaces_read ON core.spaces;
CREATE POLICY spaces_read ON core.spaces FOR SELECT
    USING (core.is_system() OR core.is_admin() OR EXISTS (
        SELECT 1
        FROM core.space_members m
        WHERE m.space_id = spaces.id
          AND m.user_id = core.current_user_id()
          AND (m.expires_at IS NULL OR m.expires_at > now())));

-- Hard deletes cascade into every module table: system (purge) and admin only.
-- Owners delete by setting deleted_at.
DROP POLICY spaces_delete ON core.spaces;
CREATE POLICY spaces_delete ON core.spaces FOR DELETE
    USING (core.is_system() OR core.is_admin());

CREATE OR REPLACE FUNCTION core.can_access(space uuid, write boolean) RETURNS boolean
LANGUAGE sql STABLE
AS $$
    SELECT core.is_admin()
        OR EXISTS (
            SELECT 1
            FROM core.space_members m
            JOIN core.spaces s ON s.id = m.space_id
            WHERE m.space_id = can_access.space
              AND m.user_id = core.current_user_id()
              AND (m.expires_at IS NULL OR m.expires_at > now())
              AND s.deleted_at IS NULL
              AND (NOT can_access.write OR m.role IN ('editor', 'owner'))
        )
$$;
COMMENT ON FUNCTION core.can_access(uuid, boolean) IS
    'Row-level security backstop: admin, or an unexpired membership of a space that is not deleted '
    '(viewer to read, editor/owner to write).';

CREATE OR REPLACE FUNCTION core.can_manage(space uuid) RETURNS boolean
LANGUAGE sql STABLE
AS $$
    SELECT core.is_admin()
        OR EXISTS (
            SELECT 1
            FROM core.space_members m
            JOIN core.spaces s ON s.id = m.space_id
            WHERE m.space_id = can_manage.space
              AND m.user_id = core.current_user_id()
              AND (m.expires_at IS NULL OR m.expires_at > now())
              AND s.deleted_at IS NULL
              AND m.role = 'owner'
        )
$$;

-- Owners may rename a space and soft-delete it. Kind, owner and authorship
-- change only through the admin or kernel code; restoring a deleted space is
-- the admin's.
CREATE FUNCTION core.spaces_guard() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF core.is_system() OR core.is_admin() THEN
        RETURN NEW;
    END IF;
    IF (NEW.id, NEW.kind, NEW.owner_id, NEW.created_by, NEW.created_at)
       IS DISTINCT FROM (OLD.id, OLD.kind, OLD.owner_id, OLD.created_by, OLD.created_at)
    THEN
        RAISE EXCEPTION 'only the admin can change a space''s kind, owner or author'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS DISTINCT FROM OLD.deleted_at THEN
        RAISE EXCEPTION 'only the admin can restore a deleted space'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER spaces_guard BEFORE UPDATE ON core.spaces
    FOR EACH ROW EXECUTE FUNCTION core.spaces_guard();

------------------------------------------------------------------------------
-- core.entity_links and core.files: per-space keys
------------------------------------------------------------------------------

-- Per space: the same link in another space neither collides with nor reveals
-- this one.
DROP INDEX core.entity_links_unique;
CREATE UNIQUE INDEX entity_links_unique
    ON core.entity_links (space_id, from_kind, from_id, to_kind, to_id, relation)
    WHERE deleted_at IS NULL;

-- Target of same-space composite foreign keys from module tables:
--   FOREIGN KEY (space_id, file_id) REFERENCES core.files (space_id, id)
-- A row can then only point at a file of its own space, and a failed check
-- says nothing about other spaces.
ALTER TABLE core.files ADD CONSTRAINT files_space_id_id_key UNIQUE (space_id, id);

------------------------------------------------------------------------------
-- core.audit_log: people record their own actions, in spaces they can see
------------------------------------------------------------------------------
ALTER TABLE core.audit_log ALTER COLUMN actor_id SET DEFAULT core.current_user_id();
DROP POLICY audit_log_insert ON core.audit_log;
CREATE POLICY audit_log_insert ON core.audit_log FOR INSERT
    WITH CHECK (core.is_system() OR (
        core.current_user_id() IS NOT NULL
        AND actor_id = core.current_user_id()
        AND (NOT via_admin OR core.is_admin())
        AND (space_id IS NULL OR core.can_access(space_id, false))));

------------------------------------------------------------------------------
-- core.events: emitted by someone with write access, as themselves
------------------------------------------------------------------------------
ALTER TABLE core.events ALTER COLUMN actor_id SET DEFAULT core.current_user_id();
DROP POLICY events_insert ON core.events;
CREATE POLICY events_insert ON core.events FOR INSERT
    WITH CHECK (core.is_system() OR (
        core.current_user_id() IS NOT NULL
        AND actor_id = core.current_user_id()
        AND dispatched_at IS NULL
        AND CASE WHEN space_id IS NULL THEN core.is_admin()
                 ELSE core.can_access(space_id, true) END));

------------------------------------------------------------------------------
-- core.jobs: enqueued as yourself, fresh, into a space you may write
------------------------------------------------------------------------------

-- Dedupe per space, so nobody can squat another space's key. Jobs without a
-- space share one namespace; only system and admin may give those a key.
DROP INDEX core.jobs_unique_live;
CREATE UNIQUE INDEX jobs_unique_live ON core.jobs (space_id, unique_key) NULLS NOT DISTINCT
    WHERE unique_key IS NOT NULL AND status IN ('queued', 'running');

-- The runner acts as created_by (re-checked when the job runs, see
-- thuis_kernel::acting), so a person can only queue work as themselves.
DROP POLICY jobs_insert ON core.jobs;
CREATE POLICY jobs_insert ON core.jobs FOR INSERT
    WITH CHECK (core.is_system() OR (
        core.current_user_id() IS NOT NULL
        AND created_by = core.current_user_id()
        AND status = 'queued'
        AND attempts = 0
        AND locked_until IS NULL
        AND locked_by IS NULL
        AND last_error IS NULL
        AND finished_at IS NULL
        AND CASE WHEN space_id IS NULL THEN unique_key IS NULL OR core.is_admin()
                 ELSE core.can_access(space_id, true) END));
