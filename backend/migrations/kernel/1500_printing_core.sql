-- Printing in the core: printers (registered by the print agent) and print
-- jobs (space-scoped, created by people, claimed by the agent).
--
-- Owner: printing (range 1500-1599). See CONVENTIONS.md, AREA MAP, "printing".
--
-- Policy summary (thuis_app; FORCE also binds thuis_owner):
--   printers    read: any signed-in person, system      insert/update: admin, system
--   print_jobs  read: core.can_access(space, read), system
--               insert: core.can_access(space, write), fresh 'queued' rows only
--               update: core.can_access(space, write) (cancel), system (agent claim/result, sweeps)
--               delete: nobody (no grant; space deletion cascades)
--
-- The system policies on print_jobs are the narrowly scoped exception the
-- platform notes allow: the print agent is not a member of any space, so its
-- routes (claim, result) and the housekeeping sweep run as SystemDb. A
-- trigger limits what any context may change (the request never changes;
-- people may only cancel; only system context moves a job to sent, printed,
-- failed or expired, and never sends an expired job).

CREATE SCHEMA printing;
COMMENT ON SCHEMA printing IS 'Thuis kernel: label printers and print jobs.';
GRANT USAGE ON SCHEMA printing TO thuis_app;

------------------------------------------------------------------------------
-- printing.printers: one row per printer an agent serves. The agent
-- registers it (by name) with every heartbeat; the last agent session that
-- registered it receives its jobs.
------------------------------------------------------------------------------
CREATE TABLE printing.printers (
    id               uuid PRIMARY KEY DEFAULT uuidv7(),
    name             text NOT NULL UNIQUE
                     CHECK (length(btrim(name)) BETWEEN 1 AND 60 AND name !~ '[[:cntrl:]]'),
    model            text NOT NULL DEFAULT 'gk420d' CHECK (model ~ '^[a-z0-9][a-z0-9_-]{0,39}$'),
    queue            text NOT NULL CHECK (queue ~ '^[A-Za-z0-9_.@-]{1,127}$'),
    dpi              integer NOT NULL DEFAULT 203 CHECK (dpi BETWEEN 100 AND 600),
    width_dots       integer NOT NULL DEFAULT 812 CHECK (width_dots BETWEEN 1 AND 4000),
    length_dots      integer NOT NULL DEFAULT 1218 CHECK (length_dots BETWEEN 1 AND 8000),
    agent_session_id uuid REFERENCES core.sessions (id) ON DELETE SET NULL,
    queue_state      text NOT NULL DEFAULT 'unknown'
                     CHECK (queue_state IN ('idle', 'printing', 'disabled', 'offline', 'not_found', 'unknown')),
    queue_detail     text CHECK (length(queue_detail) <= 300),
    last_seen_at     timestamptz,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    version          integer NOT NULL DEFAULT 1
);
COMMENT ON COLUMN printing.printers.queue IS 'The CUPS queue on the agent''s computer (ZTC-GK420d), printed to raw.';
COMMENT ON COLUMN printing.printers.queue_state IS
    'What lpstat last said about the queue (agent heartbeat). Ready = idle or printing, and seen in the last 30 seconds.';
COMMENT ON COLUMN printing.printers.last_seen_at IS
    'Last heartbeat or stream keep-alive from the agent session that serves it.';
CREATE INDEX printers_by_agent_session ON printing.printers (agent_session_id);
CREATE TRIGGER printers_touch BEFORE UPDATE ON printing.printers
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();

ALTER TABLE printing.printers ENABLE ROW LEVEL SECURITY;
ALTER TABLE printing.printers FORCE ROW LEVEL SECURITY;
-- Household-wide and not sensitive: every signed-in person may see whether
-- the printer is ready.
CREATE POLICY printers_read ON printing.printers FOR SELECT
    USING (core.is_system() OR core.current_user_id() IS NOT NULL);
CREATE POLICY printers_insert ON printing.printers FOR INSERT
    WITH CHECK (core.is_system() OR core.is_admin());
CREATE POLICY printers_update ON printing.printers FOR UPDATE
    USING (core.is_system() OR core.is_admin())
    WITH CHECK (core.is_system() OR core.is_admin());
GRANT SELECT, INSERT, UPDATE ON printing.printers TO thuis_app;

------------------------------------------------------------------------------
-- printing.print_jobs: one label to print, in a space.
------------------------------------------------------------------------------
CREATE TABLE printing.print_jobs (
    id                 uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id           uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    printer_id         uuid NOT NULL REFERENCES printing.printers (id) ON DELETE RESTRICT,
    status             text NOT NULL DEFAULT 'queued'
                       CHECK (status IN ('queued', 'sent', 'printed', 'failed', 'expired', 'cancelled')),
    -- What was asked for. pdf_crop (Phase 3) widens this check in a new migration.
    source_type        text NOT NULL
                       CONSTRAINT print_jobs_source_type CHECK (source_type IN ('test', 'image', 'zpl')),
    copies             smallint NOT NULL DEFAULT 1 CHECK (copies BETWEEN 1 AND 5),
    -- The rendered ZPL (^XA ... ^XZ). Cleared once the job is over and a week old.
    payload            bytea CHECK (payload IS NULL OR octet_length(payload) BETWEEN 1 AND 1048576),
    -- Same key from the same person = the same job. Per creator, so one
    -- person's keys never collide with (or reveal) another's.
    idempotency_key    text NOT NULL CHECK (length(idempotency_key) BETWEEN 1 AND 200),
    -- sha256 of the request (space, printer, source, copies): a reused key with
    -- a different request is refused instead of returning the wrong job.
    request_sha256     bytea NOT NULL CHECK (octet_length(request_sha256) = 32),
    error              text CHECK (length(error) <= 1000),
    claimed_session_id uuid REFERENCES core.sessions (id) ON DELETE SET NULL,
    expires_at         timestamptz NOT NULL DEFAULT now() + interval '2 minutes',
    sent_at            timestamptz,
    finished_at        timestamptz,
    created_by         uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    version            integer NOT NULL DEFAULT 1,
    -- Target for same-space composite foreign keys (a return label's last print).
    UNIQUE (space_id, id),
    CONSTRAINT print_jobs_idempotency UNIQUE (created_by, idempotency_key),
    -- Nothing prints by surprise later: a job lives at most two minutes.
    CONSTRAINT print_jobs_expiry CHECK (expires_at > created_at AND expires_at <= created_at + interval '2 minutes'),
    CONSTRAINT print_jobs_payload_kept CHECK (payload IS NOT NULL OR status IN ('printed', 'failed', 'expired', 'cancelled'))
);
COMMENT ON TABLE printing.print_jobs IS
    'Labels to print. queued -> sent (agent claim, before expires_at) -> printed | failed; queued -> cancelled | expired.';
CREATE INDEX print_jobs_by_space ON printing.print_jobs (space_id, created_at);
CREATE INDEX print_jobs_queued ON printing.print_jobs (printer_id, id) WHERE status = 'queued';
CREATE INDEX print_jobs_with_payload ON printing.print_jobs (created_at) WHERE payload IS NOT NULL;

-- The request never changes, the label is only ever cleared, and status moves
-- forward only, by the right context.
CREATE FUNCTION printing.print_jobs_guard() RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    allowed boolean;
BEGIN
    IF (NEW.id, NEW.space_id, NEW.printer_id, NEW.source_type, NEW.copies, NEW.idempotency_key,
        NEW.request_sha256, NEW.created_by, NEW.created_at, NEW.expires_at)
       IS DISTINCT FROM
       (OLD.id, OLD.space_id, OLD.printer_id, OLD.source_type, OLD.copies, OLD.idempotency_key,
        OLD.request_sha256, OLD.created_by, OLD.created_at, OLD.expires_at)
    THEN
        RAISE EXCEPTION 'a print job''s request cannot change'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NEW.payload IS NOT NULL AND NEW.payload IS DISTINCT FROM OLD.payload THEN
        RAISE EXCEPTION 'a print job''s label can only be cleared'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NOT core.is_system()
       AND (NEW.sent_at, NEW.claimed_session_id, NEW.error)
           IS DISTINCT FROM (OLD.sent_at, OLD.claimed_session_id, OLD.error)
    THEN
        RAISE EXCEPTION 'only the print agent reports on a print job'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NEW.status IS DISTINCT FROM OLD.status THEN
        -- The agent (system) sends, prints, fails and expires; people cancel.
        allowed := CASE WHEN core.is_system()
                        THEN (OLD.status, NEW.status) IN
                             (('queued', 'sent'), ('queued', 'expired'), ('sent', 'printed'), ('sent', 'failed'))
                        ELSE (OLD.status, NEW.status) = ('queued', 'cancelled')
                   END;
        IF NOT allowed THEN
            RAISE EXCEPTION 'a print job cannot go from % to %', OLD.status, NEW.status
                USING ERRCODE = 'insufficient_privilege';
        END IF;
        IF NEW.status = 'sent' AND OLD.expires_at <= now() THEN
            RAISE EXCEPTION 'an expired print job is never sent'
                USING ERRCODE = 'check_violation', CONSTRAINT = 'print_jobs_expiry';
        END IF;
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER print_jobs_guard BEFORE UPDATE ON printing.print_jobs
    FOR EACH ROW EXECUTE FUNCTION printing.print_jobs_guard();
CREATE TRIGGER print_jobs_touch BEFORE UPDATE ON printing.print_jobs
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
CREATE TRIGGER print_jobs_created_by BEFORE INSERT OR UPDATE ON printing.print_jobs
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE printing.print_jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE printing.print_jobs FORCE ROW LEVEL SECURITY;
CREATE POLICY print_jobs_read ON printing.print_jobs FOR SELECT
    USING (core.can_access(space_id, false));
-- People create fresh jobs only: queued, unclaimed, with a label.
CREATE POLICY print_jobs_insert ON printing.print_jobs FOR INSERT
    WITH CHECK (core.can_access(space_id, true)
                AND status = 'queued'
                AND payload IS NOT NULL
                AND error IS NULL
                AND claimed_session_id IS NULL
                AND sent_at IS NULL
                AND finished_at IS NULL);
CREATE POLICY print_jobs_update ON printing.print_jobs FOR UPDATE
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
-- The print agent's claim and result, and the housekeeping sweep.
CREATE POLICY print_jobs_system_read ON printing.print_jobs FOR SELECT
    USING (core.is_system());
CREATE POLICY print_jobs_system_update ON printing.print_jobs FOR UPDATE
    USING (core.is_system())
    WITH CHECK (core.is_system());
GRANT SELECT, INSERT, UPDATE ON printing.print_jobs TO thuis_app;
