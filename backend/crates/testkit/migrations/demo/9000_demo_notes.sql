-- Demo module schema (tests only): the pattern every module table follows.
-- Copy this when creating modules/<key>/migrations/<range start>_<name>.sql.
-- Test-only: applied to throwaway test databases, never to dev or production.

CREATE SCHEMA demo;
GRANT USAGE ON SCHEMA demo TO thuis_app;

CREATE TABLE demo.notes (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id   uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    body       text NOT NULL CHECK (length(body) <= 2000),
    -- A reference to a space-scoped row is a same-space composite key, so a
    -- note can only point at a file of its own space and a failed check says
    -- nothing about other spaces. SET NULL (file_id) keeps space_id.
    file_id    uuid,
    created_by uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    version    integer NOT NULL DEFAULT 1,
    -- Target for other tables' same-space composite foreign keys.
    UNIQUE (space_id, id),
    FOREIGN KEY (space_id, file_id) REFERENCES core.files (space_id, id) ON DELETE SET NULL (file_id)
);
CREATE INDEX notes_by_space ON demo.notes (space_id, created_at);
CREATE TRIGGER notes_touch BEFORE UPDATE ON demo.notes
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
-- created_by is the acting person; nobody can claim someone else's note.
CREATE TRIGGER notes_created_by BEFORE INSERT OR UPDATE ON demo.notes
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE demo.notes ENABLE ROW LEVEL SECURITY;
ALTER TABLE demo.notes FORCE ROW LEVEL SECURITY;
CREATE POLICY notes_read ON demo.notes FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY notes_write ON demo.notes FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON demo.notes TO thuis_app;
