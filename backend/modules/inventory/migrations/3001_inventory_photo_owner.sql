-- Inventory module (3000-3999), part 2: photo files stored before migration
-- 1401 (the full picture and the thumbnail) name their owner kind now, so
-- the /files routes ask for inventory.read and inventory.write for them as
-- they do for photos stored since.
--
-- Migrations run as thuis_owner, which FORCE row-level security binds like
-- everyone else. Two policies let it see these rows and set the kind for
-- this one statement; they are dropped again in the same transaction.
-- core.files_keep_owner still refuses to change a kind already set.

CREATE POLICY inventory_3001_backfill ON core.files FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY inventory_3001_backfill ON inventory.item_photos FOR SELECT TO thuis_owner
    USING (true);

UPDATE core.files f SET owner_kind = 'inventory.item'
 WHERE f.owner_kind IS NULL
   AND EXISTS (SELECT 1 FROM inventory.item_photos p
                WHERE p.space_id = f.space_id
                  AND (p.file_id = f.id OR p.thumb_file_id = f.id));

DROP POLICY inventory_3001_backfill ON inventory.item_photos;
DROP POLICY inventory_3001_backfill ON core.files;
