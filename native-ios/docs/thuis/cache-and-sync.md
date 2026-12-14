# Cache, sync, offline and conflicts

The server is the source of truth. The phone keeps a cache so screens open instantly and the
inventory can be searched and browsed offline. The cache holds nothing the server cannot send
again, so it may always be dropped and rebuilt.

## The cache file

One SQLite file through GRDB 7.11.1: `Library/Application Support/Thuis/cache.sqlite`, excluded
from backup (`isExcludedFromBackup`), `NSFileProtectionCompleteUntilFirstUserAuthentication`.
`ThuisCache` (core) opens it with `CoreCacheSchema` first and then each area's `CacheSchema`, in a
fixed order (inventory, returns). Migration ids are `<area>.<n>-<what>`; tables are prefixed with
the area (`inventory_items`, `returns_cases`). An area may drop and recreate its own tables in a
migration instead of migrating them (its cursor goes with them, so the next sync is a full one).

Core's table `core_owner` records whose data the cache holds (user id) and the last `/me`. When a
different person signs in, core calls `ThuisCache.eraseAll()` before anything else. The legacy
database (`Documents/SQLite/inventory.db`) is not the cache and is never written by build 19
(migration.md).

## Inventory tables (owner: inventory)

One table per synced table, each with the server's columns plus `deleted_at` and `version`:
`inventory_places`, `inventory_containers`, `inventory_tags`, `inventory_items`,
`inventory_item_tags`, `inventory_photos`, `inventory_qr_bindings`. `inventory_sync_state` holds
one row per scope: the stored `cursor` and `synced_at`. Local foreign keys are not enforced
(rows arrive table by table, and a row may refer to one in a space the person cannot see).
Search runs over the cache with the existing tokenizer (InventoryCore `Tokenize`), so it works
offline; `inventory_search_query` is not needed by the app.

Photo bytes are files beside the cache (`Library/Caches/Thuis/photos/<file_id>`), fetched from
`GET /api/v1/files/{file_id}/content` with `If-None-Match`; they may be evicted any time.

## The sync loop (owner: inventory)

`GET /api/v1/inventory/sync?cursor=<c>&limit=500&scope=<mine|all>` and then `?page=<next_page>`
until a page has no `next_page`. Rules, from `backend/docs/contracts/inventory.md`:

1. The cursor is opaque base64url: store and send it unchanged; no cursor is a full sync.
2. **`reset: true`** on a page: drop every inventory row (all tables, all spaces) and the cursor,
   then apply the pages as a full sync.
3. **`dropped_space_ids`** may come on **any** page: delete every cached row of those spaces at
   once (the person lost access).
4. Apply a row when `incoming.version >= cached.version` (or not cached). Tombstones
   (`deleted_at` set) replace like any row; screens hide them.
5. **Departures** (a row moved to another space): delete the cached row only when
   `cached.space_id == departure.space_id` and `cached.version <= departure.entity_version`.
6. Write each page in one transaction. Store the new `cursor` only with the **last** page's
   transaction. A sync that stops half-way resumes from the old cursor; rule 4 makes the replay
   harmless.
7. Purge local tombstones older than 30 days.
8. A 422 with reason `inventory.sync_restart`: throw the page token away and start again from the
   stored cursor. A 403: drop the inventory cache and refresh `/me`.
9. Only one sync at a time; a trigger during a sync runs one more sync after it.

**When:** at launch after `/me`, on every return to the foreground, after each successful write
(the write's response is applied at once; the sync follows), on SSE events (any `inventory.*`
event or a `space.*` access event, debounced 1 s), on `reset` from the stream, and on pull to
refresh. Not on a timer.

**Scope:** `mine` normally; `all` while the admin has chosen "All" in the space switcher. A scope
change keeps both scopes' rows (rows are per space) but each scope has its own cursor.

## Returns (owner: returns)

Returns is not synced with a cursor. Screens load pages online (`returns_case_list` with `sort=due`,
`returns_summary_get`) and keep the last loaded first page of each list, the summary and each
opened case (`returns_cases`, `returns_summary` tables with the JSON as received) so the tab opens
instantly and shows read-only data offline, marked "Last updated <time>". Any `returns.*` or
`printing.job_updated` event refreshes what is on screen.

## Offline

The app knows it is offline from `NWPathMonitor` (the existing `ReachabilityHub`) and from
transport errors. Offline it says so once, in the tab's header, not per screen.

| Works offline | Refused offline ("Needs internet. Try again when you're online.") |
|---|---|
| Browsing and searching the cached inventory, opening items, places, containers and their photos already downloaded | Every edit: rename, move, delete, restore, tags, QR bind and unbind, places and containers create |
| Viewing cached return cases and the money summary | Every returns action: create, import, print, drop off, refund, dispute, cancel, edit, crop |
| **Quick Snap and Add item**: saved as a draft that is sent when online (below) | Photo suggestions (recognition) |
| Account screen (cached `/me`) | Sign-in, sign-out on the server (local sign-out works), sessions list, invites |

**Drafts (queued item creates).** The only queued writes in build 19. A draft is the new item's
fields and its photo file, stored in `inventory_drafts` with a client UUID and
`IdempotencyKey`. Drafts appear in their container's list marked "Waiting for internet". When
online, each draft is sent in order: create the item, then the photo (`inventory_photo_create`,
content PUT, thumbnail PUT). After a lost response (request sent, no answer), before resending,
the sender looks for the item among `inventory_item_recent` (same name and container, created
after the draft's first attempt): found means done. Once the backend accepts `Idempotency-Key` on
creates (README backend request 3), send the draft's key instead and drop the lookup. A draft the
server refuses (422, 403, 404 on the container) stays, marked with the reason's text, until the
person edits or deletes it.

Edits are not queued: with `If-Match`, a queued edit would come back as 412 after the fact and
the person would have to redo it anyway.

## Conflicts

Writes carry `If-Match` (api-client.md). A 412 means someone changed the row after the person
opened it: refetch it, apply it to the cache, show the latest values with "This changed on another
device. Here is the latest.", and keep the person's unsaved input in the form when the screen has
one, so they can save again on the new version. Moves and deletes on a 412 refetch and ask again.
Never resend with the new version without the person seeing it.

## Live updates (owner: core; areas subscribe)

`GET /api/v1/events` (`events_stream_open`) as `text/event-stream`, through the same client
(URLSession streams; `HTTPBody.asDecodedServerSentEvents()` from OpenAPIRuntime parses it). One
stream while the app is in the foreground and signed in; closed in the background (no background
modes in build 19). Resume with `Last-Event-ID` (the last `id:` seen, kept in memory only).

- `event: reset`: deliver `.reset`; inventory syncs, returns reloads.
- `: keep-alive` every 20 s: if nothing arrives for 45 s, reconnect.
- `event: closed` `{"reason"}`: `replaced` (stay closed until the next foreground), `access_lost`
  (treat as a 401: sign-in.md), `shutdown` (reconnect with backoff).
- Transport errors: reconnect with backoff 1, 2, 5, 10, 30 s (`ManualClock` in tests).
- At most 5 streams per person: never open a second one from the same process.

Each message goes to every `EventSubscriber` on the main actor, in order. Core itself handles
`identity.session_revoked` for this session (sign out), `space.*` and `authz.*` events (refresh
`/me`, then the space switcher).
