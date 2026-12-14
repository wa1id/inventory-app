-- Events: push delivery keeps track of each device.
--
-- Owner: events (range 1300-1399). See CONVENTIONS.md, AREA MAP, "events".
--
-- A person may have several devices (an iPhone and an iPad). When Apple took
-- a push for one and asked to retry another, the notification used to count
-- as sent and the retry was dropped. Now the sessions that already received
-- it are kept, and a retry goes only to the devices that still need it.
--
-- Policies unchanged (people read and mark read their own rows; everything
-- else is the kernel's, which the guard below keeps so).

ALTER TABLE core.notifications
    ADD COLUMN push_sent_sessions uuid[] NOT NULL DEFAULT '{}';
COMMENT ON COLUMN core.notifications.push_sent_sessions IS
    'Sessions (devices) Apple already accepted this push for; a retry skips them.';

-- As in 1300, with the new column among those only the kernel may change.
CREATE OR REPLACE FUNCTION core.notifications_guard() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF core.is_system() THEN
        RETURN NEW;
    END IF;
    IF (NEW.id, NEW.user_id, NEW.space_id, NEW.kind, NEW.title, NEW.body, NEW.data,
        NEW.created_at, NEW.pushed_at, NEW.loc_args, NEW.push_attempts, NEW.push_retry_at,
        NEW.push_result, NEW.push_error, NEW.push_sent_sessions)
       IS DISTINCT FROM
       (OLD.id, OLD.user_id, OLD.space_id, OLD.kind, OLD.title, OLD.body, OLD.data,
        OLD.created_at, OLD.pushed_at, OLD.loc_args, OLD.push_attempts, OLD.push_retry_at,
        OLD.push_result, OLD.push_error, OLD.push_sent_sessions)
    THEN
        RAISE EXCEPTION 'people may only mark their notifications read'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
END
$$;
