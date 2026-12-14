-- Kernel base schema, part 4: the platform services every module uses.
--
-- Space-scoped tables (entity_links, files) follow the module pattern exactly:
-- standard columns, ENABLE + FORCE RLS, a read policy (viewer) and a write
-- policy (editor) on core.can_access. app.system is NOT honoured there.
--
-- Kernel-only tables (audit_log, events, jobs, notifications, system_status,
-- settings) get explicit per-command policies and honour app.system.
--
-- Areas that own these tables (see CONVENTIONS.md, AREA MAP) change them with
-- new migrations in their own version range, never by editing this file.

------------------------------------------------------------------------------
-- core.entity_links: joins any two records with a relation (a return to its
-- label file, an item to its receipt). New modules link without new tables.
-- Kinds are '<module>.<entity>': 'core.file', 'inventory.item', 'returns.case'.
------------------------------------------------------------------------------
CREATE TABLE core.entity_links (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id   uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    from_kind  text NOT NULL CHECK (from_kind ~ '^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$'),
    from_id    uuid NOT NULL,
    to_kind    text NOT NULL CHECK (to_kind ~ '^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$'),
    to_id      uuid NOT NULL,
    relation   text NOT NULL CHECK (relation ~ '^[a-z][a-z0-9_]*$'),
    created_by uuid DEFAULT core.current_user_id() REFERENCES core.users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    version    integer NOT NULL DEFAULT 1
);
CREATE UNIQUE INDEX entity_links_unique
    ON core.entity_links (from_kind, from_id, to_kind, to_id, relation) WHERE deleted_at IS NULL;
CREATE INDEX entity_links_to ON core.entity_links (to_kind, to_id) WHERE deleted_at IS NULL;
CREATE INDEX entity_links_by_space ON core.entity_links (space_id);
CREATE TRIGGER entity_links_touch BEFORE UPDATE ON core.entity_links
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();

ALTER TABLE core.entity_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.entity_links FORCE ROW LEVEL SECURITY;
CREATE POLICY entity_links_read ON core.entity_links FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY entity_links_write ON core.entity_links FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON core.entity_links TO thuis_app;

------------------------------------------------------------------------------
-- core.files: metadata of content-addressed blobs on disk (THUIS_FILES_DIR).
-- The blob path derives from sha256; the row says whose it is.
------------------------------------------------------------------------------
CREATE TABLE core.files (
    id            uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id      uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    sha256        bytea NOT NULL CHECK (octet_length(sha256) = 32),
    mime          text NOT NULL,
    bytes         bigint NOT NULL CHECK (bytes >= 0),
    width         integer CHECK (width > 0),
    height        integer CHECK (height > 0),
    original_name text,
    created_by    uuid DEFAULT core.current_user_id() REFERENCES core.users (id) ON DELETE SET NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    deleted_at    timestamptz,
    version       integer NOT NULL DEFAULT 1
);
CREATE INDEX files_by_space ON core.files (space_id, created_at);
CREATE INDEX files_by_sha256 ON core.files (sha256);
CREATE TRIGGER files_touch BEFORE UPDATE ON core.files
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();

ALTER TABLE core.files ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.files FORCE ROW LEVEL SECURITY;
CREATE POLICY files_read ON core.files FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY files_write ON core.files FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON core.files TO thuis_app;

------------------------------------------------------------------------------
-- core.audit_log: who changed what. Append-only for thuis_app (no UPDATE or
-- DELETE grant). Written in the same transaction as the change.
-- Members cannot read it; the admin can.
------------------------------------------------------------------------------
CREATE TABLE core.audit_log (
    id        uuid PRIMARY KEY DEFAULT uuidv7(),
    at        timestamptz NOT NULL DEFAULT now(),
    actor_id  uuid REFERENCES core.users (id) ON DELETE SET NULL,
    action    text NOT NULL CHECK (action ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'),
    space_id  uuid REFERENCES core.spaces (id) ON DELETE SET NULL,
    entity    text,
    entity_id uuid,
    via_admin boolean NOT NULL DEFAULT false,
    details   jsonb NOT NULL DEFAULT '{}'
);
COMMENT ON COLUMN core.audit_log.via_admin IS
    'True when the change was only allowed because the actor is the admin.';
CREATE INDEX audit_log_at ON core.audit_log (at DESC);
CREATE INDEX audit_log_entity ON core.audit_log (entity, entity_id);
CREATE INDEX audit_log_space ON core.audit_log (space_id, at DESC);

ALTER TABLE core.audit_log ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.audit_log FORCE ROW LEVEL SECURITY;
CREATE POLICY audit_log_read ON core.audit_log FOR SELECT
    USING (core.is_system() OR core.is_admin());
-- Anyone acting records their own actions. (No RETURNING on this insert for
-- non-admins: the read policy would reject it.)
CREATE POLICY audit_log_insert ON core.audit_log FOR INSERT
    WITH CHECK (core.is_system() OR core.is_admin() OR actor_id = core.current_user_id());
GRANT SELECT, INSERT ON core.audit_log TO thuis_app;

------------------------------------------------------------------------------
-- core.events: transactional outbox. Written with the change, dispatched
-- after commit to subscribers, SSE and push.
------------------------------------------------------------------------------
CREATE TABLE core.events (
    id            uuid PRIMARY KEY DEFAULT uuidv7(),
    at            timestamptz NOT NULL DEFAULT now(),
    type          text NOT NULL CHECK (type ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'),
    space_id      uuid REFERENCES core.spaces (id) ON DELETE CASCADE,
    entity        text,
    entity_id     uuid,
    actor_id      uuid REFERENCES core.users (id) ON DELETE SET NULL,
    payload       jsonb NOT NULL DEFAULT '{}',
    dispatched_at timestamptz
);
CREATE INDEX events_undispatched ON core.events (at) WHERE dispatched_at IS NULL;
CREATE INDEX events_by_space ON core.events (space_id, at);

ALTER TABLE core.events ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.events FORCE ROW LEVEL SECURITY;
CREATE POLICY events_read ON core.events FOR SELECT
    USING (core.is_system() OR core.is_admin()
           OR (space_id IS NOT NULL AND core.can_access(space_id, false)));
CREATE POLICY events_insert ON core.events FOR INSERT
    WITH CHECK (core.is_system() OR core.is_admin()
                OR (core.current_user_id() IS NOT NULL
                    AND (space_id IS NULL OR core.can_access(space_id, false))));
CREATE POLICY events_update ON core.events FOR UPDATE
    USING (core.is_system())
    WITH CHECK (core.is_system());
CREATE POLICY events_delete ON core.events FOR DELETE
    USING (core.is_system());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.events TO thuis_app;

------------------------------------------------------------------------------
-- core.jobs: background work, claimed with FOR UPDATE SKIP LOCKED.
------------------------------------------------------------------------------
CREATE TABLE core.jobs (
    id           uuid PRIMARY KEY DEFAULT uuidv7(),
    kind         text NOT NULL CHECK (kind ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'),
    payload      jsonb NOT NULL DEFAULT '{}',
    status       text NOT NULL DEFAULT 'queued'
                 CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    run_at       timestamptz NOT NULL DEFAULT now(),
    attempts     integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    max_attempts integer NOT NULL DEFAULT 5 CHECK (max_attempts > 0),
    locked_until timestamptz,
    locked_by    text,
    unique_key   text,
    last_error   text,
    space_id     uuid REFERENCES core.spaces (id) ON DELETE CASCADE,
    created_by   uuid DEFAULT core.current_user_id() REFERENCES core.users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    finished_at  timestamptz
);
-- Dedupe: one live job per unique_key.
CREATE UNIQUE INDEX jobs_unique_live ON core.jobs (unique_key)
    WHERE unique_key IS NOT NULL AND status IN ('queued', 'running');
CREATE INDEX jobs_due ON core.jobs (run_at) WHERE status = 'queued';
CREATE TRIGGER jobs_touch BEFORE UPDATE ON core.jobs
    FOR EACH ROW EXECUTE FUNCTION core.touch();

ALTER TABLE core.jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.jobs FORCE ROW LEVEL SECURITY;
CREATE POLICY jobs_read ON core.jobs FOR SELECT
    USING (core.is_system() OR core.is_admin());
-- Anyone acting may enqueue (from inside their own transaction). Generate the
-- id in Rust instead of using RETURNING: the read policy hides the row.
CREATE POLICY jobs_insert ON core.jobs FOR INSERT
    WITH CHECK (core.is_system() OR core.current_user_id() IS NOT NULL);
CREATE POLICY jobs_update ON core.jobs FOR UPDATE
    USING (core.is_system())
    WITH CHECK (core.is_system());
CREATE POLICY jobs_delete ON core.jobs FOR DELETE
    USING (core.is_system());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.jobs TO thuis_app;

------------------------------------------------------------------------------
-- core.notifications: what a person is told (in-app list + Apple push).
------------------------------------------------------------------------------
CREATE TABLE core.notifications (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    user_id    uuid NOT NULL REFERENCES core.users (id) ON DELETE CASCADE,
    space_id   uuid REFERENCES core.spaces (id) ON DELETE CASCADE,
    kind       text NOT NULL CHECK (kind ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'),
    title      text NOT NULL,
    body       text NOT NULL DEFAULT '',
    data       jsonb NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now(),
    read_at    timestamptz,
    pushed_at  timestamptz
);
CREATE INDEX notifications_by_user ON core.notifications (user_id, created_at DESC);

ALTER TABLE core.notifications ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.notifications FORCE ROW LEVEL SECURITY;
CREATE POLICY notifications_read ON core.notifications FOR SELECT
    USING (core.is_system() OR core.is_admin() OR user_id = core.current_user_id());
-- People mark their own notifications read.
CREATE POLICY notifications_update ON core.notifications FOR UPDATE
    USING (core.is_system() OR user_id = core.current_user_id())
    WITH CHECK (core.is_system() OR user_id = core.current_user_id());
CREATE POLICY notifications_insert ON core.notifications FOR INSERT
    WITH CHECK (core.is_system() OR core.is_admin());
CREATE POLICY notifications_delete ON core.notifications FOR DELETE
    USING (core.is_system() OR core.is_admin() OR user_id = core.current_user_id());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.notifications TO thuis_app;

------------------------------------------------------------------------------
-- core.system_status: one row per health check (backup.dump, backup.offsite,
-- backup.restore_test, ...). `check_name` because CHECK is a reserved word.
------------------------------------------------------------------------------
CREATE TABLE core.system_status (
    check_name  text PRIMARY KEY CHECK (check_name ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$'),
    status      text NOT NULL DEFAULT 'unknown' CHECK (status IN ('ok', 'warning', 'failed', 'unknown')),
    last_run_at timestamptz,
    last_ok_at  timestamptz,
    last_error  text,
    details     jsonb NOT NULL DEFAULT '{}',
    updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE TRIGGER system_status_touch BEFORE UPDATE ON core.system_status
    FOR EACH ROW EXECUTE FUNCTION core.touch();

ALTER TABLE core.system_status ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.system_status FORCE ROW LEVEL SECURITY;
CREATE POLICY system_status_read ON core.system_status FOR SELECT
    USING (core.is_system() OR core.is_admin());
CREATE POLICY system_status_write ON core.system_status FOR ALL
    USING (core.is_system() OR core.is_admin())
    WITH CHECK (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE, DELETE ON core.system_status TO thuis_app;

------------------------------------------------------------------------------
-- core.settings: key/value settings for the household (no space, no user),
-- for one space, or for one person.
------------------------------------------------------------------------------
CREATE TABLE core.settings (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    key        text NOT NULL CHECK (key ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'),
    space_id   uuid REFERENCES core.spaces (id) ON DELETE CASCADE,
    user_id    uuid REFERENCES core.users (id) ON DELETE CASCADE,
    value      jsonb NOT NULL,
    updated_by uuid DEFAULT core.current_user_id() REFERENCES core.users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    version    integer NOT NULL DEFAULT 1,
    CONSTRAINT settings_one_scope CHECK (space_id IS NULL OR user_id IS NULL),
    CONSTRAINT settings_unique UNIQUE NULLS NOT DISTINCT (key, space_id, user_id)
);
CREATE TRIGGER settings_touch BEFORE UPDATE ON core.settings
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();

ALTER TABLE core.settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE core.settings FORCE ROW LEVEL SECURITY;
CREATE POLICY settings_read ON core.settings FOR SELECT
    USING (core.is_system() OR core.is_admin()
           OR (space_id IS NULL AND user_id IS NULL AND core.current_user_id() IS NOT NULL)
           OR (space_id IS NOT NULL AND core.can_access(space_id, false))
           OR (user_id IS NOT NULL AND user_id = core.current_user_id()));
CREATE POLICY settings_write ON core.settings FOR ALL
    USING (core.is_system() OR core.is_admin()
           OR (space_id IS NOT NULL AND core.can_manage(space_id))
           OR (user_id IS NOT NULL AND user_id = core.current_user_id()))
    WITH CHECK (core.is_system() OR core.is_admin()
           OR (space_id IS NOT NULL AND core.can_manage(space_id))
           OR (user_id IS NOT NULL AND user_id = core.current_user_id()));
GRANT SELECT, INSERT, UPDATE, DELETE ON core.settings TO thuis_app;
