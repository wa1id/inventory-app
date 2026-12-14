-- Returns module (4000-4999), part 4: a receipt is a file made for its
-- return, and the purge removes only such files.
--
-- Since this migration's release a return takes over (files::adopt) only an
-- upload made for it: the linking person's own file that nothing else uses.
-- Another member's file, a label file or a file in use is refused
-- (returns.receipt_in_use), so linking never takes a file away from the
-- person who uploaded it. Two things follow for what is already stored:
--
-- 1. Receipts replaced or removed before migration 1401 stayed plain files
--    (4002 named only the live ones), while a receipt replaced or removed
--    since keeps its owner kind. Those made for their return under today's
--    rule (uploaded by the person who linked them, used by nothing else, of
--    a return that still exists) get it now.
-- 2. The purge trigger of 4001 releases only files linked as receipts, and
--    never a file a label still uses (a label file could be linked as a
--    receipt before receipts had to be new uploads).
--
-- Migrations run as thuis_owner, which FORCE row-level security binds like
-- everyone else. Four policies let it see these rows and set the kind for
-- this one statement; they are dropped again in the same transaction.

CREATE POLICY returns_4003_backfill ON core.files FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY returns_4003_backfill ON core.entity_links FOR SELECT TO thuis_owner
    USING (true);
CREATE POLICY returns_4003_backfill ON returns.cases FOR SELECT TO thuis_owner
    USING (true);
CREATE POLICY returns_4003_backfill ON returns.labels FOR SELECT TO thuis_owner
    USING (true);

UPDATE core.files f SET owner_kind = 'returns.case'
 WHERE f.owner_kind IS NULL
   AND f.deleted_at IS NULL
   AND EXISTS (SELECT 1 FROM core.entity_links k
                 JOIN returns.cases c ON c.space_id = k.space_id AND c.id = k.from_id
                WHERE k.space_id = f.space_id
                  AND k.from_kind = 'returns.case' AND k.relation = 'receipt'
                  AND k.to_kind = 'core.file' AND k.to_id = f.id
                  AND k.deleted_at IS NOT NULL
                  AND k.created_by = f.created_by)
   AND NOT EXISTS (SELECT 1 FROM core.entity_links o
                    WHERE o.space_id = f.space_id AND o.deleted_at IS NULL
                      AND ((o.to_kind = 'core.file' AND o.to_id = f.id)
                           OR (o.from_kind = 'core.file' AND o.from_id = f.id)))
   AND NOT EXISTS (SELECT 1 FROM returns.labels l
                    WHERE l.space_id = f.space_id
                      AND (l.file_id = f.id OR l.rendered_file_id = f.id));

DROP POLICY returns_4003_backfill ON returns.labels;
DROP POLICY returns_4003_backfill ON returns.cases;
DROP POLICY returns_4003_backfill ON core.entity_links;
DROP POLICY returns_4003_backfill ON core.files;

CREATE OR REPLACE FUNCTION returns.cases_release_receipts() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    UPDATE core.files f SET deleted_at = now()
     WHERE f.space_id = OLD.space_id
       AND f.deleted_at IS NULL
       AND f.owner_kind = 'returns.case'
       AND f.id IN (SELECT k.to_id FROM core.entity_links k
                     WHERE k.space_id = OLD.space_id
                       AND k.from_kind = 'returns.case' AND k.from_id = OLD.id
                       AND k.to_kind = 'core.file' AND k.relation = 'receipt')
       AND NOT EXISTS (SELECT 1 FROM core.entity_links o
                        WHERE o.deleted_at IS NULL
                          AND ((o.to_kind = 'core.file' AND o.to_id = f.id)
                               OR (o.from_kind = 'core.file' AND o.from_id = f.id))
                          AND NOT (o.from_kind = 'returns.case' AND o.from_id = OLD.id))
       AND NOT EXISTS (SELECT 1 FROM returns.labels l
                        WHERE l.space_id = f.space_id
                          AND (l.file_id = f.id OR l.rendered_file_id = f.id));
    UPDATE core.entity_links SET deleted_at = now()
     WHERE deleted_at IS NULL
       AND ((from_kind = 'returns.case' AND from_id = OLD.id)
            OR (to_kind = 'returns.case' AND to_id = OLD.id));
    RETURN NULL;
END;
$$;
COMMENT ON FUNCTION returns.cases_release_receipts() IS
    'AFTER DELETE on returns.cases: soft-deletes the case''s links and its receipts (files of returns linked to it as a receipt, now or before) that nothing else uses and no label uses.';
