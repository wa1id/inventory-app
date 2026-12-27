# inventory: places, containers, items (`modules/inventory`, package `thuis-inventory`)

What the household has and where it is: **places** (rooms, "Garage"),
**containers** in them (a box with a QR label and a short code), **items**
in containers (name, category, quantity, notes, tags, photos). Each lives
in a Thuis **space**: someone's personal space or a shared one ("Home").
The iPhone app keeps a **read cache** of everything it may see and syncs it
with the protocol below; writes go through the REST endpoints.

This contract also covers the three **imports** of today's data and the
**recognize** module (photo in, suggestion out).

Words: today's app calls a room a "space"; in Thuis a space is the sharing
unit, so today's spaces become **places**. Today's "Drop zone" (unsorted
items) becomes one drop-zone place and container **per space**.

## Module

* Key `inventory`; `InventoryModule` (unit struct); routes under
  `/api/v1/inventory`; migrations 3000-3999.
* Manifest: title "Inventory" / "Inventaris" (by `cx.locale`), icon
  `shippingbox`, order 10, `home_card: true`.
* Permissions: `inventory.read` ("See the inventory"), `inventory.write`
  ("Change the inventory"). Presets: README.
* Every read checks `inventory.read` and viewer access to the row's space;
  every write checks `inventory.write` and editor access
  (`authz::require(.., Some("inventory.write"), space_id, Access::Write)`).
  Cross-space endpoints (lists, search, sync) check the permission with
  `actor.require_permission` and let row-level security pick the rows.
  `authz::require` returns `AllowedViaAdmin` for the admin; pass the
  decision to `audit::record(..).via(&decision)`.
* Jobs: `inventory.prune_departures`, `10 4 * * *`, as the system: `DELETE
  FROM inventory.departures WHERE created_at < now() - interval '30 days'`.
  `inventory.prune_request_keys`, `20 4 * * *`, as the system: deletes
  `inventory.request_keys` older than 30 days ("Idempotency-Key").
* Entity kinds (in migration 3000, for links): `('inventory.item',
  'inventory.items', 'inventory.read', 'inventory.write')`,
  `('inventory.container', 'inventory.containers', 'inventory.read',
  'inventory.write')`.

## Tables (migrations 3000-3999)

`3000_inventory_core.sql` creates everything below; later files only add.

### Extension

```sql
-- pg_trgm is a trusted extension (PostgreSQL 13+): the database owner may
-- create it without superuser. Migrations run as thuis_owner, which owns
-- every Thuis database (initdb 02, testkit, dev-db), so no initdb change and
-- no manual step on the NAS. IF NOT EXISTS: a hand-made install is fine.
CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;
```

Only `pg_trgm` is needed. Dutch full-text search uses the built-in
`pg_catalog.dutch` configuration. Accents are folded **in Rust** (see
"Search"), so `unaccent` is not needed. (If a later migration wants
`unaccent`, it is trusted too and is created the same way.)

A trusted extension's functions belong to the bootstrap superuser, not
`thuis_owner`; the catalog test (`crates/db/tests/catalog.rs`) skips
extension members (`pg_depend.deptype = 'e'`) in its ownership check.

### Columns every table has

```sql
    id         uuid PRIMARY KEY DEFAULT uuidv7(),   -- imports keep today's v4 ids
    space_id   uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    created_by uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    version    integer NOT NULL DEFAULT 1,
    sync_xid   xid8 NOT NULL DEFAULT pg_current_xact_id(),  -- see "Sync"
    UNIQUE (space_id, id)
```

and these triggers and policies (the CONVENTIONS template):

```sql
CREATE FUNCTION inventory.stamp_sync_xid() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.sync_xid := pg_current_xact_id();   -- the top-level transaction, also in savepoints
    RETURN NEW;
END $$;

-- inventory.touch_versioned (migration 3002; 3000 used core.touch_versioned):
-- updated_at := greatest(now(), NEW.updated_at), never back; version + 1.
CREATE TRIGGER <t>_touch      BEFORE UPDATE           ON inventory.<t> FOR EACH ROW EXECUTE FUNCTION inventory.touch_versioned();
CREATE TRIGGER <t>_created_by BEFORE INSERT OR UPDATE ON inventory.<t> FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();
CREATE TRIGGER <t>_sync       BEFORE INSERT OR UPDATE ON inventory.<t> FOR EACH ROW EXECUTE FUNCTION inventory.stamp_sync_xid();
CREATE INDEX <t>_sync ON inventory.<t> (space_id, sync_xid);
ALTER TABLE inventory.<t> ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.<t> FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read  ON inventory.<t> FOR SELECT USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.<t> FOR ALL USING (core.can_access(space_id, true))
                                                     WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.<t> TO thuis_app;
```

**Every same-space foreign key below is composite and `DEFERRABLE
INITIALLY IMMEDIATE`**: moves between spaces and imports run `SET
CONSTRAINTS ALL DEFERRED` and change parents and children in any order,
checked at commit. Default action (`NO ACTION`): a space delete cascades
through `space_id` everywhere, and the purge keeps a row that live rows
still reference.

`created_by`: imports set it explicitly (the person importing; for the CLI
see below). The admin and the system identity may, so the trigger allows
it.

### `inventory.places`

| Column | Type | Rules |
|---|---|---|
| (common) | | |
| `name` | `text NOT NULL` | `char_length(btrim(name)) BETWEEN 1 AND 80` |
| `icon` | `text NOT NULL DEFAULT 'cube'` | 1-64 characters (an SF Symbol name or an emoji, as today) |
| `color` | `text NOT NULL DEFAULT '#5B8DEF'` | `color ~ '^#[0-9A-Fa-f]{6}$'` |
| `kind` | `text NOT NULL DEFAULT 'normal'` | `IN ('normal', 'drop_zone')` |
| `search_doc` | `text NOT NULL DEFAULT ''` | normalised name (see "Search"); written by Rust |

Indexes: `places_one_drop_zone UNIQUE (space_id) WHERE kind = 'drop_zone'
AND deleted_at IS NULL`; `places_search USING gin (search_doc
gin_trgm_ops)`; `places_sync`.

### `inventory.containers`

| Column | Type | Rules |
|---|---|---|
| (common) | | |
| `place_id` | `uuid NOT NULL` | `FOREIGN KEY (space_id, place_id) REFERENCES inventory.places (space_id, id) DEFERRABLE` |
| `name` | `text` | NULL or 1-80 characters after trim |
| `visual_type` | `text NOT NULL DEFAULT 'box'` | `IN ('box', 'drawer', 'shelf', 'cabinet', 'bin', 'bag', 'crate', 'other')` |
| `short_code` | `text NOT NULL` | `short_code ~ '^[A-Z0-9-]{3,16}$'` (today: `BOX-7K2P`; drop zone `DROP-ZONE`) |
| `kind` | `text NOT NULL DEFAULT 'normal'` | `IN ('normal', 'drop_zone')` |
| `search_doc` | `text NOT NULL DEFAULT ''` | normalised name and the short code with and without dashes |

Indexes: `containers_short_code UNIQUE (space_id, short_code) WHERE
deleted_at IS NULL`; `containers_one_drop_zone UNIQUE (space_id) WHERE kind
= 'drop_zone' AND deleted_at IS NULL`; `containers_by_place (space_id,
place_id)`; `containers_search USING gin (search_doc gin_trgm_ops)`;
`containers_sync`.

New short codes: prefix by visual type (`box` BOX, `drawer` DRW, `shelf`
SHF, `cabinet` CAB, `bin` BIN, `bag` BAG, `crate` CRT, `other` CTR), a dash
and 4 characters from `23456789ABCDEFGHJKLMNPQRSTUVWXYZ` (as today). Unique
per space among live containers; retry on 23505 (at most 8 tries). A code
never changes when the visual type changes. Codes are compared after
upper-casing and removing spaces and dashes.

### `inventory.items`

| Column | Type | Rules |
|---|---|---|
| (common) | | |
| `container_id` | `uuid NOT NULL` | `FOREIGN KEY (space_id, container_id) REFERENCES inventory.containers (space_id, id) DEFERRABLE` |
| `name` | `text NOT NULL` | at most 200 characters, trimmed; `''` is an item without a name yet (today's quick snaps, written before recognition answers) |
| `category` | `text` | NULL or 1-80 |
| `quantity` | `integer NOT NULL DEFAULT 1` | `BETWEEN 0 AND 9999` |
| `notes` | `text` | NULL or at most 4000 |
| `search_doc` | `text NOT NULL DEFAULT ''` | normalised name, category and tag names; written by Rust on every change of these |
| `search_vector` | `tsvector GENERATED ALWAYS AS (to_tsvector('pg_catalog.dutch'::regconfig, search_doc)) STORED` | |

Indexes: `items_by_container (space_id, container_id) WHERE deleted_at IS
NULL`; `items_recent (space_id, created_at DESC) WHERE deleted_at IS NULL`;
`items_search_trgm USING gin (search_doc gin_trgm_ops)`; `items_search_fts
USING gin (search_vector)`; `items_sync`.

### `inventory.tags`

One set **per space** (today there is one set per database).

| Column | Type | Rules |
|---|---|---|
| (common) | | |
| `name` | `text NOT NULL` | 1-40 characters after trim, as typed |
| `normalized_name` | `text NOT NULL` | 1-40; lower case, accents folded, spaces collapsed (Rust) |

Index: `tags_name UNIQUE (space_id, normalized_name) WHERE deleted_at IS
NULL`; `tags_sync`.

### `inventory.item_tags`

| Column | Type | Rules |
|---|---|---|
| (common) | | new rows get `uuidv7()`; today's link rows have no id |
| `item_id` | `uuid NOT NULL` | `FOREIGN KEY (space_id, item_id) REFERENCES inventory.items (space_id, id) DEFERRABLE` |
| `tag_id` | `uuid NOT NULL` | `FOREIGN KEY (space_id, tag_id) REFERENCES inventory.tags (space_id, id) DEFERRABLE` |

`UNIQUE (space_id, item_id, tag_id)` over live and deleted rows: adding a
tag again revives the row (`INSERT .. ON CONFLICT (space_id, item_id,
tag_id) DO UPDATE SET deleted_at = NULL`). At most 30 live tags per item.
Index `item_tags_sync`.

### `inventory.item_photos`

| Column | Type | Rules |
|---|---|---|
| (common) | | |
| `item_id` | `uuid NOT NULL` | `FOREIGN KEY (space_id, item_id) REFERENCES inventory.items (space_id, id) DEFERRABLE` |
| `file_id` | `uuid` | the full picture; NULL until the bytes arrive (imports). `FOREIGN KEY (space_id, file_id) REFERENCES core.files (space_id, id) ON DELETE SET NULL (file_id) DEFERRABLE` |
| `thumb_file_id` | `uuid` | the thumbnail (320 px); NULL when none. Same FK shape, `SET NULL (thumb_file_id)` |
| `position` | `integer NOT NULL DEFAULT 0` | order on the item; the lowest is the cover; ties by `created_at`, then `id` |
| `width`, `height` | `integer` | NULL or > 0; from the upload (`core.files`), or declared by an import until then |
| `byte_size` | `bigint` | NULL or >= 0; same |

At most 20 live photos per item. Indexes `item_photos_by_item (space_id,
item_id, position)`, `item_photos_sync`.

**A photo's files live as long as the photo row**: an `AFTER DELETE`
trigger on `inventory.item_photos` soft-deletes `OLD.file_id` and
`OLD.thumb_file_id` in `core.files` (`UPDATE core.files SET deleted_at =
now() WHERE id IN (..) AND deleted_at IS NULL`; plain trigger, no `SECURITY
DEFINER`; the purge that hard-deletes photo rows acts as the system
identity, which passes the files write policy). The files GC removes them
30 days later. Deleting a photo through the API only soft-deletes the photo
row, so it can be restored with its item. Photo files appear in the
space's `GET /api/v1/files` list like any other file.

Today's `uri`, `thumb_uri` and `remote_synced_at` columns are not kept.

### `inventory.qr_bindings`

| Column | Type | Rules |
|---|---|---|
| (common) | | |
| `token` | `text NOT NULL` | `token ~ '^[0-9a-f]{32}$'` (128 bits, lower-case hex, as today) |
| `container_id` | `uuid NOT NULL` | `FOREIGN KEY (space_id, container_id) REFERENCES inventory.containers (space_id, id) DEFERRABLE` |

Indexes: `qr_token UNIQUE (space_id, token) WHERE deleted_at IS NULL`;
`qr_one_per_container UNIQUE (space_id, container_id) WHERE deleted_at IS
NULL`; `qr_by_token (token) WHERE deleted_at IS NULL` (resolving across
spaces); `qr_bindings_sync`. A label's payload is `inventory://c/<token>`,
unchanged, so printed labels keep working.

### `inventory.departures`

Rows that **left** a space (moved to another space). People who only see
the old space must drop them from their cache; see "Sync".

| Column | Type | Rules |
|---|---|---|
| (common) | | `space_id` is the **old** space; `deleted_at` always NULL; `version` always 1 |
| `entity` | `text NOT NULL` | `IN ('place', 'container', 'item', 'item_tag', 'photo', 'qr_binding')` |
| `entity_id` | `uuid NOT NULL` | |
| `entity_version` | `integer NOT NULL` | the row's version **after** the move |

Indexes `departures_sync`, `departures_age (created_at)`. Pruned after 30
days by `inventory.prune_departures`.

### `inventory.request_keys`

Migration 3003. The `Idempotency-Key`s of item and photo creates (see
"Idempotency-Key"): what was asked and the first answer. Bookkeeping, not
inventory: no `updated_at`, `deleted_at`, `version` or `sync_xid` (never
synced, never purged by `system.purge`, never changed after its
transaction).

| Column | Type | Rules |
|---|---|---|
| `id` | `uuid` | `uuidv7()` |
| `space_id` | `uuid NOT NULL` | the space of what was made; `ON DELETE CASCADE` |
| `idempotency_key` | `text NOT NULL` | 1-200 visible ASCII (`^[!-~]{1,200}$`) |
| `operation` | `text NOT NULL` | `item_create` or `photo_create` |
| `request_sha256` | `bytea NOT NULL` | 32 bytes: the request as checked |
| `entity_id` | `uuid` | the item or photo made |
| `response_status` | `smallint` | 201 |
| `response_version` | `integer` | for the `ETag` |
| `response_body` | `text` | the response body, byte for byte |
| `created_by`, `created_at` | | as everywhere (`core.stamp_created_by()`) |

The four answer columns are all NULL (claimed, in the making transaction)
or all set (`request_keys_answer`). `request_keys_per_person UNIQUE
(created_by, idempotency_key)`: per person, not per space, as printing's
`print_jobs` (a person can only ever meet their own keys); index
`request_keys_age (created_at)`. RLS: `by_space_read` /
`by_space_write`. Pruned after 30 days by `inventory.prune_request_keys`.

### Drop zone

Each space has at most one live drop-zone place (`kind = 'drop_zone'`,
name "Drop zone", icon `tray`, color `#0F9BB0`) with one live drop-zone
container (`kind = 'drop_zone'`, short code `DROP-ZONE`, visual type
`other`). Created on first need (an unsorted item, an import), in the same
transaction, `INSERT .. ON CONFLICT DO NOTHING` on the partial unique
indexes, then select. The apps show their own localised name for
`kind = 'drop_zone'`. A drop-zone place or container cannot be renamed,
deleted, moved or get a QR label (409); items move in and out freely.

## From today's SQLite to these tables

Today's schema (`src/db/migrations.ts`, the same in the household server
and the native app, versions 1-7; the earlier app and the household server
are in commit `65c185d`, the last before they left the repository):

| Today | Thuis | Notes |
|---|---|---|
| `spaces` (id, name, icon, color, kind `normal`/`system`, created_at ms, updated_at ms) | `inventory.places` + `space_id` (the import's target space) | `kind = 'system'` is the drop zone: id `drop-zone-space` maps to the target space's drop-zone place, its fields are not imported |
| `containers` (id, space_id, name, visual_type, short_code UNIQUE, kind) | `inventory.containers` (`place_id` = today's `space_id`) | short codes kept; a clash with another live container in the target space gets a new code (reported). Id `drop-zone` (kind `system`) maps to the target's drop-zone container |
| `items` (id, container_id, name, category, quantity, notes, search_text) | `inventory.items` | `search_text` dropped; `search_doc` rebuilt |
| `item_photos` (id, item_id, uri, width, height, byte_size, created_at, remote_synced_at, thumb_uri) | `inventory.item_photos` | `file_id`/`thumb_file_id` from uploaded bytes (`core.files`); `position` by `created_at` order |
| `tags` (id, name, normalized_name UNIQUE, created_at) | `inventory.tags`, one set per space | an existing live tag with the same `normalized_name` in the target space is reused (the import's tag id maps to it) |
| `item_tags` (item_id, tag_id) | `inventory.item_tags` with a new id | |
| `qr_bindings` (id, token UNIQUE, container_id) | `inventory.qr_bindings` | same ids, same tokens |
| `sync_deletions` (photo_id, deleted_at) | not imported | replaced by `deleted_at` tombstones and the sync protocol |

* **Ids are kept** (UUID v4 today) so QR labels, links and the app's cache
  keep working. The `id` primary key is global: an id that already exists
  **in another space** (visible or not) is skipped and reported
  (`elsewhere`), as are its children. New rows get `uuidv7()`.
* Times: milliseconds since the epoch become `timestamptz`; `created_at`
  and `updated_at` are kept on insert, and `updated_at` on update (the
  touch trigger keeps the later of it and now); at most 5 minutes ahead
  of the server ("Rules for every row").
* Text is trimmed and cut to the column limits; a row that still breaks a
  rule (an empty name) is skipped with reason `invalid`.

## API rules (all endpoints)

* Base path `/api/v1/inventory`. JSON, snake_case, RFC 3339 times. Auth:
  bearer or session cookie (the kernel's `Auth` extractor).
* **Versions and If-Match.** Every row has `version` (starts at 1, +1 on
  every update, including moves and soft deletes). GET of one row and
  every write response send `ETag: "<version>"`. `PATCH`, `DELETE` and the
  `move` and `restore` actions **require** `If-Match: "<version>"`.
  Exceptions, each with its own rule instead: `PUT /photos/{id}/content`
  and `/thumbnail` (see "Photos"), `POST`/`DELETE /containers/{id}/qr`
  and `POST /qr/bindings` (a binding is replaced, never edited):
  * missing: **428** `precondition_required`;
  * malformed: **422** `invalid`;
  * the row exists but has another version: **412** with the standard
    problem body
    ```json
    {"type": "/problems/precondition-failed", "title": "Changed by someone else",
     "status": 412, "detail": "Someone else changed this item. Reload it and try again.",
     "code": "precondition_failed"}
    ```
    The client refetches (`GET`) or syncs and shows the newer row; it never
    retries blindly;
  * the row is gone or not visible: **404**.
  The update itself is `UPDATE .. WHERE id = $1 AND version = $2 AND
  deleted_at IS NULL RETURNING ..`; on no row, a second query tells 412
  from 404 (the kernel's `IfMatch` docs show the pattern).
* Errors are problem documents (`application/problem+json`): 401, 403
  (missing permission or role; the detail says which), 404, 409 (a rule
  about other rows: drop zone, a photo that already has a picture, a
  container whose place is deleted), 412, 413, 415, 422 (the detail names
  the field and the rule), 428, 503 (`40001` serialization; retry).
* Lists use the kernel's `PageQuery` (`?limit=1..200`, default 50,
  `&after=<id>`) and `Page<T>` (`items`, `next_after`), ordered by `id`.
  Cross-space lists take `ScopeQuery` (`?scope=mine|shared|all`; absent =
  your personal space and the shared ones) and an optional `space_id`
  filter. Lists show live rows only; sync shows tombstones.
* Text input is trimmed; an empty string for an optional field means
  "none" (NULL). PATCH bodies change only the fields present; `clear:
  [..]` lists nullable fields to set to NULL.
* `POST /items` and `POST /items/{item_id}/photos` take an optional
  `Idempotency-Key` header (see "Idempotency-Key"), so a draft sent again
  after a lost answer is not made twice.
* Writes that change rows emit one event per root entity (README) and an
  audit row per action (`inventory.<entity>.<what>`, e.g.
  `inventory.item.moved`, with the space and ids in `details`, never names
  or notes).

## Schemas

Every schema is a named `ToSchema` type. "Row" schemas are what sync sends
and what the REST endpoints embed; they carry tombstones (`deleted_at`).

```text
InventoryPlace        { id, space_id, name, icon, color, kind: InventoryPlaceKind,
                        created_by, created_at, updated_at, deleted_at, version }
InventoryPlaceKind    "normal" | "drop_zone"
InventoryPlaceDetail  InventoryPlace fields + { container_count, item_count }

InventoryContainer    { id, space_id, place_id, name|null, visual_type: InventoryVisualType,
                        short_code, kind: InventoryContainerKind,
                        created_by, created_at, updated_at, deleted_at, version }
InventoryVisualType   "box" | "drawer" | "shelf" | "cabinet" | "bin" | "bag" | "crate" | "other"
InventoryContainerKind "normal" | "drop_zone"
InventoryContainerDetail InventoryContainer fields + { place: InventoryPlaceRef, item_count,
                        qr: InventoryQrBinding|null }

InventoryItem         { id, space_id, container_id, name, category|null, quantity, notes|null,
                        created_by, created_at, updated_at, deleted_at, version }
InventoryItemDetail   InventoryItem fields + { place: InventoryPlaceRef,
                        container: InventoryContainerRef, tags: [InventoryTagRef],
                        photos: [InventoryPhoto] }
InventoryPlaceRef     { id, name, icon, color, kind }
InventoryContainerRef { id, name|null, short_code, visual_type, kind }
InventoryTagRef       { id, name }

InventoryTag          { id, space_id, name, normalized_name, created_by, created_at,
                        updated_at, deleted_at, version }
InventoryItemTag      { id, space_id, item_id, tag_id, created_at, updated_at, deleted_at, version }

InventoryPhoto        { id, space_id, item_id, position, file_id|null, thumb_file_id|null,
                        has_content, mime|null, sha256|null, thumb_sha256|null,
                        width|null, height|null, byte_size|null,
                        created_by, created_at, updated_at, deleted_at, version }
InventoryQrBinding    { id, space_id, token, payload, container_id,
                        created_at, updated_at, deleted_at, version }      // payload "inventory://c/<token>"
InventoryDeparture    { id, space_id, entity: InventoryEntity, entity_id, entity_version, created_at }
InventoryEntity       "place" | "container" | "item" | "item_tag" | "photo" | "qr_binding"
```

`mime`, `sha256` (hex), `width`, `height`, `byte_size` of a photo come from
its `core.files` row when it has content (joined; RLS applies).

## Endpoints

Published operation ids (`inventory_` + what the code writes):

| Method | Path | Operation id | Needs | Request | Response |
|---|---|---|---|---|---|
| GET | `/places` | `inventory_place_list` | read | `?scope&space_id&limit&after` | 200 `Page<InventoryPlaceDetail>` |
| POST | `/places` | `inventory_place_create` | write | `InventoryPlaceCreate {space_id, name, icon?, color?}` | 201 `InventoryPlaceDetail` |
| GET | `/places/{place_id}` | `inventory_place_get` | read | | 200 `InventoryPlaceDetail` |
| PATCH | `/places/{place_id}` | `inventory_place_update` | write, If-Match | `InventoryPlaceUpdate {name?, icon?, color?}` | 200 `InventoryPlaceDetail` |
| DELETE | `/places/{place_id}` | `inventory_place_delete` | write, If-Match | | 204 |
| POST | `/places/{place_id}/restore` | `inventory_place_restore` | write, If-Match | | 200 `InventoryPlaceDetail` |
| GET | `/places/{place_id}/deletion-impact` | `inventory_place_deletion_impact` | read | | 200 `InventoryDeletionImpact {containers, items, photos}` |
| POST | `/places/{place_id}/move` | `inventory_place_move` | write in both spaces, If-Match | `InventoryPlaceMove {space_id}` | 200 `InventoryMoveResult` |
| GET | `/containers` | `inventory_container_list` | read | `?scope&space_id&place_id&limit&after` | 200 `Page<InventoryContainerDetail>` |
| POST | `/containers` | `inventory_container_create` | write | `InventoryContainerCreate {place_id, name?, visual_type?}` | 201 `InventoryContainerDetail` |
| GET | `/containers/{container_id}` | `inventory_container_get` | read | | 200 `InventoryContainerDetail` |
| PATCH | `/containers/{container_id}` | `inventory_container_update` | write, If-Match | `InventoryContainerUpdate {name?, visual_type?, clear?: ["name"]}` | 200 `InventoryContainerDetail` |
| DELETE | `/containers/{container_id}` | `inventory_container_delete` | write, If-Match | | 204 |
| POST | `/containers/{container_id}/restore` | `inventory_container_restore` | write, If-Match | | 200 `InventoryContainerDetail` |
| GET | `/containers/{container_id}/deletion-impact` | `inventory_container_deletion_impact` | read | | 200 `InventoryDeletionImpact` |
| POST | `/containers/{container_id}/move` | `inventory_container_move` | write (both spaces), If-Match | `InventoryContainerMove {place_id}` | 200 `InventoryMoveResult` |
| POST | `/containers/{container_id}/qr` | `inventory_container_qr_create` | write | none | 201 `InventoryQrBinding` (a new token, bound; replaces the container's old binding) |
| DELETE | `/containers/{container_id}/qr` | `inventory_container_qr_delete` | write | | 204 (404 when it has none) |
| GET | `/items` | `inventory_item_list` | read | `?scope&space_id&container_id&unsorted=true&limit&after` | 200 `Page<InventoryItemDetail>` |
| GET | `/items/recent` | `inventory_item_recent` | read | `?scope&limit=1..100` (40) | 200 `InventoryItemList {items: [InventoryItemDetail]}` newest `created_at` first, drop zone included |
| GET | `/items/counts` | `inventory_item_counts` | read | `?scope&space_id` | 200 `InventoryItemCounts {total, unsorted}` |
| POST | `/items` | `inventory_item_create` | write | `InventoryItemCreate`; header `Idempotency-Key` optional | 201 `InventoryItemDetail` (a replay: the first answer, `Idempotent-Replayed: true`) |
| GET | `/items/{item_id}` | `inventory_item_get` | read | | 200 `InventoryItemDetail` |
| PATCH | `/items/{item_id}` | `inventory_item_update` | write, If-Match | `InventoryItemUpdate` | 200 `InventoryItemDetail` |
| DELETE | `/items/{item_id}` | `inventory_item_delete` | write, If-Match | | 204 |
| POST | `/items/{item_id}/restore` | `inventory_item_restore` | write, If-Match | | 200 `InventoryItemDetail` |
| POST | `/items/{item_id}/move` | `inventory_item_move` | write (both spaces), If-Match | `InventoryItemMove {container_id}` | 200 `InventoryItemDetail` |
| GET | `/items/{item_id}/photos` | `inventory_photo_list` | read | | 200 `InventoryPhotoList {photos: [InventoryPhoto]}` (cover first) |
| POST | `/items/{item_id}/photos` | `inventory_photo_create` | write | raw image body, `X-File-Name` optional; header `Idempotency-Key` optional | 201 `InventoryPhoto` (a replay: the first answer, `Idempotent-Replayed: true`) |
| GET | `/photos/{photo_id}` | `inventory_photo_get` | read | | 200 `InventoryPhoto` |
| PATCH | `/photos/{photo_id}` | `inventory_photo_update` | write, If-Match | `InventoryPhotoUpdate {position}` | 200 `InventoryPhoto` |
| DELETE | `/photos/{photo_id}` | `inventory_photo_delete` | write, If-Match | | 204 |
| PUT | `/photos/{photo_id}/content` | `inventory_photo_content_put` | write | raw image body | 200 `InventoryPhoto` |
| PUT | `/photos/{photo_id}/thumbnail` | `inventory_photo_thumbnail_put` | write | raw image body | 200 `InventoryPhoto` |
| GET | `/tags` | `inventory_tag_list` | read | `?scope&space_id&limit&after` | 200 `Page<InventoryTag>` |
| POST | `/tags` | `inventory_tag_create` | write | `InventoryTagCreate {space_id, name}` | 201 `InventoryTag` (200 with the existing tag when the name exists) |
| PATCH | `/tags/{tag_id}` | `inventory_tag_update` | write, If-Match | `InventoryTagUpdate {name}` | 200 `InventoryTag` |
| DELETE | `/tags/{tag_id}` | `inventory_tag_delete` | write, If-Match | | 204 |
| POST | `/qr/resolve` | `inventory_qr_resolve` | read | `InventoryQrResolve {payload}` | 200 `InventoryScan` |
| POST | `/qr/bindings` | `inventory_qr_bind` | write | `InventoryQrBind {payload, container_id}` | 201 `InventoryQrBinding` |
| GET | `/search` | `inventory_search_query` | read | `?q&scope&space_id` | 200 `InventorySearchResults` |
| GET | `/sync` | `inventory_sync_pull` | read | `?cursor&page&limit&scope` | 200 `InventorySyncPage` |
| POST | `/imports` | `inventory_import_create` | write | `InventoryImportBundle` (up to 16 MiB) | 200 `InventoryImportReport` |

Photo bytes are downloaded through the kernel: `GET
/api/v1/files/{file_id}/content` (ETag is the SHA-256, `Cache-Control:
private, no-cache`). The app caches by `sha256`.

### Request bodies

```text
InventoryItemCreate { space_id?: uuid, container_id?: uuid, name?, category?, quantity? (1),
                      notes?, tags?: [string] }
    container_id absent: the item goes to the drop zone of space_id (both absent: 422).
    name absent: an item without a name yet (''); an empty or blank name is 422, as today.
    tags: names; each is found by normalized_name in the item's space or created.
InventoryItemUpdate { name?, category?, quantity?, notes?, tags?: [string] (replaces the set),
                      clear?: [InventoryItemField] }       InventoryItemField "category" | "notes"
InventoryContainerUpdate { name?, visual_type?, clear?: [InventoryContainerField] }  "name"
InventoryMoveResult { moved: InventoryMoveCounts {places, containers, items, photos, qr_bindings},
                      short_codes_changed: [InventoryShortCodeChange {container_id, old, new}] }
InventoryQrResolve  { payload: string }   // what the camera read
InventoryQrBind     { payload: string, container_id: uuid }
InventoryScan       { outcome: InventoryScanOutcome, token|null,
                      container: InventoryContainerDetail|null, also_bound_in: [uuid] }
InventoryScanOutcome "bound" | "unknown" | "invalid"
```

### Behaviour notes

* **Create item**: one transaction for the item, its tags (found or
  created) and its `search_doc`. Photos follow with `inventory_photo_create`
  (the app shows the item at once and uploads in the background).
* **Delete** is soft and cascades with **the same `deleted_at`**: a place
  takes its containers, their items, item tags, photos and QR bindings; a
  container its items (and theirs) and binding; an item its item tags and
  photos; a tag its item tags (and rewrites the items' `search_doc`).
  **Restore** (of a deleted row; a live one is 404) brings back the row and the children that carry exactly its
  `deleted_at`. Restoring a child of a deleted parent is 409 ("Restore the
  container first"); a restored container whose short code is taken gets a
  new one; a restored QR binding whose token is now taken stays deleted.
* Single-row GETs return soft-deleted rows too (with `deleted_at`), so the
  app can offer undo; lists show live rows only.
* The drop zone takes no containers: creating or moving a container into
  the drop-zone place is 409, like renaming, deleting, moving or labelling
  the drop zone itself.
* Deleting a place or container that holds things needs no extra flag;
  the app shows `deletion-impact` first, as today.
* `item_list` with `unsorted=true` lists drop-zone items; `item_counts`
  counts live items and those in drop zones.

## Idempotency-Key

`inventory_item_create` and `inventory_photo_create` take an optional
`Idempotency-Key` header, as printing's `POST /printing/jobs` and returns'
print do: the app sends a new random value (a UUID) with each draft and
the same value when it sends that draft again after a lost answer or a
crash (iPhone docs, cache-and-sync.md, "Sending a draft"). Without the
header a create is as it always was. Code: `modules/inventory/src/request_keys.rs`.

* **Key**: 1-200 visible ASCII characters (surrounding spaces are
  trimmed). Otherwise 422 `invalid`, reason `inventory.key_invalid`,
  `params.field` = `Idempotency-Key`, `params.max` = `200`. Checked before
  anything else, with `inventory.write` (403 without it).
* **Per person and key**: another person's key with the same value is
  unrelated. A key means one request of one person, whatever it made;
  using a key for an item create and then for a photo (or the other way)
  is "another request".
* **Same request** (the same operation and, once checked, the same
  fields: `container_id`, `space_id`, the trimmed `name`, `category`,
  `quantity` (1 when absent), `notes`, the tag names after
  de-duplication; for a photo the item, the `X-File-Name` and the
  picture's SHA-256): the **first answer** again, byte for byte: the same
  status (201), body and `ETag`, plus `Idempotent-Replayed: true`. Nothing
  is made, audited or announced. This holds after the item or photo was
  changed or deleted (a soft-deleted row is still visible): the answer
  says what the request made; `GET` (or sync) says what it is now.
* **Another request under the key**: 422 `invalid`, reason
  `inventory.key_reused`, `params.field` = `Idempotency-Key`; nothing is
  made. The app sends a new key.
* **A key whose item or photo the person can no longer see** (it moved
  to a space they cannot see): 409 `conflict`, reason
  `inventory.key_reused`. When the person lost the space the key was used
  in (they left it, it was deleted), the key is out of their sight too:
  the request is checked as a new one and refused there (404 for a
  container or item they cannot see), and a request for somewhere they can
  still write is 409 `inventory.key_reused`. This is printing's rule: a
  key never tells anything about a space the person cannot see.
* **When the key is taken**: in the transaction that makes the row, after
  the request's checks and, for a photo, after every byte arrived. A
  request that fails before (a refusal, an upload cut off: 422, an empty
  body: 422, not a picture: 415, too large: 413) takes nothing, and the
  same key may be sent again. For a photo, the body is read (and hashed)
  before a replay too: a replay whose upload is cut off is refused as an
  upload (422) and leaves the first answer in place. The checks after the
  upload (the item still live, the 20-photo limit) come after the key, so
  a request that ran alongside the first one answers with it rather than
  meeting the photo the first one added.
* **At the same time**: a second request with the key while the first is
  still running waits for it (the unique index) and then answers as
  above: one item or photo either way.
* **Expiry**: a key counts for **30 days** from its first use. After that
  the same key makes a new item or photo (and is taken again); the
  `inventory.prune_request_keys` job deletes keys older than 30 days every
  night at 04:20. A soft-deleted item or photo is purged after 30 days
  too, so a replay never meets a purged row.

Reasons (contracts README, "Reasons on problems"): `inventory.key_invalid`
(422), `inventory.key_reused` (422 another request; 409 something you can
no longer see).

## Photos

* **Upload** (`inventory_photo_create`): the raw image in the body
  (`Content-Type` `image/jpeg`, `image/png`, `image/webp` or `image/heic`;
  the kernel files store sniffs and decides), at most **10 MiB**; the app
  sends its usual full picture (longest side 1400 px). Check write access
  **before** reading the body (`files::check_upload`), then
  `FileStore::stage` the stream, `files::create` in the item's space,
  insert the photo row (`position` = max + 1) in the same transaction. Not
  an image: 415. Over 20 photos: 409. The response has `has_content:
  true`, no thumbnail yet. With an `Idempotency-Key`, the key is taken
  only once every byte arrived ("Idempotency-Key").
* **Thumbnail** (`inventory_photo_thumbnail_put`): 320 px (the app makes
  it; the server does not decode WebP or HEIC), at most **1 MiB**, same
  types; replaces an earlier thumbnail (the old file row is soft-deleted).
  Without a thumbnail, clients show the full picture.
* **Content for imported photos** (`inventory_photo_content_put`): import
  rows arrive without bytes (`has_content: false`). PUT sets them once:
  * no content yet: store, set `file_id` (and `width`/`height`/`byte_size`
    from the file), 200;
  * same SHA-256 already: 200, nothing changes (idempotent re-runs);
  * different content: **409** "This photo already has a picture". A new
    picture is a new photo (as today: "replace" = add a new photo, delete
    the old one).
  No If-Match: the rule above is the concurrency control.
* **Reorder** (`inventory_photo_update`): `position` is any integer; the
  app writes 0 to make a cover and renumbers others as it likes.
* **Download**: kernel files API, by `file_id` / `thumb_file_id`.

## Moving

* **Within a space**: `item_move` to another container (`container_id`),
  `container_move` to another place (`place_id`). One row changes
  (`version` + 1).
* **Between spaces**: the same endpoints with a target in another space,
  plus `place_move` (`space_id`) for a whole place. Needs
  `inventory.write` and editor access in **both** spaces; one transaction
  with `SET CONSTRAINTS ALL DEFERRED`. Everything below the moved row
  moves with it, **keeping ids**: containers, items (live and deleted),
  item tags, photos, QR bindings. Per moved row: `space_id` set to the
  target, `version` + 1, and a `departures` row in the old space
  (`entity_version` = the new version).
  * **Tags**: each live item tag points to the target space's tag with the
    same `normalized_name` (created when missing); the old space's tags
    stay. Deleted item tags do not move: they are removed (their tag is in
    the old space) with a departure.
  * **Photos**: for every photo with content, the file is re-created in
    the target space from the same blob (`store.blob_path(hash)` read,
    `stage_bytes`, `files::create`: no extra disk use, the store is
    content-addressed), `file_id`/`thumb_file_id` point to the new rows,
    the old file rows are soft-deleted (`files::delete`). Deleted photos
    move with `file_id`/`thumb_file_id` set to NULL.
  * **QR bindings** keep their token, so labels keep working. If the token
    is already live-bound in the target space, the moved binding is
    soft-deleted (the label then resolves to the target's binding).
  * **Short codes** that clash in the target space get a new code
    (`short_codes_changed` in the result).
  * Limits: at most 5000 rows per move (422 "Too much to move at once;
    move the containers one by one"). Drop zones cannot be moved (409);
    their items can.
* Events: `<entity>.moved` in both spaces (README), one per moved root.

## QR labels

Same tokens and scheme as today.

* **Parse** (`qr_resolve`, `qr_bind`): trim; `inventory://c/<token>` (scheme
  and host case-insensitive) or a bare token; the token must be 32 hex
  characters and is lower-cased. Anything else: outcome `invalid`
  (`qr_bind`: 422).
* **Resolve**: among live bindings of the token **in spaces the person can
  see**, the oldest (`created_at`, then `id`) wins: `outcome: "bound"`
  with the container; `also_bound_in` lists the other visible spaces with
  a live binding of the same token (the app can say "Also linked in
  Home"). None: `outcome: "unknown"` with the token (the app offers "Link
  to a container"). Needs `inventory.read` only.
* **Bind** (`qr_bind`, link a scanned label to a container): in the
  container's space, soft-delete the live binding of that token and the
  live binding of that container (bind replaces on both sides, as today),
  then insert. Drop-zone container: 409.
* **New label** (`container_qr_create`): a new random token (`getrandom`,
  16 bytes, hex), bound as above; the response's `payload` is what the
  label's QR code encodes. Printing QR labels is not part of this wave.
* **Unbind** (`container_qr_delete`): soft-delete the container's live
  binding.

## Search

`GET /search?q=..&scope=..&space_id=..` (`inventory.read`). Same meaning as
today's `src/core/search.ts`, plus Dutch stemming and a "did you mean".

* **Normalising** (Rust, one function used for documents, tags and
  queries): Unicode NFKD, drop combining marks, lower case, collapse
  whitespace (`unicode-normalization` crate).
* **Documents**: `places.search_doc` = name; `containers.search_doc` =
  name, short code, short code without dashes; `items.search_doc` = name,
  name with `- _ / . '` removed, category, tag names. Written in the same
  transaction as every change of those fields (tag renames and deletes
  rewrite the tagged items).
* **Query**: split on anything that is not a letter, digit or dash; trim
  dashes; drop empty; dedupe; at most **12 terms**; `q` at most 200
  characters. No terms: empty results.
* A term **matches an item directly** when `search_doc LIKE '%term%'`
  (trigram index; `%`, `_` and `\` escaped), or the term without dashes
  does, or `search_vector @@ plainto_tsquery('pg_catalog.dutch', term)`
  (stemming: "lampen" finds "lamp"). A term **matches an item's location**
  the same way against its place's or container's `search_doc`.
* **Items**: every term matches directly or through the location; `match_kind`
  is `direct` when all terms match directly, else `location`. Order:
  direct first, then name (case-insensitive), then id. At most **200**.
* **Locations**: places and containers whose own `search_doc` matches every
  term; at most **30**, places first, then by name.
* **Did you mean**: when both lists are empty and a term has 3 or more
  characters, each term is replaced by the most similar word (pg_trgm
  `similarity` >= 0.4) from the words of visible items', tags', places' and
  containers' documents; the joined result, or null.

```text
InventorySearchResults { terms: [string], locations: [InventoryLocationHit],
                         items: [InventoryItemHit], did_you_mean: string|null }
InventoryLocationHit   { kind: "place"|"container", id, space_id, title, subtitle|null,
                         short_code|null, item_count }       // subtitle: a container's place name
InventoryItemHit       { id, space_id, container_id, name, category|null, quantity,
                         match_kind: "direct"|"location", place_name, container_name|null,
                         container_short_code, cover: InventoryPhoto|null }
```

## Sync (the app's read cache)

The app keeps every inventory row it may see (default scope: personal +
shared; the admin may sync `scope=all`) in its local database and pulls
changes with `GET /api/v1/inventory/sync`. The protocol is correct under
concurrent transactions; it does not rely on clocks.

### Change tracking

Every synced table (`places`, `containers`, `tags`, `items`, `item_tags`,
`item_photos`, `qr_bindings`, `departures`) has `sync_xid xid8`, set by the
`stamp_sync_xid` trigger to the writing transaction's id on every insert
and update (soft deletes, restores and moves are updates). Indexed with
`space_id`.

Why not `updated_at`: a transaction that started earlier can commit later
with an older timestamp and be missed forever. Transaction ids fix this
with the snapshot's `xmin`: every transaction with an id below `xmin` had
finished when the snapshot was taken, so anything committed later has an
id `>= xmin`.

### Cursor

Opaque to clients: base64url (no padding) of JSON

```json
{"v": 1, "x": "<xid8 as decimal>", "s": ["<space id>", ".."], "q": "default", "d": 16384, "t": "<RFC 3339>"}
```

`x`: `pg_snapshot_xmin(pg_current_snapshot())` of the **first page's**
transaction; `s`: the spaces the cursor covers (sorted); `q`: the scope;
`d`: the database's `oid` (detects a restore into a new database); `t`:
when issued. No signature: a forged cursor can only make the server send
more rows the person may see anyway (row-level security decides). Page
tokens are checked on every page for the same reason they are unsigned:
the server never trusts their time, table, size or spaces (below).

### Request and response

`GET /sync?cursor=<c>&limit=<n>&scope=<s>` starts a sync (`cursor` absent:
everything). Further pages: `GET /sync?page=<p>` with the previous
response's `next_page` (other parameters are taken from the token).
`limit` 1-1000 rows per page across all tables, default **500**.

```text
InventorySyncPage {
  reset: bool,                    // first page only: true = drop the whole cache first
  dropped_space_ids: [uuid],      // drop every cached row of these spaces (first page, or lost mid-sync)
  places: [InventoryPlace], containers: [InventoryContainer], tags: [InventoryTag],
  items: [InventoryItem], item_tags: [InventoryItemTag], photos: [InventoryPhoto],
  qr_bindings: [InventoryQrBinding], departures: [InventoryDeparture],
  next_page: string|null,         // more pages: pass as ?page=
  cursor: string|null             // last page only: store it, send it next time
}
```

Rows are complete, including tombstones (`deleted_at` set).

### Server algorithm

Each page runs in its own `REPEATABLE READ, READ ONLY` transaction
(`ScopedDb::begin_with`); the first statement fixes the snapshot.

**First page:**

1. `actor.require_permission("inventory.read")` (403 otherwise: the app
   clears its inventory cache).
2. Decode `cursor`:
   * absent: a full sync, `reset = false` (there is nothing cached);
   * present but unreadable, of another `v`, older than **29 days** (`t`),
     from another database (`d`), or with `x` above the current
     `pg_snapshot_xmax(pg_current_snapshot())` (a restored backup): a full
     sync with `reset = true`;
   * otherwise: `since = x`, `s_prev = s`.
3. `x_new = pg_snapshot_xmin(pg_current_snapshot())`.
4. `V` = live spaces in scope the person can read: `SELECT id FROM
   core.spaces WHERE deleted_at IS NULL AND core.can_access(id, false) AND
   core.space_in_scope(id, $scope)`.
5. `kept = V ∩ s_prev`, `gained = V \ s_prev`, `dropped = s_prev \ V`
   (with no `since`: `gained = V`, `kept = dropped = ∅`).

**Every page** (the token carries `since`, `x_new`, `kept`, `gained`,
scope, the table position and the last id, and its own issue time):

* Tables in fixed order: `places`, `containers`, `tags`, `items`,
  `item_tags`, `photos`, `qr_bindings`, `departures`.
* Rows of a table: `(space_id = ANY(gained) OR (space_id = ANY(kept) AND
  sync_xid >= since)) AND id > after ORDER BY id LIMIT remaining`.
  `departures` only for `kept` spaces (a newly visible space has nothing
  cached to remove). Photos join `core.files` for `sha256` and `mime`.
* Fill up to `limit` rows, moving to the next table when one is
  exhausted. If rows remain: `next_page` = token at (table, last id).
  Otherwise the page is the last: `cursor` = `{x: x_new, s: V, q, d, t:
  now}`.
* A page token is checked on every page: its version, this database
  (`d`), a known table, issued at most **1 hour** ago and not more than 60
  seconds in the future (`t`), and its `limit` brought back into 1-1000.
  Otherwise 422 "Start the sync again" with `reason`
  `inventory.sync_restart` (the app restarts from its stored cursor). A
  token cannot be kept alive by moving its time forward.
* The spaces of the token (`kept` and `gained`) are checked again on
  every later page: a space the person lost since the first page is
  reported in that page's `dropped_space_ids` (the client drops its rows
  then, as on a first page) and leaves the pass, so the final `cursor`
  does not list it. If access comes back, the next sync sees it as
  gained and sends it whole, so rows changed while it was out of reach are
  not missed.

**Why it is correct.** Keyset paging by the immutable `id` never skips a
row that exists for the whole sync: a row changed while paging is either
still ahead (sent in its newer version) or already sent (its newer
version has `sync_xid >= x_new` and comes next sync). A space lost and
regained between two pages is not in the final cursor's `s` (above), so
it is not treated as kept by the next sync. Every change
committed after the first page's snapshot has `sync_xid >= x_new`, because
its transaction had not finished when that snapshot was taken; so the next
sync, which asks for `sync_xid >= x_new`, gets it. Rows at or above `x_new`
that this sync already sent come again: duplicates, harmless. Row-level
security applies to every page, so a space lost while paging stops
yielding rows at once, and the next sync reports it as dropped.

### Client rules

1. `reset`: delete the whole inventory cache, then apply.
   `dropped_space_ids` (on any page): delete every cached row with those
   `space_id`s.
2. Apply rows in the order received. Replace the cached row when the
   incoming `version` is greater than or equal to the cached one; keep the
   cached row when it is newer (a write the app just made). Tombstones
   replace too; the UI hides `deleted_at` rows. Local foreign keys are not
   enforced (a page may hold an item before its container arrives).
3. `departures`: delete the cached row `(entity, entity_id)` only when its
   cached `space_id` equals the departure's `space_id` and its cached
   `version` is less than or equal to `entity_version`. (A person who
   sees both spaces gets the moved row itself too; whichever arrives first,
   the result is the moved row.)
4. Store `cursor` only after the last page. If a sync breaks off, start
   again from the stored cursor.
5. Remove local tombstones older than 30 days.
6. When to sync: at launch, on return to the foreground, after its own
   writes (or apply the write's response directly), and when the SSE
   stream delivers any `inventory.*` event or a `space.*` access event
   (debounce 1 s).

### Edge cases

* **Gaining access** (invited to a space, a membership renewed, a deleted
  space restored, the scope widened): the space is in `gained`, so all its
  rows are sent, however old their `sync_xid`.
* **Losing access** (removed, membership expired, space deleted, scope
  narrowed): in `dropped`; the client deletes the space's rows.
* **Tombstones until purge**: soft-deleted rows are sent as rows with
  `deleted_at` until the daily purge (03:30) removes them 30 days after
  deletion. A cursor older than 29 days could miss a purge, so it gets
  `reset`. Departures are kept 30 days for the same reason.
* **Moves**: see departures above.
* **Space deleted and purged**: dropped (it is no longer in `V`).

## Imports

All three share one code path in the module crate (`import::apply`), so the
rules are identical: ids kept, idempotent, today's drop zone mapped to the
target space's drop zone.

### Rules for every row

For an incoming row with id `I` and target space `T`:

| Situation | Outcome |
|---|---|
| an incoming `created_at`/`updated_at` up to 5 minutes after the server's now (a phone clock a little ahead) | believed and stored as given, on insert and on update, so a re-run finds the stored row not older than the bundle's |
| an incoming `created_at`/`updated_at` more than 5 minutes after the server's now (a phone clock that ran far ahead) | not believed: a new row is inserted with now + 5 minutes; for an existing row it is never "later" (`unchanged`, or `skipped` `deleted`), so a re-run cannot win again and again |
| `I` is new | insert with `I`, the bundle's `created_at`/`updated_at` (`created`) |
| `I` is live in `T` and the incoming `updated_at` is later than the stored one | update the fields, `updated_at` to the later of the incoming one and now, `version` + 1 (`updated`); a container whose `place_id` changed moves within `T` |
| `I` is live in `T`, incoming not later | nothing (`unchanged`) |
| `I` is soft-deleted in `T` and the incoming `updated_at` is later than both its `deleted_at` and its `updated_at` | restore and update (`restored`) |
| `I` is soft-deleted in `T`, incoming not later | stays deleted (`skipped`, reason `deleted`) |
| `I` exists in another space | `skipped`, reason `elsewhere`; children of it too (`parent_missing`) |
| the parent was skipped or is missing | `skipped`, `parent_missing` |
| the row breaks a rule after trimming | `skipped`, `invalid` |
| a QR token live-bound in `T` to another container | `skipped`, `token_in_use` |
| a container that already has a live QR binding in `T` | `skipped`, `container_has_label` |
| a short code taken in `T` | inserted with a new code (`short_codes_changed`) |

This is today's conflict rule (`src/core/conflict.ts`: the row with the
later `updatedAt` wins, a stale write is refused) applied per row: an
import never overwrites a newer server change, and a re-run changes
nothing (rows it inserted carry the bundle's `updated_at`, rows it updated
the later of that and the server's time; never more than 5 minutes
ahead). On inventory tables `updated_at` never goes back
(migration 3002: every write stores the later of now and the row's
`updated_at`), so an edit made here after an import from a clock a few
minutes ahead still counts as newer, and a re-run does not undo it. The
whole import is **one transaction** (`SET
CONSTRAINTS ALL DEFERRED`) of at most **20 000 rows**: all or nothing. Tags
map by `normalized_name` to an existing live tag in `T`, else are inserted
with their id. Photos are inserted without bytes; their content follows
separately (`photos_awaiting_content`). One audit row
(`inventory.imported`, counts in details) and one
`inventory.import.completed` event.

### (b) From the app: `POST /api/v1/inventory/imports`

After first sign-in the app offers to copy what is on the phone into a
space (usually the person's personal space; "Home" when it was the
household's copy). The bundle is today's "copy into household" dump
(`src/services/household/dump.ts`, native `HouseholdDump.swift`) in
snake_case with RFC 3339 times; ids are strings because the drop zone's
are not UUIDs.

```text
InventoryImportBundle {
  space_id: uuid,                          // the target; inventory.write + editor
  format: 1,
  places:      [{ id, name, icon, color, kind: "normal"|"system", created_at, updated_at }],
  containers:  [{ id, place_id, name|null, visual_type, short_code, kind: "normal"|"system",
                  created_at, updated_at }],
  items:       [{ id, container_id, name, category|null, quantity, notes|null,
                  created_at, updated_at }],
  tags:        [{ id, name, normalized_name, created_at }],
  item_tags:   [{ item_id, tag_id }],
  qr_bindings: [{ id, token, container_id, created_at, updated_at }],
  photos:      [{ id, item_id, width|null, height|null, byte_size|null, created_at }]
}
```

(Named schemas: `InventoryImportBundle`, `InventoryImportPlace`,
`InventoryImportContainer`, `InventoryImportItem`, `InventoryImportTag`,
`InventoryImportItemTag`, `InventoryImportQrBinding`,
`InventoryImportPhoto`.) Ids other than `drop-zone-space` / `drop-zone`
must be UUIDs (else `invalid`). Body limit 16 MiB (this route only).

```text
InventoryImportReport {
  space_id,
  counts: InventoryImportCounts { places, containers, items, tags, item_tags, qr_bindings,
                                  photos: InventoryImportTally { created, updated, unchanged,
                                                                 restored, skipped } },
  skipped: [InventoryImportSkip { entity: InventoryImportEntity, id: string,
                                  reason: InventoryImportSkipReason, detail|null }],  // first 500
  short_codes_changed: [InventoryShortCodeChange],
  photos_awaiting_content: [uuid],          // live imported photos without bytes yet
  drop_zone: { place_id, container_id }|null
}
InventoryImportSkipReason "elsewhere" | "deleted" | "parent_missing" | "invalid"
                          | "token_in_use" | "container_has_label"
InventoryImportEntity "place" | "container" | "item" | "tag" | "item_tag" | "photo" | "qr_binding"
    (InventoryEntity has no "tag"; item tags are keyed "<item id>/<tag id>")
    Tags are found by name, not by id: a tag whose id is taken in another
    space (or is not a UUID) is created with a new id. A photo over an item's
    20 is skipped as "invalid" (detail says why).
```

Then the app uploads each photo in `photos_awaiting_content`: `PUT
/photos/{id}/content` with the full picture and `PUT /photos/{id}/thumbnail`
with the thumbnail (both idempotent). A second run of the same bundle lists
only photos still missing.

### (a) The household server: `thuis admin inventory import-household`

```text
thuis admin inventory import-household --sqlite <inventory.db> --space <uuid | home | personal:<person id | display name>>
    [--photos-dir <dir> | --photos-worker <origin> --photos-secret-file <path>]
    [--created-by <person id | display name>] [--dry-run] [--json]
```

* `--sqlite`: the Node household server's `inventory.db` (its data dir, or
  a nightly snapshot `household/primary/db/<time>/inventory.db` the
  operator downloaded). Never opened itself: the file (and its `-wal`,
  when the server left one) is copied to a private file in the file
  store's `tmp/`, and the copy is opened **read-only** (`rusqlite` 0.43,
  `bundled`; `SQLITE_OPEN_READ_ONLY`; 0.43 because only one crate may
  link sqlite3 and sqlx's lock already carries `libsqlite3-sys` 0.40), schema
  versions 1-7. (A WAL database opened read-only in place needs to write
  its `-shm` beside it.)
* `--space home`: the one live shared space named "Home"
  (case-insensitive; none or several: error listing the shared spaces).
  `personal:<person id | display name>`: that person's personal space
  (`core.users` has no e-mail; a display name must be unique).
* Photos: the household server keeps none locally; they are in R2 as
  `household/primary/photos/<id>.webp` and `<id>-thumb.webp`.
  `--photos-dir`: a directory the operator filled (e.g. with rclone)
  holding `<photo id>.webp` and `<photo id>-thumb.webp` (`.jpg`, `.jpeg`,
  `.png` also accepted). `--photos-worker`: fetch `GET
  <origin>/v1/household/photos/<id>?kind=full|thumb` with `Authorization:
  Bearer <secret>`, the secret read from `--photos-secret-file`. Neither:
  rows only, photos reported as awaiting content. Missing photos are
  reported, not fatal.
* Acts as the **system identity** (`acting::system()`, a `ScopedDb`:
  `SystemDb` cannot read module rows or `core.files`), connecting like the
  other admin commands (`THUIS_DATABASE_URL`, `thuis_app`). `created_by`
  of new rows: `--created-by`, else the target space's owner (personal),
  else the oldest active admin. Needs `THUIS_FILES_DIR` (and
  `THUIS_FILES_MAX_MB`) for the file store: on the NAS run it inside the
  API container (`docker compose run --rm -v <sqlite>:/import/inventory.db:ro
  thuis-api admin inventory import-household --sqlite /import/inventory.db
  --space home`).
* `--dry-run`: the whole import in a transaction that is rolled back; no
  file is stored. Prints the report (text, or JSON with `--json`). Exit 0
  when it ran, even with skipped rows.

### (c) A phone backup: `thuis admin inventory import-r2-backup`

Today's app backs the phone's SQLite up to the Worker (R2), keyed by a
recovery code. This imports such a snapshot.

```text
thuis admin inventory import-r2-backup --space <uuid | home | personal:<person id | display name>>
    (--worker <origin> | --mirror <dir>) [--backup <id | latest>]
    [--code-file <path>] [--app-key-file <path>]
    [--created-by <person id | display name>] [--dry-run] [--json]
```

* **The recovery code** is read from `--code-file` (first line, trimmed) or,
  without it, from **stdin** (one line). It is never an argument or an
  environment variable, never logged, never in an error message, and
  zeroized (`zeroize`) after use. Format: Crockford base32 of 16 bytes (26
  characters; decoding folds `I`/`L` to 1 and `O` to 0, ignores case and
  hyphens). The account id is the hex of the first 16 bytes of
  SHA-256(the 16 bytes), as the Worker computes it.
* `--worker <origin>`: `GET <origin>/v1/backups/<id>` (`latest` by
  default, which the Worker resolves itself; at most 32 MB; headers
  `x-snapshot-schema-version`, `x-snapshot-captured-at`) with
  `Authorization: Bearer <recovery code>` and, when `--app-key-file` is
  given, `x-inventory-key: <key>`. Photos: `GET <origin>/v1/photos/<photo
  id>` (JPEG, or WebP per its content type) for rows whose
  `remote_synced_at` is set; the others never left the phone (reported as
  `no_remote_copy`). The origin is the one the app used (its sync
  settings); it is not built in.
* `--mirror <dir>`: the same objects copied out of R2 beforehand:
  `<dir>/backups/<account id>/<captured at millis>.db` and
  `<dir>/photos/<account id>/<photo id>.jpg`.
* The snapshot is plain SQLite (not encrypted), today's schema (1-7; a
  newer `schema_version` is refused). It is written to a private temp file,
  opened read-only, converted to the bundle and applied like (a). Phone
  backups carry no thumbnails: for JPEG and PNG photos the command makes a
  320 px JPEG thumbnail (`image` crate); WebP ones get none.
* Tests use a local mock HTTP server; never the real Worker.

## Recognition (`modules/recognize`)

A separate module (key `recognize`, package `thuis-recognize`,
`RecognizeModule::new(RecognizeConfig)`), because it calls a paid API and
has its own configuration. No tables, no jobs, no tab:
`shows_in_apps() == false` (README, "Kernel change").

* **Permission**: none of its own; both endpoints require
  `inventory.write` (`actor.require_permission`), 403 otherwise.
* **Configuration** (`RecognizeConfig`, built in `bins/thuis/src/registry.rs`
  from the environment; the module never reads it):
  * `THUIS_ANTHROPIC_API_KEY_FILE`: absolute path of a file holding the
    API key (a Docker secret). Unset, or the file empty: **disabled**.
    Read once at start, trimmed, kept in a type whose `Debug` prints
    `[redacted]` and that zeroizes on drop; never logged.
  * `THUIS_RECOGNIZE_MODEL`: default **`claude-haiku-5-5`**.
  * `THUIS_ANTHROPIC_BASE_URL`: default `https://api.anthropic.com`;
    tests point it at a local mock.

### Endpoints

| Method | Path | Operation id | Request | Response |
|---|---|---|---|---|
| GET | `/api/v1/recognize/status` | `recognize_status_get` | | 200 `RecognizeStatus {available, max_image_bytes, accepted_types: [string]}` |
| POST | `/api/v1/recognize` | `recognize_suggestion_create` | raw image body; `Content-Type` `image/jpeg`, `image/png`, `image/webp` or `image/gif` (also accepted: `application/octet-stream` or none; the type sent to the API is always read from the bytes); query `name_hint` optional, `language` optional (`nl` or `en`) | 200 `RecognizeResult` |

```text
RecognizeResult     { outcome: RecognizeOutcome, suggestion: RecognizeSuggestion|null }
RecognizeOutcome    "suggested" | "unrecognized"
RecognizeSuggestion { name, category|null, tags: [string], confidence }   // confidence 0..1
```

**Language.** The suggestion is written in `?language=` (`nl` or `en`),
else in the person's own language (`locale` on `/me`: `nl` or `nl-*` is
Dutch, anything else English). Dutch adds one paragraph to the user turn
(`prompt::DUTCH`: name, category and tags in Dutch as a Dutch-speaking
owner in Belgium says them, brand names as written); English is
today's prompt word for word. The household's names are Dutch, so
an English suggestion ("Cordless drill") no longer lands next to
"Accuboormachine".

Same meaning as today's `server/src/contract.ts` v1 (`{suggestion}` or
`{status: "unrecognized"}`), as one schema; the image is the raw body
instead of base64 JSON; there is no shared-secret header (sign-in does
that).

### Limits

* Body at most **5 MiB** (about 7 MB once base64-encoded, inside the
  Messages API's per-image limit; the app sends its 1400 px picture, a
  few hundred KB): 413, by `Content-Length` before reading and while
  reading. Another type, declared or found in the bytes (HEIC: the app
  converts to JPEG first): 415. Empty: 422. `name_hint`: whitespace
  collapsed, at most 80 characters (422 beyond; today's server cut it to
  80 instead).
* Checks run in this order, each before any outbound call: sign-in (401),
  `inventory.write` (403), key configured (503), type (415), size (413),
  `name_hint` (422), body (413/422/415), then the limits. Only a photo
  that passed the checks counts against the limits.
* Per person: at most **6 a minute and 60 an hour**; the household: **500 a
  day** (in memory, sliding windows, reset on restart). Over: **429**
  problem `{"type": "/problems/too-many-requests", "code":
  "too_many_requests", ..}` with `Retry-After` (seconds), built like
  identity's `too_many_problem`.
* At most **4** calls to the API at once; a fifth waits up to 5 s, then
  503 "busy" with `Retry-After: 10`, and its count is given back.
* **Timeout 20 s** for the whole call.

### The call

`POST {base}/v1/messages` with `x-api-key`, `anthropic-version:
2026-10-21`, `content-type: application/json` (`reqwest`, rustls):

```json
{
  "model": "<THUIS_RECOGNIZE_MODEL>",
  "max_tokens": 4096,
  "system": "<SYSTEM_PROMPT, verbatim from server/src/prompt.ts>",
  "output_config": {
    "effort": "low",
    "format": {"type": "json_schema", "schema": {
      "type": "object",
      "properties": {
        "identified": {"type": "boolean"},
        "name": {"type": ["string", "null"]},
        "category": {"type": ["string", "null"]},
        "tags": {"type": "array", "items": {"type": "string"}},
        "confidence": {"type": "number"}
      },
      "required": ["identified", "name", "category", "tags", "confidence"],
      "additionalProperties": false
    }}
  },
  "messages": [{"role": "user", "content": [
    {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "<base64>"}},
    {"type": "text", "text": "<userPrompt(name_hint), verbatim from server/src/prompt.ts>"}
  ]}]
}
```

No `temperature`, `top_p`, `top_k` or `thinking` (the model's adaptive
default). The prompts move to `modules/recognize/src/prompt.rs` word for
word.

* `stop_reason: "refusal"`: `unrecognized`.
* Otherwise parse the first `text` block as the schema above. Not valid:
  `unrecognized` (logged as a warning without content). `identified:
  false` or an empty name: `unrecognized`.
* Clean up as today's `toRawSuggestion`: name and category trimmed, at
  most 80 characters (empty category: null); tags trimmed, lower case, at
  most 40 characters each, duplicates dropped, at most 8; confidence
  clamped to 0..1; a `name_hint` wins as the name.

### Errors

| Situation | Response |
|---|---|
| no key configured | 503 `unavailable` "Photo recognition isn't set up on this server." (`status.available` false; no outbound call), reason `recognize.not_configured` |
| API 429 or 529 (busy), or 4 calls already running | 503 `unavailable` "Photo recognition is busy. Try again in a minute." with `Retry-After` (from the API, 1 to 60; 60 when it gives none), reason `recognize.busy` |
| API 5xx, 401/403 (bad key), other 4xx, network error | 503 `unavailable` "Photo recognition isn't working right now." (status and request id logged), reason `recognize.not_working` |
| timeout | 503 `unavailable` "Photo recognition took too long. Try again.", reason `recognize.timeout` |
| person over the limit | 429 `too_many_requests`, reason `recognize.too_many` |
| photo over 5 MiB (declared or while reading) | 413 `payload_too_large` "The photo is larger than 5 MB.", reason `recognize.photo_too_large`, params `max_bytes` |
| not JPEG, PNG, WebP or GIF (declared or sniffed; HEIC) | 415 `unsupported_media_type` "Send the photo as JPEG, PNG, WebP or GIF.", reason `recognize.photo_type` |
| empty body | 422 `invalid` "The photo is empty.", reason `recognize.photo_empty` |
| body cut off on the way | 422 `invalid` "The photo did not arrive completely. Try again.", reason `recognize.photo_cut_off` |
| `name_hint` over 80 characters | 422 `invalid` "The name can be at most 80 characters.", reason `recognize.hint_too_long`, params `field` (`name_hint`), `max` (`80`) |

Every refusal of this endpoint carries a `reason` (contracts README,
"Reasons on problems"), except the kernel's 401 and 403, which the app
tells apart by `code`.

At most one retry, only for 529/5xx, after 1 s, only if time remains.
The API's error message is never passed on or logged (it could echo the
request); its status, `error.type` and request id are.
Logs carry the outcome, latency, model and token usage; **never** the
image, the hint or the suggestion.

## Audit actions

`inventory.place.created`, `.updated`, `.deleted`, `.restored`, `.moved`;
`inventory.container.created`, `.updated`, `.deleted`, `.restored`,
`.moved`; `inventory.item.created`, `.updated`, `.deleted`, `.restored`,
`.moved`; `inventory.photo.added`, `.deleted`; `inventory.tag.created`,
`.renamed`, `.deleted`; `inventory.qr.bound`, `inventory.qr.unbound`;
`inventory.imported`. Each needs words in the console's `en_action_name`
("Added a place", "Moved an item", "Imported an inventory", ..). Recognize
writes no audit rows.

## Done when (inventory and recognize builders)

* Migrations pass the catalog test (module plan added); `.sqlx`
  regenerated; `cargo clippy --all-targets --all-features -D warnings`
  and `cargo test --workspace -- --test-threads=4` pass.
* HTTP tests (`TestApp`) for: each endpoint's success and its 403, 404,
  412, 428 paths; Kid can write, House-sitter cannot; a personal space is
  invisible to others; drop-zone rules; cross-space moves of an item, a
  container and a place (ids, tags, photos, QR tokens kept; departures
  written; short code clash).
* **Sync tests**: full sync paged at `limit=3` returns every row once;
  incremental returns only changes; a transaction that started before the
  first page and commits after the last is delivered by the next sync
  (two connections); a row changed between pages is delivered; gaining a
  space delivers its old rows; losing it reports `dropped_space_ids`;
  moved rows produce departures; an old (30-day) or garbled cursor gives
  `reset`.
* Import tests: a SQLite fixture with today's schema (all seven
  migrations), drop zone, tags, QR bindings; re-running changes nothing;
  newer and older rows; an id in another space; a deleted row; photo
  content PUT idempotency; the recovery-code decoder against vectors from
  `worker/src` (commit `65c185d`); the Worker mock for (c); the code never
  appears in logs.
* Recognize: mock Messages API (success, refusal, invalid JSON, 429, 529,
  500, slow), rate limits, disabled without a key, `shows_in_apps` hides
  it from `/api/v1/me`.
