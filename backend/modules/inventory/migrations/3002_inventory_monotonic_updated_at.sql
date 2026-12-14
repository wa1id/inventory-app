-- Inventory module (3000-3999), part 3: a row's updated_at never goes back.
--
-- Imports (thuis_inventory::import) compare a bundle row's updated_at with
-- the stored one: the later wins, and a re-run of the same bundle must
-- change nothing. A phone whose clock runs a little ahead (up to five
-- minutes is believed) sends times later than the server's now. Applied,
-- such a row must keep that time, or the next run finds the bundle "later"
-- again, writes the row again and can undo an edit made here in between.
-- So the import stores the bundle's time on update too, and every write
-- afterwards keeps updated_at at least where it was.
--
-- inventory.touch_versioned replaces core.touch_versioned on the inventory
-- tables: updated_at becomes the later of now() and the row's updated_at
-- (the stored one, or the one the statement sets: only the import sets it,
-- never more than five minutes ahead); version + 1 as before. Everywhere
-- else this is now(), as before.

CREATE FUNCTION inventory.touch_versioned() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    NEW.updated_at := greatest(now(), NEW.updated_at);
    NEW.version := OLD.version + 1;
    RETURN NEW;
END
$$;
COMMENT ON FUNCTION inventory.touch_versioned() IS
    'BEFORE UPDATE on inventory tables: updated_at = greatest(now(), NEW.updated_at), so it never goes back; version + 1.';

CREATE OR REPLACE TRIGGER places_touch BEFORE UPDATE ON inventory.places
    FOR EACH ROW EXECUTE FUNCTION inventory.touch_versioned();
CREATE OR REPLACE TRIGGER containers_touch BEFORE UPDATE ON inventory.containers
    FOR EACH ROW EXECUTE FUNCTION inventory.touch_versioned();
CREATE OR REPLACE TRIGGER items_touch BEFORE UPDATE ON inventory.items
    FOR EACH ROW EXECUTE FUNCTION inventory.touch_versioned();
CREATE OR REPLACE TRIGGER tags_touch BEFORE UPDATE ON inventory.tags
    FOR EACH ROW EXECUTE FUNCTION inventory.touch_versioned();
CREATE OR REPLACE TRIGGER item_tags_touch BEFORE UPDATE ON inventory.item_tags
    FOR EACH ROW EXECUTE FUNCTION inventory.touch_versioned();
CREATE OR REPLACE TRIGGER item_photos_touch BEFORE UPDATE ON inventory.item_photos
    FOR EACH ROW EXECUTE FUNCTION inventory.touch_versioned();
CREATE OR REPLACE TRIGGER qr_bindings_touch BEFORE UPDATE ON inventory.qr_bindings
    FOR EACH ROW EXECUTE FUNCTION inventory.touch_versioned();

-- Rows imported before the import capped future times (a bundle from a
-- clock far ahead) could carry an updated_at long after now; an edit here
-- used to reset it, the trigger above would keep it. Such times become now
-- (more than five minutes ahead: further than the import ever stores).
-- Migrations run as thuis_owner, which FORCE row-level security binds like
-- everyone else: one policy per table for these statements, dropped again
-- in the same transaction.
CREATE POLICY inventory_3002_clock ON inventory.places FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY inventory_3002_clock ON inventory.containers FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY inventory_3002_clock ON inventory.items FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY inventory_3002_clock ON inventory.tags FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY inventory_3002_clock ON inventory.item_photos FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY inventory_3002_clock ON inventory.qr_bindings FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);

UPDATE inventory.places SET updated_at = now() WHERE updated_at > now() + interval '5 minutes';
UPDATE inventory.containers SET updated_at = now() WHERE updated_at > now() + interval '5 minutes';
UPDATE inventory.items SET updated_at = now() WHERE updated_at > now() + interval '5 minutes';
UPDATE inventory.tags SET updated_at = now() WHERE updated_at > now() + interval '5 minutes';
UPDATE inventory.item_photos SET updated_at = now() WHERE updated_at > now() + interval '5 minutes';
UPDATE inventory.qr_bindings SET updated_at = now() WHERE updated_at > now() + interval '5 minutes';

DROP POLICY inventory_3002_clock ON inventory.qr_bindings;
DROP POLICY inventory_3002_clock ON inventory.item_photos;
DROP POLICY inventory_3002_clock ON inventory.tags;
DROP POLICY inventory_3002_clock ON inventory.items;
DROP POLICY inventory_3002_clock ON inventory.containers;
DROP POLICY inventory_3002_clock ON inventory.places;
