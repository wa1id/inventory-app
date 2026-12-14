# Area: inventory

Every inventory feature of build 18, on the Thuis server: places, containers, items, tags,
photos, QR labels, search, moves between spaces, photo suggestions, and the import of what is on
the phone. Server contract: `backend/docs/contracts/inventory.md` (read all of it).

## Owns

- `Sources/FeatureInventory/` (new), `Tests/FeatureInventoryTests/`
- the existing inventory modules and their tests: `Sources/{InventoryCore, InventoryStorage,
  InventoryNetwork, InventoryServices, InventoryAppModels}/`, `Tests/Inventory*Tests/`
- `App/Screens/{Home, Places, Item, Add, Capture, Labels, Account}/`, `App/{Components, Design,
  Media, Navigation, Shared}/`, `AppTests/`, `UITests/` (core and the others add their own test
  files there, in `AppTests/<Area>/` and `UITests/<Area>/`, and own those)
- `scripts/strings/native/{inventory, home, account, item, places}.ts` and their Dutch

Core owns `App/Shell/` and the outer tab shell; the Inventory tab's root view is inventory's
(`InventoryTabRoot`, in `App/Screens/Home/` or a new `App/Screens/Inventory/`).

## Public types

FeatureInventory (skeleton has the first four):

| Type | What |
|---|---|
| `InventoryCacheSchema` | the tables of cache-and-sync.md, migration `inventory.1-tables` |
| `InventorySyncTrigger`, `InventorySyncing` | the sync loop's interface |
| `InventoryReasons` | the reasons inventory gives texts for |
| `InventorySyncEngine` (actor) | implements `InventorySyncing` (cache-and-sync.md, "The sync loop") |
| `ServerInventoryRepositories` | implements InventoryCore's `InventoryRepositories` (spaces/places, containers, items, QR, search) over the cache for reads and the client for writes |
| `InventoryDrafts` | queued item creates (cache-and-sync.md, "Drafts") |
| `InventoryPhotoUploader` | photo create + content + thumbnail PUT, resumable |
| `InventoryRecognitionClient` | `recognize_suggestion_create`, `recognize_status_get` |
| `InventoryImportOffer` | migration.md: counts, bundle, POST, photos, report |
| `InventoryFeature` | `ThuisFeature` for key `inventory`: starts sync, receives events, stops |
| `InventoryProblemTextProvider` | `ProblemTextProvider` for `InventoryReasons.all` |

## The port

The screens already talk to `InventoryRepositories` through `RepositoryProvider` /
`CurrentRepositories`, with three implementations (local GRDB, household HTTP, the shadow
decorator). Build 19 adds the fourth, `ServerInventoryRepositories`, makes it the only one the
live composition root provides once signed in, and keeps the protocol so screens change little.

- **Reads** come from the cache (GRDB, `InventoryCacheSchema` tables) and observe it
  (`ValueObservation`), filtered by the shell's `SpaceSelection`. They work offline.
- **Writes** call the REST operation with `If-Match` (api-client.md), apply the returned row to
  the cache at once, then trigger a sync. Offline: refused with the offline text, except item
  creates, which become drafts (cache-and-sync.md).
- **Words.** The server's "places" are build 18's "spaces" (rooms); "space" now means a Thuis
  space (personal or shared). In the UI, rooms become **Places** ("Spaces" tab -> "Places");
  `SpacesRepository` may keep its name in code. (Question for the user; this is the default.)
- **Drop zone.** One per space (place with kind `drop_zone` and its container); the app shows its
  own name for it ("Drop zone"/"Afzetplek") whatever the server stores.
- **Moves between spaces**: `inventory_{item,container,place}_move` with the target space; only
  spaces where the person is an editor are offered.
- **QR labels**: `inventory://c/<token>` stays the printed payload; `inventory_qr_resolve` finds
  the container, `inventory_container_qr_create`/`_delete`, `inventory_qr_bind`.
- **Photos**: list from the cache (`inventory_photos`), bytes from `GET
  /api/v1/files/{file_id}/content` cached under `Library/Caches/Thuis/photos/`; upload through
  `InventoryPhotoUploader` (full picture at most 10 MiB, thumbnail 320 px at most 1 MiB); the
  existing capture pipeline produces both.
- **Search** runs over the cache with the existing tokenizer and ranking (offline, instant).
- **Photo suggestions**: `recognize_suggestion_create` with the JPEG body (at most 5 MiB),
  `name_hint`, `language` (`nl`/`en`). Hidden when `recognize_status_get` says it is not
  configured. Limits (6 a minute, 60 an hour per person, 500 a day per household) arrive as 429
  or `recognize.too_many`: show the reason's text; never retry on a timer.
- **Live updates**: `InventoryFeature.receive` syncs (debounced 1 s) on `inventory.*`, `space.*`
  and `.reset`.

## Composition

`AppContainer` (InventoryAppModels) keeps composing the inventory screens. Its `live` factory
takes what core passes in (`Client`, `ThuisCache`, `SpaceSelection` source, `ProblemTexts`,
reachability) instead of building the household client, `SyncCoordinator`, `RecognitionClient`
(Vercel) and pairing. `AppBoot` and onboarding lose the "join your household" and local-only
paths (sign-in replaces them); the database model still opens the legacy database, read-only,
for the import offer only.

## Retired (migration.md)

Household client and shadow, Worker backup and photo sync, Vercel recognition, pairing and join
flows, `INV*` config reads. Stop creating them in the composition root; delete code and tests
not needed by the import in the same change. Keep `HouseholdDump`, the legacy `DatabaseStore`
(read-only), `ImageStore`, `RecoveryCodeStore` (read, for Account).

## Strings

New copy in `native/inventory.ts` (group `inventory`): import offer and report, drafts ("Waiting
for internet"), offline refusals, 412 "changed on another device", sync and recognition problem
texts. Renamed copy for Places in `native/places.ts`/`home.ts` and their Dutch. Build 18 copy in
`src/i18n/strings.ts` is the React Native app's: where a build 18 string must change for Thuis,
override it in a native file (the generator merges native over strings.ts) rather than editing
`strings.ts`.

## Tests

Unit (FeatureInventoryTests, recorded fixtures): every sync rule (reset, `dropped_space_ids` on a
middle page, version compare, tombstones, departures both ways, cursor stored only after the last
page, resume after a failure mid-way, `sync_restart`, 403), repository reads per
`SpaceSelection`, writes with `If-Match` and 412/404 handling, drafts and the lost-response
check, photo upload resume, bundle building from the build 18 fixture database. Existing
inventory tests keep passing or move with the code they test. App-hosted: the import offer end to
end against a replaying transport. UI: add an item with a photo, find it by search, move it.
Screenshots: every changed screen, light, dark, Dutch.
