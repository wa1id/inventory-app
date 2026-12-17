# Cache, sync, drafts, offline and conflicts

The server is the source of truth. The phone keeps a cache so screens open instantly and the
inventory can be searched and browsed offline. The cache holds nothing the server cannot send
again, so it may always be dropped and rebuilt. What exists only on this phone (unsent drafts)
is kept elsewhere, and nothing that drops the cache touches it.

## The cache file

One SQLite file through GRDB 7.11.1: `Library/Application Support/Thuis/cache.sqlite`, excluded
from backup (`isExcludedFromBackup`), `NSFileProtectionCompleteUntilFirstUserAuthentication`. Its
WAL files (`-wal`, `-shm`), which hold recent pages, get the same two attributes each time the
cache opens. A cache file written by a newer build (a migration this build does not know) is
deleted and made again. API answers are never cached anywhere else: the client's URLSession has
no URL cache (`ThuisClientFactory.liveSession()`).
`ThuisCache` (core) opens it with `CoreCacheSchema` first and then each area's `CacheSchema`, in a
fixed order (inventory, returns). Migration ids are `<area>.<n>-<what>`; tables are prefixed with
the area (`inventory_items`, `returns_cases`). An area may drop and recreate its own tables in a
migration instead of migrating them (its cursor goes with them, so the next sync is a full one).

Core's table `core_owner` records whose data the cache holds (user id) and the last `/me`. When a
different person signs in, or the cache has no owner (sign-out erased it, and a late answer of
the last session may have written rows since), core calls `ThuisCache.eraseAll()` before anything
else. If that erase fails, the person runs on an empty cache in memory until the next launch,
never on the last person's rows. Sign-out also removes the downloaded inventory photos and the
camera's captures (`Library/Caches/Thuis/capture`). The legacy
database (`Documents/SQLite/inventory.db`) is not the cache and is never written by build 19
(migration.md).

## Data that exists only on this phone

`ThuisDependencies.localDataDirectory` is `Library/Application Support/Thuis/local/<user id>/`:
one folder per person, **included** in the device backup, never excluded or purged, and never
touched by `eraseAll`, a sync `reset`, a 403, sign-out, another person signing in or any cache
migration. Build 19 keeps two things there: inventory's drafts (below) and the import's progress
(`import-progress.json`, migration.md). A folder of a person who is not signed in is left alone;
its drafts are sent when that person signs in again. If the folder cannot be made (a full
phone), there is no draft store: Add and Quick Snap say "There's no room on this phone to keep new
items" rather than keep them in a temporary folder iOS may empty or another person may open.

## Inventory tables (owner: inventory)

One table per synced table, each with the server's columns plus `deleted_at` and `version`:
`inventory_places`, `inventory_containers`, `inventory_tags`, `inventory_items`,
`inventory_item_tags`, `inventory_photos`, `inventory_qr_bindings`. `inventory_sync_state` holds
**one** row: the stored `cursor` and `synced_at`. Local foreign keys are not enforced (rows arrive
table by table, and a row may refer to one in a space the person cannot see). Search runs over
the cache with the existing tokenizer (InventoryCore `Tokenize`), so it works offline;
`inventory_search_query` is not needed by the app. QR scans resolve from
`inventory_qr_bindings` first (offline too); `inventory_qr_resolve` is asked only for a token the
cache does not have, when online.

Screens read the cache through the existing revision model (DECISIONS D-6, PERFORMANCE.md): the
sync engine bumps the inventory revision **once per finished sync** (and once per applied write
response), never once per page, and screens re-read on focus and revision. No
`ValueObservation` per screen.

Photo bytes are files beside the cache (`Library/Caches/Thuis/photos/<sha256>`), fetched from
`GET /api/v1/files/{file_id}/content` with `If-None-Match`; they may be evicted any time.

## The sync loop (owner: inventory)

`GET /api/v1/inventory/sync?cursor=<c>&limit=500[&scope=all]` and then `?page=<next_page>` until
a page has no `next_page` (`InventorySyncRequest.firstPage`/`nextPage`). Rules, from
`backend/docs/contracts/inventory.md`:

1. The cursor is opaque base64url: store and send it unchanged; no cursor is a full sync.
2. **`reset: true`** on a page: drop every inventory row (all tables, all spaces) and the cursor,
   then apply the pages as a full sync. Drafts are not rows of the cache and stay.
3. **`dropped_space_ids`** may come on **any** page: delete every cached row of those spaces at
   once (the person lost access, or the scope narrowed).
4. Apply a row when `incoming.version >= cached.version` (or not cached). Tombstones
   (`deleted_at` set) replace like any row; screens hide them.
5. **Departures** (a row moved to another space): delete the cached row only when
   `cached.space_id == departure.space_id` and `cached.version <= departure.entity_version`.
6. Write each page in one transaction. Store the new `cursor` only with the **last** page's
   transaction. A sync that stops half-way resumes from the old cursor; rule 4 makes the replay
   harmless.
7. Purge local tombstones older than 30 days.
8. A 422 with reason `inventory.sync_restart`: throw the page token away and start again from the
   stored cursor. A 403: drop the inventory cache (rows and cursor; drafts stay) and refresh `/me`.
9. Only one sync at a time; a trigger during a sync runs one more sync after it.

**When:** at launch after `/me`, on every return to the foreground, after each successful write
(the write's response is applied at once; the sync follows), on events (any `inventory.*`
event, any `space.*` or `person.*` event, debounced 1 s), on `reset` from the stream, when the
sync scope changes, and on pull to refresh. Not on a timer.

**Scope: one cursor.** `scope` is absent (the server's default: the personal space and every
shared space the person belongs to, Home included) for everyone, always, except while the admin
has chosen "All spaces" in the switcher: then `scope=all` (`SpaceSelection.inventorySyncScope`).
Choosing one space does not change the sync; screens filter the cache
(`SpaceSelection.shows(spaceID:memberOf:)`). Never send `scope=mine`: on the server it means the
personal space only.

The cursor remembers which spaces it covers, so one cursor serves both values: when the admin
switches to All, the next sync sends the newly visible spaces whole (`gained`); when they switch
back, it lists the others' spaces in `dropped_space_ids` and the cache drops them (rule 3). There
is never a second cursor, so a `reset`, a 403 or a drop can never leave a cursor that claims rows
the cache no longer has. Tests (FeatureInventoryTests): the first page's query for each selection
(the skeleton's `FeatureInventorySyncScopeTests`), All -> My spaces drops the other spaces' rows,
My spaces -> All asks with the stored cursor and applies the gained spaces.

## Returns (owner: returns)

Returns is not synced with a cursor. Screens load pages online (`returns_case_list` with
`filter=waiting` or `all`, newest first; `returns_summary_get`) and keep the pages shown of each
list, the summary and each case seen, with its label once opened (`returns_cases`,
`returns_summary`, `returns_lists` tables with the JSON as received; no `timeline_json` since
migration `returns.3-print-and-refund`, which also emptied the tables of earlier builds) so the
tab opens instantly and shows read-only data offline, marked "Last updated <time>". Any
`returns.*` or `printing.job_updated` event refreshes what is on screen. Within one list load, a
case seen twice keeps its newest copy (api-client.md, "Paging").

## Offline

The app knows it is offline from `NWPathMonitor` (the existing `ReachabilityHub`) and from
transport errors; `ThuisAccount.isOnline` is what areas read. Offline it says so once, in core's
offline line at the top of the screen frame ("You're offline. Showing what's on this phone."),
not per screen.

| Works offline | Refused offline ("Needs internet. Try again when you're online.") |
|---|---|
| Browsing and searching the cached inventory, opening items, places, containers and their photos already downloaded | Every edit: rename, move, delete, restore, tags, QR bind and unbind, places and containers create |
| Scanning a QR label that is in the cache | Scanning an unknown label (it may belong to a space not cached yet) |
| Viewing cached return cases and the money summary | Every returns action: import, print, edit, mark refund received, crop, delete |
| **Quick Snap and Add item**: saved as a draft that is sent when online (below) | Photo suggestions (recognition) |
| Account screen (cached `/me`) | Sign-in, sign-out on the server (local sign-out works), sessions list |

## Drafts (owner: inventory)

**What.** The only queued writes in build 19: item creates from Quick Snap and Add made while
offline (or whose request failed on the way), with their photos. Edits are not queued: with
`If-Match`, a queued edit would come back as 412 after the fact and the person would have to redo
it anyway.

**Where.** `InventoryDraftStore`: a small GRDB file `drafts.sqlite` and the photo files beside
it, in the person's `localDataDirectory` (above). A draft has a client UUID, its
`IdempotencyKey`, the target `space_id` and `container_id` (or the space's drop zone), the
fields, its photo files (full and thumbnail), `first_attempt_at`, and a state: `waiting`,
`sending`, `check` (the person must look) or `refused` (with the problem's text). Drafts appear in
their container's list and in the Drop zone with their state under the place ("Waiting for
internet", "Sending…", "This item may have been added already.", "Not added"); the Inventory
tab shows a count. The item's screen says the same, with the refusal's words, and offers **Send
anyway** for `check` (a new key, so the server makes a new item) and **Try again** for `refused`
(the same key), beside Delete. Another photo for a draft replaces the draft's own copy (its files
are never handed to the photo code's delete). A draft whose photo file has gone is sent without
it. A sent draft's id keeps leading to the server's item (`InventoryDraftStore.serverID(for:)`),
so a screen still holding it reads and edits the item rather than calling it gone.

**When.** `sendAll` runs at launch and on each foreground, when the network comes back
(`ThuisAccount.isOnline` turning true, which also syncs), and a new or edited draft is sent at
once. Sign-out stops the sender and the sync engine: nothing more is sent or written for that
session.

**Sending a draft.** Strictly one at a time, in the order made; a draft is not sent while the
one before it is unsettled. For each:

1. **With backend request 3** (the regenerated client has an `Idempotency-Key` header on
   `inventory_item_create` and `inventory_photo_create`): send the create with the draft's key,
   then the photo with the photo's own key, then the thumbnail PUT (idempotent). Retry a lost
   response with the same keys. Nothing else is needed.
2. **Without it** (the fallback build 19 ships with if the backend change is not there):
   - First attempt: record `first_attempt_at`, send the create. A response: done with the item.
   - **Lost response** (sent, no answer): before resending, look for the item, deciding nothing
     on a guess. Candidates: `inventory_item_recent` (limit 100, `scope=all` for the admin)
     filtered to `created_by` = me, the draft's `space_id` and `container_id` (or that space's
     drop zone), the draft's name (empty for Quick Snap), `created_at` at or after
     `first_attempt_at` minus 2 minutes (clock slack), and **no photo yet**. Exactly one: it is
     the draft's item; go on with the photo. None: send the create again. More than one: stop,
     mark the draft `check`: "This item may have been added already." with Show (the
     candidates), Send anyway and Delete.
   - Photo: after a lost response, `inventory_photo_list` of the item; a photo whose `sha256`
     equals the draft photo's bytes is the one: go on. None: send it again. The thumbnail PUT is
     idempotent.
3. A refusal about the draft itself (400, 403, 404, 409, 410, 413, 415, 422) marks the draft
   `refused` with the reason's text; it stays until the person edits (another container or
   space), sends it again or deletes it. `inventory.key_reused` and `key_invalid` mark it
   `check`. Anything else (offline, 401, 408, 429, 5xx) leaves every draft `waiting` with the
   same keys. An Add made online that the server refuses is not saved as a draft: the form says
   why.
4. A draft is deleted from the store only after its item and photo are confirmed on the server
   and the cache holds the item.

**Sign-out and another person.** Sign-out with unsent drafts asks first: "3 items haven't been
sent yet. They stay on this phone and are sent when you sign in again." (Sign out, Cancel). When
another person signs in, the previous person's drafts stay in their folder, unseen and unsent,
until that person signs in again. Nothing deletes a drafts folder except its owner deleting each
draft.

**Tests** (FeatureInventoryTests): drafts survive `eraseAll`, a `reset`, a 403 and a dropped
inventory table; in-order sending; the lost-response check with zero, one and two candidates
(only `created_by` = me, the right container, after the first attempt, without a photo); the
photo check by `sha256`; with the key (a fixture client that has the header), retries reuse it.

## Conflicts

Writes carry `If-Match` (api-client.md). A 412 means someone changed the row after the person
opened it: refetch it, apply it to the cache, show the latest values with "This changed on another
device. Here is the latest.", and keep the person's unsaved input in the form when the screen has
one, so they can save again on the new version. Moves and deletes on a 412 refetch and ask again.
Never resend with the new version without the person seeing it. PATCH bodies hold only the fields
the person changed (api-client.md, "Edits"), so saving on the new version does not undo the other
person's other changes.

## Live updates (owner: core; areas subscribe)

`GET /api/v1/events` (`events_stream_open`) as `text/event-stream`, through the same client
(URLSession streams; `HTTPBody.asDecodedServerSentEvents()` from OpenAPIRuntime parses it). One
stream while the app is in the foreground and signed in; closed in the background (no background
modes in build 19). Resume with `Last-Event-ID` (the last `id:` seen, kept in memory only).

- `event: reset`: deliver `.reset`; inventory syncs, returns reloads, core refetches `/me` and the
  unread count.
- `: keep-alive` every 20 s: if nothing arrives for 45 s, reconnect.
- `event: closed` `{"reason"}`: `replaced` (stay closed until the next foreground), `access_lost`
  (the session was revoked or the person deactivated: make one request, `GET /me`; its 401 runs
  the 401 path of sign-in.md, and anything else reconnects), `shutdown` (reconnect with backoff).
- Transport errors: reconnect with backoff 1, 2, 5, 10, 30 s (`ManualClock` in tests).
- At most 5 streams per person: never open a second one from the same process.

Each message goes to every `EventSubscriber` on the main actor, in order. Core itself handles:

| Event | Core does |
|---|---|
| `identity.session_revoked` for this session (`entity_id` = `session.id` of `/me`) | the 401 path |
| `space.*` (spaces, members) and `person.*` (`person.deactivated`, `person.admin_granted`, `person.admin_revoked`) | refresh `/me`, then the switcher (a space that went away falls back to "My spaces") |
| `notification.created`, `notification.read` | refresh the unread count (`events_notifications_count`) and, when Home shows it, the list |

The events that exist are in `backend/CONVENTIONS.md` (events area, "Emitted today") and the
contracts README ("Event types"); there are no `authz.*` or `identity.person_deactivated` events.
