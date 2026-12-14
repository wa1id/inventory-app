-- Platform area (1400-1499), part 1: files, entity links, system status.
--
-- What changes:
--   * core.files: file names are bounded, and soft-deleted rows are indexed for
--     the purge;
--   * core.entity_kinds: which table each linkable kind lives in, so links can
--     check that both records exist, are visible and share a space;
--   * core.entity_links: lookups from either end;
--   * core.system_status: when a check was first seen, and the incident that
--     is open for it (one admin notification per incident);
--   * core.audit_log: filtering by person.

------------------------------------------------------------------------------
-- core.files
------------------------------------------------------------------------------
-- The name is metadata only: blobs live at <THUIS_FILES_DIR>/<aa>/<bb>/<sha256>,
-- so a name never becomes a path. thuis_kernel::files sanitises it (no
-- directories, no control characters) before it gets here.
ALTER TABLE core.files ADD CONSTRAINT files_original_name_length
    CHECK (original_name IS NULL OR char_length(original_name) BETWEEN 1 AND 255);

-- The file purge (thuis_kernel::files::gc) hard-deletes rows 30 days after
-- their soft delete.
CREATE INDEX files_deleted ON core.files (deleted_at) WHERE deleted_at IS NOT NULL;

------------------------------------------------------------------------------
-- core.entity_kinds: the table behind each linkable kind ('core.file',
-- 'returns.case'). thuis_kernel::links resolves a record's space through it,
-- as the acting person (row-level security applies), so a link can only join
-- two records that person can see in one space.
--
-- Rows come from migrations only: a module registers its kinds in its own
-- migration (they run as thuis_owner):
--
--   INSERT INTO core.entity_kinds (kind, table_name, read_permission, write_permission)
--   VALUES ('returns.case', 'returns.cases', 'returns.read', 'returns.write');
--
-- The table must have id uuid, space_id uuid and deleted_at timestamptz (the
-- standard columns of every module table).
------------------------------------------------------------------------------
CREATE TABLE core.entity_kinds (
    kind             text PRIMARY KEY CHECK (kind ~ '^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$'),
    table_name       text NOT NULL CHECK (table_name ~ '^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$'),
    read_permission  text CHECK (read_permission ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'),
    write_permission text CHECK (write_permission ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'),
    created_at       timestamptz NOT NULL DEFAULT now()
);
COMMENT ON TABLE core.entity_kinds IS
    'Linkable record kinds and their tables (id, space_id, deleted_at). Written by migrations only.';

ALTER TABLE core.entity_kinds ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.entity_kinds FORCE ROW LEVEL SECURITY;
CREATE POLICY entity_kinds_read ON core.entity_kinds FOR SELECT
    USING (core.is_system() OR core.current_user_id() IS NOT NULL);
-- Migrations run as thuis_owner; FORCE binds the owner too, so it needs its
-- own policy. thuis_app only reads.
CREATE POLICY entity_kinds_migrations ON core.entity_kinds FOR ALL TO thuis_owner
    USING (true)
    WITH CHECK (true);
GRANT SELECT ON core.entity_kinds TO thuis_app;

INSERT INTO core.entity_kinds (kind, table_name) VALUES ('core.file', 'core.files');

------------------------------------------------------------------------------
-- core.entity_links: "everything linked to this record" from either end.
------------------------------------------------------------------------------
CREATE INDEX entity_links_from ON core.entity_links (from_kind, from_id) WHERE deleted_at IS NULL;

------------------------------------------------------------------------------
-- core.system_status: first seen, and the open incident.
------------------------------------------------------------------------------
-- created_at: staleness of a check that never succeeded counts from here.
-- last_error_at: when last_error was seen (it stays after a recovery, so the
-- System page can show what went wrong last).
-- incident_at: when the current incident opened (the admin was told then);
-- NULL when the check is healthy. Cleared, with a recovery notification, when
-- it is healthy again.
ALTER TABLE core.system_status ADD COLUMN created_at timestamptz NOT NULL DEFAULT now();
ALTER TABLE core.system_status ADD COLUMN last_error_at timestamptz;
ALTER TABLE core.system_status ADD COLUMN incident_at timestamptz;
COMMENT ON COLUMN core.system_status.incident_at IS
    'When the open incident started (the admin was notified then); NULL when healthy.';

------------------------------------------------------------------------------
-- core.audit_log: the console filters by person.
------------------------------------------------------------------------------
CREATE INDEX audit_log_actor ON core.audit_log (actor_id, at DESC);
