-- Returns module (4000-4999), part 2: fixes after the first review.
--
--   * returns.cases.drop_off_by_set: whether the person chose the drop-off
--     day. When they did not, the server derives it (requested_on + the
--     shop's drop_off_days) again whenever the shop, the request day or the
--     shop's drop_off_days change, as it already did for refund_due_on.
--   * A label's files go with the label: when the 30-day purge removes a
--     case (and its labels with it), the label file and its rendered PNG are
--     soft-deleted, so the files area purges them 30 days later. A receipt
--     that belongs to returns (core.files.owner_kind) goes the same way,
--     with the case's links.

------------------------------------------------------------------------------
-- returns.cases.drop_off_by_set
------------------------------------------------------------------------------
ALTER TABLE returns.cases ADD COLUMN drop_off_by_set boolean NOT NULL DEFAULT false;
COMMENT ON COLUMN returns.cases.drop_off_by_set IS
    'True when a person set drop_off_by; otherwise the server derives it from requested_on and the shop.';

------------------------------------------------------------------------------
-- Files released with their label or case. AFTER DELETE only: soft deletes
-- of cases keep everything for the 30 days a restore may need it.
------------------------------------------------------------------------------
CREATE FUNCTION returns.labels_release_files() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    UPDATE core.files f SET deleted_at = now()
     WHERE f.space_id = OLD.space_id
       AND f.id IN (OLD.file_id, OLD.rendered_file_id)
       AND f.deleted_at IS NULL
       AND NOT EXISTS (SELECT 1 FROM returns.labels l
                        WHERE l.space_id = OLD.space_id AND l.id <> OLD.id
                          AND (l.file_id = f.id OR l.rendered_file_id = f.id));
    RETURN NULL;
END;
$$;
COMMENT ON FUNCTION returns.labels_release_files() IS
    'AFTER DELETE on returns.labels: soft-deletes the label''s file and rendered PNG when no other label uses them.';
CREATE TRIGGER labels_release_files AFTER DELETE ON returns.labels
    FOR EACH ROW EXECUTE FUNCTION returns.labels_release_files();

CREATE FUNCTION returns.cases_release_receipts() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    UPDATE core.files f SET deleted_at = now()
     WHERE f.space_id = OLD.space_id
       AND f.deleted_at IS NULL
       AND f.owner_kind = 'returns.case'
       AND f.id IN (SELECT k.to_id FROM core.entity_links k
                     WHERE k.from_kind = 'returns.case' AND k.from_id = OLD.id
                       AND k.to_kind = 'core.file')
       AND NOT EXISTS (SELECT 1 FROM core.entity_links o
                        WHERE o.to_kind = 'core.file' AND o.to_id = f.id
                          AND o.deleted_at IS NULL
                          AND NOT (o.from_kind = 'returns.case' AND o.from_id = OLD.id));
    UPDATE core.entity_links SET deleted_at = now()
     WHERE deleted_at IS NULL
       AND ((from_kind = 'returns.case' AND from_id = OLD.id)
            OR (to_kind = 'returns.case' AND to_id = OLD.id));
    RETURN NULL;
END;
$$;
COMMENT ON FUNCTION returns.cases_release_receipts() IS
    'AFTER DELETE on returns.cases: soft-deletes the case''s links and the receipts that belong to returns and nothing else.';
CREATE TRIGGER cases_release_receipts AFTER DELETE ON returns.cases
    FOR EACH ROW EXECUTE FUNCTION returns.cases_release_receipts();
