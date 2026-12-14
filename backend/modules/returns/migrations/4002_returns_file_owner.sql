-- Returns module (4000-4999), part 3: files stored before migration 1401
-- (label files, their rendered pictures, drop-off receipts) name their owner
-- kind now, so the /files routes ask for returns.read and returns.write for
-- them as they do for files stored since.
--
-- Migrations run as thuis_owner, which FORCE row-level security binds like
-- everyone else. Three policies let it see these rows and set the kind for
-- this one statement; they are dropped again in the same transaction.
-- core.files_keep_owner still refuses to change a kind already set.

CREATE POLICY returns_4002_backfill ON core.files FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY returns_4002_backfill ON returns.labels FOR SELECT TO thuis_owner
    USING (true);
CREATE POLICY returns_4002_backfill ON core.entity_links FOR SELECT TO thuis_owner
    USING (true);

UPDATE core.files f SET owner_kind = 'returns.case'
 WHERE f.owner_kind IS NULL
   AND (EXISTS (SELECT 1 FROM returns.labels l
                 WHERE l.space_id = f.space_id
                   AND (l.file_id = f.id OR l.rendered_file_id = f.id))
        OR EXISTS (SELECT 1 FROM core.entity_links k
                    WHERE k.space_id = f.space_id
                      AND k.from_kind = 'returns.case'
                      AND k.to_kind = 'core.file' AND k.to_id = f.id
                      AND k.deleted_at IS NULL));

DROP POLICY returns_4002_backfill ON core.entity_links;
DROP POLICY returns_4002_backfill ON returns.labels;
DROP POLICY returns_4002_backfill ON core.files;
