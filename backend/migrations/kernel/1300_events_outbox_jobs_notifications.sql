-- Events area (1300-1399): outbox delivery, the job queue, notifications.
--
-- What changes:
--   * core.events gets a recipient (an event for one person, such as
--     "notification.created"), a payload size limit, and a NOTIFY wake-up for
--     the dispatcher. Read and insert policies learn about recipients;
--   * core.jobs gets cancellation, a start time and schedule occurrences that
--     can never be queued twice. Members see the jobs of spaces they can read
--     and may cancel those of spaces they may write; nothing else. A NOTIFY
--     wakes the workers;
--   * core.notifications gets localisation arguments, push bookkeeping and size
--     limits. People may only mark their own notifications read. A trigger
--     announces every new notification to its recipient (an outbox event for
--     open screens) and wakes the push worker, whoever inserted it.
--
-- Wake-up channels (payloads are empty; the rows are the truth):
--   thuis_events         a row was inserted into core.events
--   thuis_jobs           a job became queued
--   thuis_notifications  a notification was inserted
--   thuis_sse            (sent by the dispatcher) ids of events just dispatched

------------------------------------------------------------------------------
-- core.events
------------------------------------------------------------------------------

ALTER TABLE core.events
    ADD COLUMN recipient_id uuid REFERENCES core.users (id) ON DELETE CASCADE;
COMMENT ON COLUMN core.events.recipient_id IS
    'Set for an event meant for one person (notification.created): only they receive it, '
    'whatever its space. NULL: everyone who can read the space; without a space, the admin only.';
ALTER TABLE core.events
    ADD CONSTRAINT events_payload_small CHECK (octet_length(payload::text) <= 8192);
CREATE INDEX events_by_recipient ON core.events (recipient_id, id) WHERE recipient_id IS NOT NULL;
CREATE INDEX events_dispatched_at ON core.events (dispatched_at) WHERE dispatched_at IS NOT NULL;

-- Visibility, mirrored exactly by the SSE filter (thuis_kernel::events::hub):
--   an event for one person: that person only;
--   otherwise: the admin, or whoever can read its space. Without a space and
--   without a recipient, only the admin.
DROP POLICY events_read ON core.events;
CREATE POLICY events_read ON core.events FOR SELECT
    USING (core.is_system() OR CASE
        WHEN recipient_id IS NOT NULL THEN recipient_id = core.current_user_id()
        ELSE core.is_admin() OR (space_id IS NOT NULL AND core.can_access(space_id, false))
    END);

-- As before (yourself, undispatched, write access to the space), plus: an
-- event for one person is addressed by the admin or to yourself, and you may
-- announce something to yourself without a space (notification.read).
DROP POLICY events_insert ON core.events;
CREATE POLICY events_insert ON core.events FOR INSERT
    WITH CHECK (core.is_system() OR (
        core.current_user_id() IS NOT NULL
        AND actor_id = core.current_user_id()
        AND dispatched_at IS NULL
        AND (recipient_id IS NULL OR recipient_id = core.current_user_id() OR core.is_admin())
        AND CASE WHEN space_id IS NULL
                 THEN core.is_admin() OR recipient_id = core.current_user_id()
                 ELSE core.can_access(space_id, true) END));

CREATE FUNCTION core.events_wake() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    PERFORM pg_notify('thuis_events', '');
    RETURN NULL;
END
$$;
COMMENT ON FUNCTION core.events_wake() IS
    'Wakes the outbox dispatcher (LISTEN thuis_events) when the inserting transaction commits.';
CREATE TRIGGER events_wake AFTER INSERT ON core.events
    FOR EACH STATEMENT EXECUTE FUNCTION core.events_wake();

------------------------------------------------------------------------------
-- core.jobs
------------------------------------------------------------------------------

ALTER TABLE core.jobs
    ADD COLUMN started_at timestamptz,
    ADD COLUMN cancel_requested_at timestamptz,
    ADD COLUMN schedule text CHECK (schedule ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'),
    ADD COLUMN scheduled_for timestamptz,
    ADD CONSTRAINT jobs_schedule_pair CHECK ((schedule IS NULL) = (scheduled_for IS NULL)),
    ADD CONSTRAINT jobs_payload_small CHECK (octet_length(payload::text) <= 65536);
COMMENT ON COLUMN core.jobs.schedule IS
    'The recurring schedule (job kind) this occurrence belongs to; scheduled_for is the occurrence.';
COMMENT ON COLUMN core.jobs.cancel_requested_at IS
    'Set to ask a running job to stop; the worker records it as cancelled.';

-- One row per schedule occurrence, whatever its status: several API processes
-- materialising the same 09:00 never run it twice.
CREATE UNIQUE INDEX jobs_schedule_once ON core.jobs (schedule, scheduled_for)
    WHERE schedule IS NOT NULL;
CREATE INDEX jobs_leases ON core.jobs (locked_until) WHERE status = 'running';
CREATE INDEX jobs_by_status ON core.jobs (status, id);
CREATE INDEX jobs_finished ON core.jobs (finished_at) WHERE finished_at IS NOT NULL;

-- Members see the jobs of spaces they can read (space data like any other);
-- jobs without a space stay admin/system only.
DROP POLICY jobs_read ON core.jobs;
CREATE POLICY jobs_read ON core.jobs FOR SELECT
    USING (core.is_system() OR core.is_admin()
           OR (space_id IS NOT NULL AND core.can_access(space_id, false)));

-- As in 1004, plus the new kernel-only columns.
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
        AND started_at IS NULL
        AND cancel_requested_at IS NULL
        AND schedule IS NULL
        AND scheduled_for IS NULL
        AND CASE WHEN space_id IS NULL THEN unique_key IS NULL OR core.is_admin()
                 ELSE core.can_access(space_id, true) END));

-- People who may write a space may cancel its jobs (jobs_guard limits what
-- such an update may change).
CREATE POLICY jobs_cancel ON core.jobs FOR UPDATE
    USING (space_id IS NOT NULL AND core.can_access(space_id, true)
           AND status IN ('queued', 'running'))
    WITH CHECK (space_id IS NOT NULL AND core.can_access(space_id, true)
                AND status IN ('cancelled', 'running'));

CREATE FUNCTION core.jobs_guard() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF core.is_system() THEN
        RETURN NEW;
    END IF;
    -- A queued job becomes cancelled; a running one gets a cancel request.
    IF NOT ((OLD.status = 'queued' AND NEW.status = 'cancelled')
            OR (OLD.status = 'running' AND NEW.status = 'running'
                AND OLD.cancel_requested_at IS NULL
                AND NEW.cancel_requested_at IS NOT NULL
                AND NEW.finished_at IS NULL))
    THEN
        RAISE EXCEPTION 'only the kernel may change a job, apart from cancelling it'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF (NEW.id, NEW.kind, NEW.payload, NEW.run_at, NEW.attempts, NEW.max_attempts,
        NEW.locked_until, NEW.locked_by, NEW.unique_key, NEW.last_error, NEW.space_id,
        NEW.created_by, NEW.created_at, NEW.started_at, NEW.schedule, NEW.scheduled_for)
       IS DISTINCT FROM
       (OLD.id, OLD.kind, OLD.payload, OLD.run_at, OLD.attempts, OLD.max_attempts,
        OLD.locked_until, OLD.locked_by, OLD.unique_key, OLD.last_error, OLD.space_id,
        OLD.created_by, OLD.created_at, OLD.started_at, OLD.schedule, OLD.scheduled_for)
    THEN
        RAISE EXCEPTION 'only the kernel may change a job, apart from cancelling it'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER jobs_guard BEFORE UPDATE ON core.jobs
    FOR EACH ROW EXECUTE FUNCTION core.jobs_guard();

CREATE FUNCTION core.jobs_wake() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    PERFORM pg_notify('thuis_jobs', '');
    RETURN NULL;
END
$$;
COMMENT ON FUNCTION core.jobs_wake() IS
    'Wakes the job workers (LISTEN thuis_jobs) when a queued job commits.';
CREATE TRIGGER jobs_wake AFTER INSERT OR UPDATE OF status, run_at ON core.jobs
    FOR EACH ROW WHEN (NEW.status = 'queued') EXECUTE FUNCTION core.jobs_wake();

------------------------------------------------------------------------------
-- core.notifications
------------------------------------------------------------------------------

ALTER TABLE core.notifications
    ADD COLUMN loc_args text[] NOT NULL DEFAULT '{}',
    ADD COLUMN push_attempts integer NOT NULL DEFAULT 0 CHECK (push_attempts >= 0),
    ADD COLUMN push_retry_at timestamptz,
    ADD COLUMN push_result text
        CHECK (push_result IN ('sent', 'no_device', 'skipped', 'failed')),
    ADD COLUMN push_error text,
    ADD CONSTRAINT notifications_small CHECK (
        length(title) <= 200
        AND length(body) <= 2000
        AND octet_length(data::text) <= 4096
        AND cardinality(loc_args) <= 10);
COMMENT ON COLUMN core.notifications.title IS
    'English fallback text; the app shows the localised "<kind>.title" string (loc_args fill it).';
COMMENT ON COLUMN core.notifications.loc_args IS
    'Arguments for the localised "<kind>.title" / "<kind>.body" strings (APNs loc-args).';
COMMENT ON COLUMN core.notifications.pushed_at IS
    'When push delivery finished (push_result says how). NULL: the push worker still has it.';
CREATE INDEX notifications_unpushed ON core.notifications (id) WHERE pushed_at IS NULL;
CREATE INDEX notifications_unread ON core.notifications (user_id, id) WHERE read_at IS NULL;

-- People mark their own notifications read; everything else is the kernel's.
CREATE FUNCTION core.notifications_guard() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF core.is_system() THEN
        RETURN NEW;
    END IF;
    IF (NEW.id, NEW.user_id, NEW.space_id, NEW.kind, NEW.title, NEW.body, NEW.data,
        NEW.created_at, NEW.pushed_at, NEW.loc_args, NEW.push_attempts, NEW.push_retry_at,
        NEW.push_result, NEW.push_error)
       IS DISTINCT FROM
       (OLD.id, OLD.user_id, OLD.space_id, OLD.kind, OLD.title, OLD.body, OLD.data,
        OLD.created_at, OLD.pushed_at, OLD.loc_args, OLD.push_attempts, OLD.push_retry_at,
        OLD.push_result, OLD.push_error)
    THEN
        RAISE EXCEPTION 'people may only mark their notifications read'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER notifications_guard BEFORE UPDATE ON core.notifications
    FOR EACH ROW EXECUTE FUNCTION core.notifications_guard();

-- Every new notification, however it was inserted, reaches its recipient's
-- open screens (an outbox event for them only) and wakes the push worker.
-- Inserted by system or the admin (notifications_insert), so the event insert
-- passes events_insert.
CREATE FUNCTION core.notifications_announce() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    INSERT INTO core.events (type, space_id, entity, entity_id, recipient_id, payload)
    VALUES ('notification.created', NEW.space_id, 'notification', NEW.id, NEW.user_id,
            jsonb_build_object('id', NEW.id, 'kind', NEW.kind));
    PERFORM pg_notify('thuis_notifications', '');
    RETURN NULL;
END
$$;
CREATE TRIGGER notifications_announce AFTER INSERT ON core.notifications
    FOR EACH ROW EXECUTE FUNCTION core.notifications_announce();
