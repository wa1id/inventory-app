-- Inventory module (3000-3999): places, containers, items, tags, photos, QR
-- labels and departures (rows that moved to another space). See
-- docs/contracts/inventory.md.
--
-- Every table has the standard columns (space_id, created_by, created_at,
-- updated_at, deleted_at, version) plus sync_xid: the id of the transaction
-- that last wrote the row, which the read-cache sync (GET /sync) pages by.
-- Same-space references are composite foreign keys, DEFERRABLE INITIALLY
-- IMMEDIATE: moves between spaces and imports run SET CONSTRAINTS ALL
-- DEFERRED and rewrite parents and children in any order, checked at commit.

-- pg_trgm is a trusted extension (PostgreSQL 13+): the database owner may
-- create it without superuser. Migrations run as thuis_owner, which owns
-- every Thuis database (initdb 02, testkit, dev-db), so no initdb change and
-- no manual step on the NAS. IF NOT EXISTS: a hand-made install is fine. Its
-- functions belong to the bootstrap superuser (Postgres does that for
-- trusted extensions); the catalog test skips extension members.
CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;

CREATE SCHEMA inventory;
GRANT USAGE ON SCHEMA inventory TO thuis_app;

-- The writing transaction's id, on every insert and update (soft deletes,
-- restores and moves are updates). pg_current_xact_id() is the top-level
-- transaction's id, also inside savepoints.
CREATE FUNCTION inventory.stamp_sync_xid() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    NEW.sync_xid := pg_current_xact_id();
    RETURN NEW;
END
$$;

------------------------------------------------------------------------------
-- inventory.places: rooms and areas ("Garage"); today's app calls them spaces.
------------------------------------------------------------------------------
CREATE TABLE inventory.places (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id   uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    name       text NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 80),
    icon       text NOT NULL DEFAULT 'cube' CHECK (char_length(icon) BETWEEN 1 AND 64),
    color      text NOT NULL DEFAULT '#5B8DEF' CHECK (color ~ '^#[0-9A-Fa-f]{6}$'),
    kind       text NOT NULL DEFAULT 'normal' CHECK (kind IN ('normal', 'drop_zone')),
    search_doc text NOT NULL DEFAULT '',
    created_by uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    version    integer NOT NULL DEFAULT 1,
    sync_xid   xid8 NOT NULL DEFAULT pg_current_xact_id(),
    UNIQUE (space_id, id)
);
CREATE UNIQUE INDEX places_one_drop_zone ON inventory.places (space_id)
    WHERE kind = 'drop_zone' AND deleted_at IS NULL;
CREATE INDEX places_search ON inventory.places USING gin (search_doc public.gin_trgm_ops);
CREATE INDEX places_sync ON inventory.places (space_id, sync_xid);

------------------------------------------------------------------------------
-- inventory.containers: a box, drawer or shelf in a place, with a short code
-- (BOX-7K2P) and at most one QR label.
------------------------------------------------------------------------------
CREATE TABLE inventory.containers (
    id          uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id    uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    place_id    uuid NOT NULL,
    name        text CHECK (name IS NULL OR char_length(btrim(name)) BETWEEN 1 AND 80),
    visual_type text NOT NULL DEFAULT 'box'
                CHECK (visual_type IN ('box', 'drawer', 'shelf', 'cabinet', 'bin', 'bag', 'crate', 'other')),
    short_code  text NOT NULL CHECK (short_code ~ '^[A-Z0-9-]{3,16}$'),
    kind        text NOT NULL DEFAULT 'normal' CHECK (kind IN ('normal', 'drop_zone')),
    search_doc  text NOT NULL DEFAULT '',
    created_by  uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    deleted_at  timestamptz,
    version     integer NOT NULL DEFAULT 1,
    sync_xid    xid8 NOT NULL DEFAULT pg_current_xact_id(),
    UNIQUE (space_id, id),
    FOREIGN KEY (space_id, place_id) REFERENCES inventory.places (space_id, id)
        DEFERRABLE INITIALLY IMMEDIATE
);
CREATE UNIQUE INDEX containers_short_code ON inventory.containers (space_id, short_code)
    WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX containers_one_drop_zone ON inventory.containers (space_id)
    WHERE kind = 'drop_zone' AND deleted_at IS NULL;
CREATE INDEX containers_by_place ON inventory.containers (space_id, place_id);
CREATE INDEX containers_search ON inventory.containers USING gin (search_doc public.gin_trgm_ops);
CREATE INDEX containers_sync ON inventory.containers (space_id, sync_xid);

------------------------------------------------------------------------------
-- inventory.items: things in containers. An empty name is an item that has
-- no name yet (a quick snap waiting in the drop zone), as in today's app.
------------------------------------------------------------------------------
CREATE TABLE inventory.items (
    id            uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id      uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    container_id  uuid NOT NULL,
    name          text NOT NULL CHECK (char_length(name) <= 200 AND name = btrim(name)),
    category      text CHECK (category IS NULL OR char_length(btrim(category)) BETWEEN 1 AND 80),
    quantity      integer NOT NULL DEFAULT 1 CHECK (quantity BETWEEN 0 AND 9999),
    notes         text CHECK (notes IS NULL OR char_length(notes) <= 4000),
    search_doc    text NOT NULL DEFAULT '',
    search_vector tsvector GENERATED ALWAYS AS (to_tsvector('pg_catalog.dutch'::regconfig, search_doc)) STORED,
    created_by    uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    deleted_at    timestamptz,
    version       integer NOT NULL DEFAULT 1,
    sync_xid      xid8 NOT NULL DEFAULT pg_current_xact_id(),
    UNIQUE (space_id, id),
    FOREIGN KEY (space_id, container_id) REFERENCES inventory.containers (space_id, id)
        DEFERRABLE INITIALLY IMMEDIATE
);
CREATE INDEX items_by_container ON inventory.items (space_id, container_id) WHERE deleted_at IS NULL;
CREATE INDEX items_recent ON inventory.items (space_id, created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX items_search_trgm ON inventory.items USING gin (search_doc public.gin_trgm_ops);
CREATE INDEX items_search_fts ON inventory.items USING gin (search_vector);
CREATE INDEX items_sync ON inventory.items (space_id, sync_xid);

------------------------------------------------------------------------------
-- inventory.tags: one set per space.
------------------------------------------------------------------------------
CREATE TABLE inventory.tags (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id        uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    name            text NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 40),
    normalized_name text NOT NULL CHECK (char_length(normalized_name) BETWEEN 1 AND 40),
    created_by      uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    deleted_at      timestamptz,
    version         integer NOT NULL DEFAULT 1,
    sync_xid        xid8 NOT NULL DEFAULT pg_current_xact_id(),
    UNIQUE (space_id, id)
);
CREATE UNIQUE INDEX tags_name ON inventory.tags (space_id, normalized_name) WHERE deleted_at IS NULL;
CREATE INDEX tags_sync ON inventory.tags (space_id, sync_xid);

------------------------------------------------------------------------------
-- inventory.item_tags: which tags an item has. One row per pair, live or
-- deleted: adding a tag again revives the row.
------------------------------------------------------------------------------
CREATE TABLE inventory.item_tags (
    id         uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id   uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    item_id    uuid NOT NULL,
    tag_id     uuid NOT NULL,
    created_by uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    version    integer NOT NULL DEFAULT 1,
    sync_xid   xid8 NOT NULL DEFAULT pg_current_xact_id(),
    UNIQUE (space_id, id),
    UNIQUE (space_id, item_id, tag_id),
    FOREIGN KEY (space_id, item_id) REFERENCES inventory.items (space_id, id)
        DEFERRABLE INITIALLY IMMEDIATE,
    FOREIGN KEY (space_id, tag_id) REFERENCES inventory.tags (space_id, id)
        DEFERRABLE INITIALLY IMMEDIATE
);
CREATE INDEX item_tags_by_tag ON inventory.item_tags (space_id, tag_id) WHERE deleted_at IS NULL;
CREATE INDEX item_tags_sync ON inventory.item_tags (space_id, sync_xid);

------------------------------------------------------------------------------
-- inventory.item_photos: pictures of an item. The bytes are core.files rows
-- (the full picture and a 320 px thumbnail); file_id is NULL until the bytes
-- of an imported photo arrive.
------------------------------------------------------------------------------
CREATE TABLE inventory.item_photos (
    id            uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id      uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    item_id       uuid NOT NULL,
    file_id       uuid,
    thumb_file_id uuid,
    position      integer NOT NULL DEFAULT 0,
    width         integer CHECK (width IS NULL OR width > 0),
    height        integer CHECK (height IS NULL OR height > 0),
    byte_size     bigint CHECK (byte_size IS NULL OR byte_size >= 0),
    created_by    uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    deleted_at    timestamptz,
    version       integer NOT NULL DEFAULT 1,
    sync_xid      xid8 NOT NULL DEFAULT pg_current_xact_id(),
    UNIQUE (space_id, id),
    FOREIGN KEY (space_id, item_id) REFERENCES inventory.items (space_id, id)
        DEFERRABLE INITIALLY IMMEDIATE,
    FOREIGN KEY (space_id, file_id) REFERENCES core.files (space_id, id)
        ON DELETE SET NULL (file_id) DEFERRABLE INITIALLY IMMEDIATE,
    FOREIGN KEY (space_id, thumb_file_id) REFERENCES core.files (space_id, id)
        ON DELETE SET NULL (thumb_file_id) DEFERRABLE INITIALLY IMMEDIATE
);
CREATE INDEX item_photos_by_item ON inventory.item_photos (space_id, item_id, position);
CREATE INDEX item_photos_sync ON inventory.item_photos (space_id, sync_xid);

-- A photo's files live as long as the photo row: when the row goes for good
-- (the purge, as the system identity), its files are soft-deleted and the
-- files GC removes them 30 days later. A plain trigger: it runs as the
-- deleting person, under core.files' own write policy.
CREATE FUNCTION inventory.item_photos_release_files() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    UPDATE core.files SET deleted_at = now()
     WHERE id IN (OLD.file_id, OLD.thumb_file_id) AND deleted_at IS NULL;
    RETURN NULL;
END
$$;

------------------------------------------------------------------------------
-- inventory.qr_bindings: a printed label's token, bound to a container.
-- The label's payload is inventory://c/<token>, as today.
------------------------------------------------------------------------------
CREATE TABLE inventory.qr_bindings (
    id           uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id     uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    token        text NOT NULL CHECK (token ~ '^[0-9a-f]{32}$'),
    container_id uuid NOT NULL,
    created_by   uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    deleted_at   timestamptz,
    version      integer NOT NULL DEFAULT 1,
    sync_xid     xid8 NOT NULL DEFAULT pg_current_xact_id(),
    UNIQUE (space_id, id),
    FOREIGN KEY (space_id, container_id) REFERENCES inventory.containers (space_id, id)
        DEFERRABLE INITIALLY IMMEDIATE
);
CREATE UNIQUE INDEX qr_token ON inventory.qr_bindings (space_id, token) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX qr_one_per_container ON inventory.qr_bindings (space_id, container_id)
    WHERE deleted_at IS NULL;
CREATE INDEX qr_by_token ON inventory.qr_bindings (token) WHERE deleted_at IS NULL;
CREATE INDEX qr_bindings_sync ON inventory.qr_bindings (space_id, sync_xid);

------------------------------------------------------------------------------
-- inventory.departures: rows that left a space (moved to another one). The
-- row is in the OLD space, so people who only see that space drop the moved
-- row from their cache. Never soft-deleted; pruned after 30 days by the
-- inventory.prune_departures job.
------------------------------------------------------------------------------
CREATE TABLE inventory.departures (
    id             uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id       uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    entity         text NOT NULL
                   CHECK (entity IN ('place', 'container', 'item', 'item_tag', 'photo', 'qr_binding')),
    entity_id      uuid NOT NULL,
    entity_version integer NOT NULL,
    created_by     uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    deleted_at     timestamptz CHECK (deleted_at IS NULL),
    version        integer NOT NULL DEFAULT 1 CHECK (version = 1),
    sync_xid       xid8 NOT NULL DEFAULT pg_current_xact_id(),
    UNIQUE (space_id, id)
);
CREATE INDEX departures_sync ON inventory.departures (space_id, sync_xid);
CREATE INDEX departures_age ON inventory.departures (created_at);

------------------------------------------------------------------------------
-- Triggers and row-level security, the same for every table.
------------------------------------------------------------------------------
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['places', 'containers', 'items', 'tags', 'item_tags', 'item_photos', 'qr_bindings']
    LOOP
        EXECUTE format('CREATE TRIGGER %I BEFORE UPDATE ON inventory.%I '
                       'FOR EACH ROW EXECUTE FUNCTION core.touch_versioned()', t || '_touch', t);
    END LOOP;
    FOREACH t IN ARRAY ARRAY['places', 'containers', 'items', 'tags', 'item_tags', 'item_photos', 'qr_bindings', 'departures']
    LOOP
        EXECUTE format('CREATE TRIGGER %I BEFORE INSERT OR UPDATE ON inventory.%I '
                       'FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by()', t || '_created_by', t);
        EXECUTE format('CREATE TRIGGER %I BEFORE INSERT OR UPDATE ON inventory.%I '
                       'FOR EACH ROW EXECUTE FUNCTION inventory.stamp_sync_xid()', t || '_sync', t);
    END LOOP;
END
$$;

CREATE TRIGGER item_photos_release_files AFTER DELETE ON inventory.item_photos
    FOR EACH ROW EXECUTE FUNCTION inventory.item_photos_release_files();

-- Written out per table (not in the loop above) so the structural checks in
-- crates/testkit/tests/architecture.rs can read them.
ALTER TABLE inventory.places ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.places FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.places FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.places FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.places TO thuis_app;

ALTER TABLE inventory.containers ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.containers FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.containers FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.containers FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.containers TO thuis_app;

ALTER TABLE inventory.items ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.items FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.items FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.items FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.items TO thuis_app;

ALTER TABLE inventory.tags ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.tags FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.tags FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.tags FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.tags TO thuis_app;

ALTER TABLE inventory.item_tags ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.item_tags FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.item_tags FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.item_tags FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.item_tags TO thuis_app;

ALTER TABLE inventory.item_photos ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.item_photos FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.item_photos FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.item_photos FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.item_photos TO thuis_app;

ALTER TABLE inventory.qr_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.qr_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.qr_bindings FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.qr_bindings FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.qr_bindings TO thuis_app;

ALTER TABLE inventory.departures ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.departures FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.departures FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.departures FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.departures TO thuis_app;

------------------------------------------------------------------------------
-- Linkable records (core.entity_links): a return case may later point at the
-- item that goes back.
------------------------------------------------------------------------------
INSERT INTO core.entity_kinds (kind, table_name, read_permission, write_permission) VALUES
    ('inventory.item', 'inventory.items', 'inventory.read', 'inventory.write'),
    ('inventory.container', 'inventory.containers', 'inventory.read', 'inventory.write');
