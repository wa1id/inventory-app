-- Returns module (4000-4999), part 1: return cases from label to refund
-- (docs/contracts/returns.md).
--
--   * returns.shops: per-shop settings (refund and drop-off days), per space.
--   * returns.cases: one parcel going back to a shop. Overdue is derived
--     (refund_due_on < today), never stored.
--   * returns.labels: a label file with its crop (thuis_render::Crop), the
--     fields found in its text and the last rendered 1-bit PNG.
--   * returns.templates: a saved crop plus the page signature it was made on.
--   * returns.timeline: what happened to a case (written by the server only).
--   * returns.prints: one row per print request, mapping kernel print jobs to
--     cases (idempotent per person and key).
--   * returns.reminders_sent: makes reminders idempotent per case, kind, day.
--
-- Every table has the standard columns, the touch_versioned and
-- stamp_created_by triggers, FORCE row-level security through
-- core.can_access, and grants to thuis_app. Same-space references are
-- composite foreign keys. A case's history (labels, timeline, prints,
-- reminders) goes with the case when the 30-day purge removes it (CASCADE),
-- and a label goes with its file when the files area removes that.

CREATE SCHEMA returns;
GRANT USAGE ON SCHEMA returns TO thuis_app;

------------------------------------------------------------------------------
-- returns.shops
------------------------------------------------------------------------------
CREATE TABLE returns.shops (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id        uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    name            text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80 AND name = btrim(name)),
    -- Lower case, accents folded, spaces collapsed (thuis_returns::rules).
    normalized_name text NOT NULL CHECK (char_length(normalized_name) BETWEEN 1 AND 240),
    refund_days     integer CHECK (refund_days BETWEEN 1 AND 365),
    drop_off_days   integer CHECK (drop_off_days BETWEEN 1 AND 365),
    created_by      uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    deleted_at      timestamptz,
    version         integer NOT NULL DEFAULT 1,
    UNIQUE (space_id, id)
);
CREATE UNIQUE INDEX shops_name ON returns.shops (space_id, normalized_name) WHERE deleted_at IS NULL;
CREATE TRIGGER shops_touch BEFORE UPDATE ON returns.shops
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
CREATE TRIGGER shops_created_by BEFORE INSERT OR UPDATE ON returns.shops
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE returns.shops ENABLE ROW LEVEL SECURITY;
ALTER TABLE returns.shops FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON returns.shops FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON returns.shops FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON returns.shops TO thuis_app;

------------------------------------------------------------------------------
-- returns.templates
------------------------------------------------------------------------------
CREATE TABLE returns.templates (
    id            uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id      uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    name          text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80 AND name = btrim(name)),
    shop_id       uuid,
    -- thuis_render::template::Signature of the page it was made on.
    signature     jsonb NOT NULL CHECK (jsonb_typeof(signature) = 'object'),
    crop_x        double precision NOT NULL,
    crop_y        double precision NOT NULL,
    crop_width    double precision NOT NULL CHECK (crop_width > 0),
    crop_height   double precision NOT NULL CHECK (crop_height > 0),
    crop_rotation smallint NOT NULL CHECK (crop_rotation IN (0, 90, 180, 270)),
    use_count     integer NOT NULL DEFAULT 0 CHECK (use_count >= 0),
    last_used_at  timestamptz,
    created_by    uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    deleted_at    timestamptz,
    version       integer NOT NULL DEFAULT 1,
    UNIQUE (space_id, id),
    FOREIGN KEY (space_id, shop_id) REFERENCES returns.shops (space_id, id)
);
CREATE INDEX templates_by_space ON returns.templates (space_id, last_used_at DESC NULLS LAST);
CREATE INDEX templates_by_shop ON returns.templates (space_id, shop_id) WHERE shop_id IS NOT NULL;
CREATE TRIGGER templates_touch BEFORE UPDATE ON returns.templates
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
CREATE TRIGGER templates_created_by BEFORE INSERT OR UPDATE ON returns.templates
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE returns.templates ENABLE ROW LEVEL SECURITY;
ALTER TABLE returns.templates FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON returns.templates FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON returns.templates FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON returns.templates TO thuis_app;

------------------------------------------------------------------------------
-- returns.cases
------------------------------------------------------------------------------
CREATE TABLE returns.cases (
    id                    uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id              uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    owner_id              uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    title                 text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 120),
    shop_id               uuid,
    order_ref             text CHECK (char_length(order_ref) BETWEEN 1 AND 80),
    tracking_number       text CHECK (tracking_number ~ '^[A-Z0-9]{6,40}$'),
    carrier               text CHECK (carrier IN ('bpost', 'postnl', 'dhl', 'dpd', 'gls', 'ups', 'fedex', 'other')),
    status                text NOT NULL DEFAULT 'imported'
                          CHECK (status IN ('imported', 'printed', 'dropped_off', 'refunded',
                                            'partly_refunded', 'disputed', 'cancelled')),
    requested_on          date NOT NULL,
    drop_off_by           date,
    printed_at            timestamptz,
    dropped_off_on        date,
    refund_days           integer CHECK (refund_days BETWEEN 1 AND 365),
    -- Computed by the server: NULL until dropped off, then the later of
    -- requested_on + refund days and dropped_off_on.
    refund_due_on         date,
    expected_amount_cents bigint CHECK (expected_amount_cents >= 0),
    refunded_amount_cents bigint NOT NULL DEFAULT 0 CHECK (refunded_amount_cents >= 0),
    currency              char(3) NOT NULL DEFAULT 'EUR' CHECK (currency ~ '^[A-Z]{3}$'),
    refunded_on           date,
    disputed_on           date,
    cancelled_at          timestamptz,
    label_id              uuid,
    notes                 text CHECK (char_length(notes) <= 2000),
    created_by            uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at            timestamptz NOT NULL DEFAULT now(),
    updated_at            timestamptz NOT NULL DEFAULT now(),
    deleted_at            timestamptz,
    version               integer NOT NULL DEFAULT 1,
    UNIQUE (space_id, id),
    FOREIGN KEY (space_id, shop_id) REFERENCES returns.shops (space_id, id),
    CONSTRAINT cases_dropped_off_has_day CHECK (status <> 'dropped_off' OR dropped_off_on IS NOT NULL),
    CONSTRAINT cases_refunded_has_day
        CHECK (status NOT IN ('refunded', 'partly_refunded') OR refunded_on IS NOT NULL),
    CONSTRAINT cases_disputed_has_day CHECK (status <> 'disputed' OR disputed_on IS NOT NULL),
    CONSTRAINT cases_cancelled_has_time CHECK (status <> 'cancelled' OR cancelled_at IS NOT NULL),
    CONSTRAINT cases_due_after_drop_off CHECK (refund_due_on IS NULL OR dropped_off_on IS NOT NULL)
);
CREATE INDEX cases_by_status ON returns.cases (space_id, status) WHERE deleted_at IS NULL;
CREATE INDEX cases_drop_off ON returns.cases (drop_off_by)
    WHERE deleted_at IS NULL AND status IN ('imported', 'printed');
CREATE INDEX cases_refund_due ON returns.cases (refund_due_on)
    WHERE deleted_at IS NULL AND status IN ('dropped_off', 'partly_refunded');
CREATE INDEX cases_owner ON returns.cases (owner_id);
CREATE INDEX cases_by_shop ON returns.cases (space_id, shop_id) WHERE shop_id IS NOT NULL;
CREATE TRIGGER cases_touch BEFORE UPDATE ON returns.cases
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
CREATE TRIGGER cases_created_by BEFORE INSERT OR UPDATE ON returns.cases
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE returns.cases ENABLE ROW LEVEL SECURITY;
ALTER TABLE returns.cases FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON returns.cases FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON returns.cases FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON returns.cases TO thuis_app;

------------------------------------------------------------------------------
-- returns.labels
------------------------------------------------------------------------------
CREATE TABLE returns.labels (
    id                uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id          uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    case_id           uuid NOT NULL,
    -- The label as imported.
    file_id           uuid NOT NULL,
    media_type        text NOT NULL CHECK (media_type IN ('application/pdf', 'image/png', 'image/jpeg')),
    page_count        integer NOT NULL CHECK (page_count BETWEEN 1 AND 20),
    -- [{index, width, height, has_text, source_width_px, source_height_px,
    --   signature}] from Renderer::inspect (crop-space points).
    pages             jsonb NOT NULL CHECK (jsonb_typeof(pages) = 'array'),
    crop_page_index   integer NOT NULL DEFAULT 0,
    crop_x            double precision NOT NULL,
    crop_y            double precision NOT NULL,
    crop_width        double precision NOT NULL CHECK (crop_width > 0),
    crop_height       double precision NOT NULL CHECK (crop_height > 0),
    crop_rotation     smallint NOT NULL DEFAULT 0 CHECK (crop_rotation IN (0, 90, 180, 270)),
    crop_source       text NOT NULL CHECK (crop_source IN ('suggested', 'template', 'person')),
    suggestion_reason text CHECK (suggestion_reason IN ('whole_page', 'label_outline', 'content_bounds')),
    template_id       uuid,
    -- thuis_render::Fields as found at import.
    fields            jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(fields) = 'object'),
    -- The last rendered label PNG; NULL: render again.
    rendered_file_id  uuid,
    -- [thuis_render::Warning] of the last render.
    warnings          jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(warnings) = 'array'),
    black_dots        integer CHECK (black_dots >= 0),
    created_by        uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now(),
    deleted_at        timestamptz,
    version           integer NOT NULL DEFAULT 1,
    UNIQUE (space_id, id),
    CONSTRAINT labels_crop_page CHECK (crop_page_index >= 0 AND crop_page_index < page_count),
    FOREIGN KEY (space_id, case_id) REFERENCES returns.cases (space_id, id) ON DELETE CASCADE,
    FOREIGN KEY (space_id, file_id) REFERENCES core.files (space_id, id) ON DELETE CASCADE,
    FOREIGN KEY (space_id, template_id) REFERENCES returns.templates (space_id, id)
        ON DELETE SET NULL (template_id),
    FOREIGN KEY (space_id, rendered_file_id) REFERENCES core.files (space_id, id)
        ON DELETE SET NULL (rendered_file_id)
);
CREATE INDEX labels_by_case ON returns.labels (space_id, case_id);
CREATE INDEX labels_by_file ON returns.labels (space_id, file_id);
CREATE INDEX labels_by_rendered_file ON returns.labels (space_id, rendered_file_id)
    WHERE rendered_file_id IS NOT NULL;
CREATE INDEX labels_by_template ON returns.labels (space_id, template_id) WHERE template_id IS NOT NULL;
CREATE TRIGGER labels_touch BEFORE UPDATE ON returns.labels
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
CREATE TRIGGER labels_created_by BEFORE INSERT OR UPDATE ON returns.labels
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE returns.labels ENABLE ROW LEVEL SECURITY;
ALTER TABLE returns.labels FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON returns.labels FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON returns.labels FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON returns.labels TO thuis_app;

-- The case's current label, now that labels exist. A label removed with its
-- file leaves the case without one.
ALTER TABLE returns.cases ADD CONSTRAINT cases_label_fkey
    FOREIGN KEY (space_id, label_id) REFERENCES returns.labels (space_id, id)
    ON DELETE SET NULL (label_id);

------------------------------------------------------------------------------
-- returns.timeline: written only by the server (no update or delete grant).
------------------------------------------------------------------------------
CREATE TABLE returns.timeline (
    id          uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id    uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    case_id     uuid NOT NULL,
    kind        text NOT NULL CHECK (kind IN ('imported', 'created', 'label_added', 'crop_changed',
                                              'print_requested', 'printed', 'print_failed',
                                              'dropped_off', 'refunded', 'partly_refunded',
                                              'disputed', 'cancelled', 'reopened', 'edited',
                                              'reminder_sent')),
    occurred_at timestamptz NOT NULL DEFAULT now(),
    -- Only the keys of ReturnsTimelineEntry, and small.
    details     jsonb NOT NULL DEFAULT '{}'
                CHECK (jsonb_typeof(details) = 'object'
                       AND octet_length(details::text) <= 4096
                       AND details - ARRAY['from_status', 'to_status', 'amount_cents', 'currency',
                                           'date', 'print_job_id', 'reminder_kind', 'note']
                           = '{}'::jsonb),
    created_by  uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    deleted_at  timestamptz,
    version     integer NOT NULL DEFAULT 1,
    UNIQUE (space_id, id),
    FOREIGN KEY (space_id, case_id) REFERENCES returns.cases (space_id, id) ON DELETE CASCADE
);
CREATE INDEX timeline_by_case ON returns.timeline (space_id, case_id, occurred_at);
CREATE TRIGGER timeline_touch BEFORE UPDATE ON returns.timeline
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
CREATE TRIGGER timeline_created_by BEFORE INSERT OR UPDATE ON returns.timeline
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE returns.timeline ENABLE ROW LEVEL SECURITY;
ALTER TABLE returns.timeline FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON returns.timeline FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON returns.timeline FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT ON returns.timeline TO thuis_app;

------------------------------------------------------------------------------
-- returns.prints
------------------------------------------------------------------------------
CREATE TABLE returns.prints (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id        uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    case_id         uuid NOT NULL,
    label_id        uuid NOT NULL,
    -- printing.print_jobs.id; NULL while submitting.
    print_job_id    uuid,
    -- The client's Idempotency-Key: 1-100 visible ASCII characters.
    idempotency_key text NOT NULL CHECK (idempotency_key ~ '^[!-~]{1,100}$'),
    copies          smallint NOT NULL CHECK (copies BETWEEN 1 AND 5),
    status          text NOT NULL DEFAULT 'submitting'
                    CHECK (status IN ('submitting', 'queued', 'sent', 'printed', 'failed',
                                      'expired', 'cancelled')),
    created_by      uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    deleted_at      timestamptz,
    version         integer NOT NULL DEFAULT 1,
    UNIQUE (space_id, id),
    CONSTRAINT prints_key UNIQUE (space_id, created_by, idempotency_key),
    FOREIGN KEY (space_id, case_id) REFERENCES returns.cases (space_id, id) ON DELETE CASCADE,
    FOREIGN KEY (space_id, label_id) REFERENCES returns.labels (space_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX prints_job ON returns.prints (space_id, print_job_id) WHERE print_job_id IS NOT NULL;
CREATE INDEX prints_by_case ON returns.prints (space_id, case_id, created_at DESC);
CREATE INDEX prints_by_person_key ON returns.prints (created_by, idempotency_key);
CREATE INDEX prints_by_job ON returns.prints (print_job_id) WHERE print_job_id IS NOT NULL;
CREATE INDEX prints_by_label ON returns.prints (space_id, label_id);
CREATE TRIGGER prints_touch BEFORE UPDATE ON returns.prints
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
CREATE TRIGGER prints_created_by BEFORE INSERT OR UPDATE ON returns.prints
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE returns.prints ENABLE ROW LEVEL SECURITY;
ALTER TABLE returns.prints FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON returns.prints FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON returns.prints FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON returns.prints TO thuis_app;

------------------------------------------------------------------------------
-- returns.reminders_sent: one row per case, kind and Brussels day.
------------------------------------------------------------------------------
CREATE TABLE returns.reminders_sent (
    id          uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id    uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    case_id     uuid NOT NULL,
    kind        text NOT NULL CHECK (kind IN ('drop_off_due', 'refund_due', 'refund_overdue')),
    sent_on     date NOT NULL,
    created_by  uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    deleted_at  timestamptz,
    version     integer NOT NULL DEFAULT 1,
    UNIQUE (space_id, id),
    CONSTRAINT reminders_sent_once UNIQUE (space_id, case_id, kind, sent_on),
    FOREIGN KEY (space_id, case_id) REFERENCES returns.cases (space_id, id) ON DELETE CASCADE
);
CREATE TRIGGER reminders_sent_touch BEFORE UPDATE ON returns.reminders_sent
    FOR EACH ROW EXECUTE FUNCTION core.touch_versioned();
CREATE TRIGGER reminders_sent_created_by BEFORE INSERT OR UPDATE ON returns.reminders_sent
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE returns.reminders_sent ENABLE ROW LEVEL SECURITY;
ALTER TABLE returns.reminders_sent FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON returns.reminders_sent FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON returns.reminders_sent FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT ON returns.reminders_sent TO thuis_app;

------------------------------------------------------------------------------
-- Linkable kind: a case links to its drop-off receipt (core.entity_links).
------------------------------------------------------------------------------
INSERT INTO core.entity_kinds (kind, table_name, read_permission, write_permission)
VALUES ('returns.case', 'returns.cases', 'returns.read', 'returns.write');
