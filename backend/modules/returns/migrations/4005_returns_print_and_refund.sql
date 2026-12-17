-- Returns module (4000-4999), part 6: a return is a label to print, an
-- optional note, an optional refund amount and a "refund received" mark.
--
-- Printing the label is returning the parcel. There is no status any more,
-- no drop-off day, no refund due day, no reminders, no partial refunds, no
-- dispute or cancel, no receipts, no history shown to the person, no shops,
-- and no tracking number, carrier, order number or person handling it.
--
-- A case keeps its space, its automatic name (title), the note (notes), the
-- refund amount (expected_amount_cents, currency), the day the person marked
-- the refund as received (refund_received_on, was refunded_on), when its
-- label first printed (printed_at), its label and the standard columns. Only
-- a case that was refunded in full keeps its day as "received"; a partly
-- refunded one waits again, and so does a cancelled one.
--
-- Labels lose the fields guessed at import and gain framed_at: when a person
-- last moved the frame. A print made before it is of another frame.
--
-- Templates (saved positions) stay. They always matched by the page alone;
-- they lose their shop.
--
-- The reminders job goes. Its queued and past runs and the notifications it
-- sent are deleted here, so no app is told of a reminder it no longer knows.
--
-- Migrations run as thuis_owner, which FORCE row-level security binds like
-- everyone else. Three policies let it change these rows; they are dropped
-- again in the same transaction.

-- 1. Cases: the old states, days and parcel details.
ALTER TABLE returns.cases
    DROP CONSTRAINT cases_dropped_off_has_day,
    DROP CONSTRAINT cases_refunded_has_day,
    DROP CONSTRAINT cases_disputed_has_day,
    DROP CONSTRAINT cases_cancelled_has_time,
    DROP CONSTRAINT cases_due_after_drop_off;

CREATE POLICY returns_4005_backfill ON returns.cases FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
UPDATE returns.cases SET refunded_on = NULL
 WHERE refunded_on IS NOT NULL AND status <> 'refunded';
DROP POLICY returns_4005_backfill ON returns.cases;

DROP INDEX returns.cases_by_status;
DROP INDEX returns.cases_drop_off;
DROP INDEX returns.cases_refund_due;
DROP INDEX returns.cases_owner;
DROP INDEX returns.cases_by_shop;

-- shop_id takes its foreign key to returns.shops with it.
ALTER TABLE returns.cases
    DROP COLUMN owner_id,
    DROP COLUMN shop_id,
    DROP COLUMN order_ref,
    DROP COLUMN tracking_number,
    DROP COLUMN carrier,
    DROP COLUMN status,
    DROP COLUMN requested_on,
    DROP COLUMN drop_off_by,
    DROP COLUMN drop_off_by_set,
    DROP COLUMN dropped_off_on,
    DROP COLUMN refund_days,
    DROP COLUMN refund_due_on,
    DROP COLUMN refunded_amount_cents,
    DROP COLUMN disputed_on,
    DROP COLUMN cancelled_at;
ALTER TABLE returns.cases RENAME COLUMN refunded_on TO refund_received_on;

COMMENT ON COLUMN returns.cases.title IS
    'The name the import gave (the shop found on the label, else the file name, else Return/Retour). Never changed afterwards.';
COMMENT ON COLUMN returns.cases.notes IS
    'The person''s note: what the return is. Its first line names the return in the lists.';
COMMENT ON COLUMN returns.cases.expected_amount_cents IS
    'The refund the person expects, in cents of currency. NULL: not filled in.';
COMMENT ON COLUMN returns.cases.refund_received_on IS
    'The day (Europe/Brussels) the person marked the refund as received. NULL: still waiting.';

-- 2. Labels.
ALTER TABLE returns.labels DROP COLUMN fields;
ALTER TABLE returns.labels ADD COLUMN framed_at timestamptz;
COMMENT ON COLUMN returns.labels.framed_at IS
    'When a person last moved the frame. NULL: the frame is as imported. A print made before it is of another frame.';

-- 3. Shops: templates match by the page alone.
DROP INDEX returns.templates_by_shop;
ALTER TABLE returns.templates DROP COLUMN shop_id;
DROP TABLE returns.shops;

-- 4. The history and the reminders' bookkeeping.
DROP TABLE returns.timeline;
DROP TABLE returns.reminders_sent;

-- 5. The reminders job's rows and the notifications it sent.
CREATE POLICY returns_4005_backfill ON core.jobs FOR ALL TO thuis_owner
    USING (kind = 'returns.reminders') WITH CHECK (false);
CREATE POLICY returns_4005_backfill ON core.notifications FOR ALL TO thuis_owner
    USING (kind IN ('returns.drop_off_due', 'returns.refund_due',
                    'returns.refund_due_yesterday', 'returns.refund_overdue'))
    WITH CHECK (false);
DELETE FROM core.jobs WHERE kind = 'returns.reminders';
DELETE FROM core.notifications
 WHERE kind IN ('returns.drop_off_due', 'returns.refund_due',
                'returns.refund_due_yesterday', 'returns.refund_overdue');
DROP POLICY returns_4005_backfill ON core.notifications;
DROP POLICY returns_4005_backfill ON core.jobs;
