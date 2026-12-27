# Area: inventory

Every inventory feature of build 18, on the Thuis server: places, containers, items, tags,
photos, QR labels, search, moves between spaces, photo suggestions, offline drafts, and the
import of what is on the phone. Server contract: `backend/docs/contracts/inventory.md` (read all
of it).

## Owns

- `Sources/FeatureInventory/` (new), `Tests/FeatureInventoryTests/`
- the existing inventory modules and their tests: `Sources/{InventoryCore, InventoryStorage,
  InventoryNetwork, InventoryServices, InventoryAppModels}/`, `Tests/Inventory*Tests/`,
  `Tests/InventoryPerformanceTests/`
- `App/Screens/{Home, Places, Item, Add, Capture, Labels, Account, Shared}/`, new
  `App/Screens/Inventory/` (the tab root, the shell files that move from `App/Shell/` (README,
  "Today's shell": `MainShell`, `ShellTabBarBridge`, `SearchButton`, `FocusDriving`, `ShellDemo`,
  `ShellPreview`), and `Demo/` with its responder and fixtures), `App/{Components, Design, Media,
  Navigation, Shared}/` (with `BottomBar` moved into `Components/`), `AppTests/`, `UITests/`
  (each area owns its own subfolder there)
- `scripts/strings/native/{inventory, home, account, item, places}.ts` and their Dutch

First commit: move those shell files, delete `RevokedOverlay` and core's temporary
`App/Thuis/LegacyInventoryTab.swift` (the one sanctioned cross-area edit), add
`InventoryTabRoot` and `InventoryFeatureViews: ThuisFeatureViews`.

## Public types

FeatureInventory (the skeleton has the first four):

| Type | What |
|---|---|
| `InventoryCacheSchema` | the tables of cache-and-sync.md, migration `inventory.1-tables` |
| `InventorySyncTrigger`, `InventorySyncing` | the sync loop's interface |
| `InventorySyncRequest` | the first page's query (one cursor; `scope=all` only for All) and the next page's |
| `InventoryReasons` | the reasons inventory gives texts for (= `Fixtures/reasons.txt`) |
| `InventorySyncEngine` (actor) | implements `InventorySyncing` (cache-and-sync.md, "The sync loop") |
| `ServerInventoryRepositories` | implements InventoryCore's `InventoryRepositories` (spaces/places, containers, items, QR, search) over the cache for reads and the client for writes |
| `InventoryDraftStore`, `InventoryDraftSender` | drafts in the person's local folder, sent one at a time (cache-and-sync.md, "Drafts") |
| `InventoryPhotoUploader` | photo create + content + thumbnail PUT, resumable |
| `InventoryRecognitionClient` | `recognize_suggestion_create`, `recognize_status_get` |
| `InventoryImportOffer` | migration.md: counts, mapping, bundles, POST, photos, report |
| `InventoryFeature` | `ThuisFeature` for key `inventory`: starts sync, receives events, sends drafts, opens `inventory://c/<token>`, handles the Quick Snap quick action |
| `InventoryProblemTextProvider` | `ProblemTextProvider` for `InventoryReasons.all` |

App target: `InventoryTabRoot`, `InventoryFeatureViews` (tab root; Home card "Recently added";
bottom accessory: Quick Snap; Account rows: "Inventory settings", "Add this phone's inventory"
while the offer is open).

## The port

The screens already talk to `InventoryRepositories` through `RepositoryProvider` /
`CurrentRepositories`, with three implementations (local GRDB, household HTTP, the shadow
decorator). Build 19 adds the fourth, `ServerInventoryRepositories`, makes it the only one the
live composition root provides once signed in, and keeps the protocol so screens change little.

- **Reads** come from the cache (GRDB, `InventoryCacheSchema` tables), filtered by the shell's
  `SpaceSelection` (`shows(spaceID:memberOf:)`), through the existing revision model (cache-and-
  sync.md: one bump per finished sync). They work offline.
- **Writes** call the REST operation with `If-Match` and only the changed fields (api-client.md,
  "Edits"), apply the returned row to the cache at once, then trigger a sync. Offline: refused
  with the offline text, except item creates, which become drafts.
- **Words.** The server's "places" are build 18's "spaces" (rooms); "space" now means a Thuis
  space (personal or shared). In the UI, rooms become **Locations**, Dutch **Locaties** (decided
  by the user): the "Spaces" tab becomes "Locations", "Add space" becomes "Add location", every
  English and Dutch string that means a room (including Dutch "opbergplek(ken)") says
  location(s) / locatie(s). `SpacesRepository` may keep its name in code; the API keeps "place".
- **Moves between spaces**: `inventory_{item,container,place}_move` with the target; only spaces
  where `me.mayWrite("inventory.write", in:)` holds are offered, and only when the source allows
  it too.
- **QR labels**: `inventory://c/<token>` stays the printed payload. A scan resolves from the
  cached `inventory_qr_bindings` first (offline too); only an unknown token asks
  `inventory_qr_resolve` (online). `inventory_container_qr_create`/`_delete`, `inventory_qr_bind`.
- **Photos**: list from the cache (`inventory_photos`), bytes from `GET
  /api/v1/files/{file_id}/content` cached under `Library/Caches/Thuis/photos/`; upload through
  `InventoryPhotoUploader` (full picture at most 10 MiB, thumbnail 320 px at most 1 MiB; WebP from
  the existing capture pipeline is accepted).
- **Search** runs over the cache with the existing tokenizer and ranking (offline, instant).
- **Photo suggestions**: `recognize_suggestion_create` with the photo's real type: the capture
  pipeline makes WebP, so send `Content-Type: image/webp` (JPEG, PNG and GIF are accepted too;
  HEIC is not), at most 5 MiB, `name_hint` (at most 80 characters), `language` (`nl`/`en`).
  Hidden when `recognize_status_get` says it is not configured, or when the person may not write
  inventory. Limits (6 a minute, 60 an hour per person, 500 a day per household) arrive as 429
  `recognize.too_many` or 503 `recognize.busy`: show the reason's text; never retry on a timer.
- **Live updates**: `InventoryFeature.receive` syncs (debounced 1 s) on `inventory.*`, `space.*`,
  `person.*` and `.reset`.

## Spaces, drop zones and rights

- **Where new things go**: `NewThingSpace.resolve(permission: "inventory.write", ...)` (core.md):
  Add and Quick Snap put a new item in the chosen space when one is chosen; under My spaces or
  All, in the remembered space, else the only writable one, else a picker. Quick Snap shows
  "Into: <space>" on its capture screen and never asks twice in a row. A new place goes to the
  same space; a new container to its place's space.
- **Drop zones**: every space has one (a place with kind `drop_zone` and its container). The Drop
  zone screen and its badge cover the spaces the selection shows that the person may write in:
  one section per space with the space's name when there are several, unsorted counts summed for
  the badge. The app shows its own name for it ("Drop zone"/"Afzetplek") whatever the server
  stores. The drop zone takes no containers (the server answers 409): the UI never offers it as a
  target for a container.
- **Rights**: every write button checks `me.mayWrite("inventory.write", in: row.space_id)`; a
  viewer or a house-sitter sees the same screens without Add, Edit, Move, Delete, labels and
  Quick Snap; Quick Snap's accessory is hidden when no space is writable. Build 18's screens ask
  `AppContainer.mayWrite(inSpace:)` (the item's, box's or location's Thuis space) and
  `mayWriteAnywhere`: the item screen drops Replace photo, Edit details, Move, the stepper and
  Delete (an item only on this phone keeps Delete); the box screen its Add here, camera, Edit,
  label and steppers; the location screen New container and Edit; Locations its New location;
  Home its Quick Snap, quantity chips and empty-state Add.

## Refusals

Most inventory refusals have no reason (backend inventory.md, "API rules"): prevent them in the
UI and word the rest per operation, in `native/inventory.ts`:

| Refusal | Prevent by | Words when it still happens |
|---|---|---|
| 409 drop zone rules (container into, rename, delete, move, label the drop zone) | never offering them | "The drop zone can't be changed." |
| 409 more than 20 photos | disabling Add photo at 20 | "An item can have at most 20 photos." |
| 409 restore a child of a deleted parent | offering restore on the parent | "Restore the container first." |
| 409 photo already has a picture | never re-uploading other bytes to a photo | (internal; log) |
| 412, 404, 403 | - | api-client.md |

## Composition

`AppContainer` (InventoryAppModels) keeps composing the inventory screens. Its
`thuis(feature:platform:)` factory takes what core passes in (the `InventoryFeature` over
`ThuisDependencies`); the household client, `SyncCoordinator`, the Vercel `RecognitionClient`
and pairing are gone (see "Retired"). `AppBoot` and onboarding lose the
"join your household" and local-only paths (sign-in replaces them); the database model still
opens the legacy database, read-only, for the import offer only.

## Screens that change

- **Onboarding ("How it works")**: rewritten for Thuis: things live on the household's server,
  the phone keeps a copy for offline use, Quick Snap, labels. No "join your household", no
  "everything stays on this phone".
- **Inventory settings** (`App/Screens/Inventory/InventorySettingsScreen.swift`, build 18's
  Settings without its Household and Backup rows and the pairing screens): what is about the
  inventory (default container view, labels, demo in Debug). Its old Privacy screen goes; core's Privacy screen replaces it
  (core.md, "Account"); inventory reviews core's paragraph about inventory and photos.

## Retired (migration.md)

Household client and shadow, Worker backup and photo sync, Vercel recognition, pairing and join
flows, the removed-phone overlay, `INV*` config reads. Kept: `HouseholdDump`, the legacy
`DatabaseStore` (read-only) and its migrations (for the copy), `ImageStore`,
`RecoveryCodeStore` (read, for Account), the household session store (read, to know the phone was
paired), the QR label scheme, and `HouseholdHttpError`/`describeError` (the server's refusals
and the demo's failing reads still use them).

Deleted in build 19, with their tests, previews, gallery entries, fixtures and copy:

- **InventoryNetwork**: `HouseholdClient`, `HouseholdEndpoints`, `HouseholdWire`,
  `ReachabilityHub`, the Vercel `RecognitionClient` (`RecognitionContract` keeps only the result
  types `InventoryRecognitionClient` answers in), `SyncClient` and `SyncContract`, and the
  transport layer (`HTTPTransport`, `TotalTimeout`, `WireFormat`, `ImageMediaType`,
  `NetworkTelemetry`); the contract fixtures and their generators went with them.
- **InventoryServices**: the household session, importer, photo cache, shadow mirror,
  `HTTPRepositories`/`HTTPItemsRepository` and `ShadowingRepositories`; `SyncCoordinator`,
  `BackupService`, `PhotoSyncService`, `RestoreService`, the sync account store; the production
  recogniser in `FastCapture`.
- **InventoryStorage**: snapshot and restore (`DatabaseStore+Snapshot`), the join and
  import-offer preferences (`HouseholdJoinPreferences`), the unpaired-notice and last-backup
  preferences.
- **InventoryCore**: `AppConfig`, the recovery and household codes (`Codes`, `AccountID`) and
  `JoinFailure`.
- **InventoryAppModels**: `HouseholdModel`, `HouseholdPairedModel`, `ConnectionModel`,
  `JoinFormModel`, `JoinRules`, `UnpairedNoticeModel`, `SyncModel`, `AppLifecycle` (the sync and
  connection handlers), `AppActivity`, the Settings and Backup screen models and the account
  demo; `RepositoryProvider` moved to `Composition/` and now picks the server or the demo's
  overlay. Home lost its unpaired notice, its "reconnecting" line and its settings gear; the
  delete and camera copy always speaks of this phone.
- **InventoryTestSupport**: `StubServer` (its last users were the deleted network tests).
- **App**: `SettingsScreen`, `HouseholdScreen`, `BackupScreen`, the old `PrivacyScreen`, the
  join form, `CodeInput`, `SettingsRow` (`FactRow` stays), the connection banner (Thuis's
  `OfflineLine` fills its slot), the overlay window's removed-phone capture, the
  `-demoHousehold` launch argument and the `account` demo area. The demos that needed a failing
  or hanging server, or a recognition answer, use `DemoRepositories` gates
  (`AppContainer.preview(repositoryOverlay:)`) and an in-app recogniser
  (`AppContainer.preview(recognizer:)`) instead.
- **Strings**: `native/account.ts` (the Backup screen's copy). Build 18 keys in `strings.ts` stay
  in the catalog, unread by native code (the React Native app that read them has left the repository).

## Strings

New copy in `native/inventory.ts` (group `inventory`): import offer and report, drafts ("Waiting
for internet", "This item may have been added already", the sign-out count), offline refusals,
412 "changed on another device", the refusals table above, sync and recognition problem texts.
Renamed copy for Locations (Locaties) in `native/places.ts`/`home.ts` and their Dutch. Build 18 copy in
`scripts/strings/i18n/strings.ts` is the React Native app's: where a build 18 string must change for Thuis,
add a new native key and move the call site to it (the generator refuses a native key that
overrides one from `strings.ts`); never edit `strings.ts`.

## Tests

Unit (FeatureInventoryTests, recorded fixtures): every sync rule (reset, `dropped_space_ids` on a
middle page, version compare, tombstones, departures both ways, cursor stored only after the last
page, resume after a failure mid-way, `sync_restart`, 403 keeps drafts), the scope switch with one
cursor (cache-and-sync.md), repository reads per `SpaceSelection`, writes with `If-Match`, only
changed fields, and 412/404 handling, drafts (cache-and-sync.md, "Drafts"), photo upload resume,
offline QR resolve from the cache, bundle mapping from the build 18 fixture database, rights (no
write offered to a viewer). Performance (InventoryPerformanceTests, PERFORMANCE.md budgets): search
and list reads over the cache filled with the 10 000-item fixture, guarded like today's local
reads, and a full sync page applied within its budget. Existing inventory tests keep passing or
move with the code they test. App-hosted: the import offer end to end against a replaying
transport. UI: add an item with a photo, find it by search, move it. Screenshots: every changed
screen, light, dark, Dutch.

## Decisions (build 19)

Where this contract was silent, inventory decided as follows.

- **One tab, build 18's sections in its accessory.** The Inventory tab's root is build 18's screens
  (`InventoryTabRoot` over `AppContainer.thuis(feature:platform:)`). A TabView inside core's tab bar
  showed two tab bars, so build 18's five tabs (Home, Locations, Add, Scan, Drop zone) are a
  section bar in the tab's bottom accessory (`InventorySectionBar`): Add still opens on a tap and
  Quick Snap on a long press, with the same accessibility actions; the captions hide when the
  accessory is inline. Each section keeps its own navigation stack. The first section reads
  **Overview** (`inventory.sections.overview`; Dutch keeps "Start"), not build 18's "Home",
  which would sit right above Thuis's own Home tab; its VoiceOver label follows. On an iPad the
  section bar runs along the bottom edge whichever way Thuis's tabs show: with the floating tab
  bar at the top in portrait, beside the sidebar in landscape (or once the sidebar is opened).
  While the Scan section shows its camera, Thuis's top bar and sidebar take the dark appearance,
  as build 18's bar did (`InventoryCameraChrome`), so the selected tab stays readable; the
  section bar keeps its look.
- **Build 18's screens read the server.** `RepositoryProvider` hands the screens
  `ServerInventoryRepositories` when the feature is present; the container's own database is an
  in-memory one that exists only for the boot gate and preferences, and nothing opens or migrates
  `Documents/SQLite/inventory.db` except the import offer's read-only copy.
- **Home is titled "Inventory"** (Voorraad) and its where-line says "In Thuis, with a copy on this
  phone", "Offline" or "Last updated …" from the sync state; the settings gear is gone (Account ›
  Inventory settings replaces it).
- **The drop zone is one list.** In "All spaces" and "My spaces" the drop zones of every space in
  the selection are shown together, newest first, as build 18's one drop zone was; filing moves the
  item into the chosen container, in whichever space that is (a move between spaces). The rows do
  not name their space yet (build 18's row has no place for it).
- **Where new things go.** The space a person last added to, when they may still write in it,
  else their personal space (build 18 had one space; Thuis needs a default for the Add sheet and
  Quick Snap).
- **"Wachtrij" stays** the Dutch for the drop zone (build 18's word, in every screen).
- **Locations.** Build 18's "rooms/spaces" are Locations (Locaties); a Thuis space stays a
  space (ruimte). The generator refuses a native key that overrides one from `strings.ts`, so the
  renamed copy is new keys under `locations` in `native/places.ts`, the call sites use them, and
  build 18's old keys stay unused in `strings.ts` (which this area does not edit).
- **How it works** keeps build 18's title and layout, lists the server, the copy on this phone,
  Quick Snap and labels (`inventory.onboarding`), and offers only Start; it is replayed from
  Inventory settings. The completion flag is build 18's (`onboardingCompleted`), so a phone that
  saw build 18's onboarding does not see it again.
- **The import is offered once per phone** (`thuis.import.offered`) on the Home card after the
  first sign-in, then stays in Account and in Inventory settings ("Add this phone’s inventory") until an
  import from this phone finishes. The sheet's navigation title is the short
  `inventory.importOffer.screenTitle` ("This phone’s inventory", "Voorraad van deze telefoon"):
  the row's wording did not fit beside Not now on an iPhone SE in Dutch.
- **The drop-zone card counts its words too**: "Give it a home when you have a moment." for one
  item (`home.dropZone.bodyOne`), `strings.ts`'s "Give them a home…" for more.
- **Retired configuration.** The `INV…` Info.plist keys and `INV_*` build settings went with the
  clients that read them, and `AppConfig` went with them (`BuildSettingsTests` and
  `ReleaseBundleTests` keep the keys out).
- **Build 18's UI tests** run inside the Thuis shell with `-demo YES -legacyShell YES -thuisTab
  inventory` (Debug only): the Inventory tab then holds build 18's seeded demo container; states
  that need the server to fail or hang wrap its repositories in a `DemoRepositories` gate. The
  dev-server journey (`UITests/Inventory/InventoryThuisUITests`) signs in with `THUIS_DEV_TOKEN`,
  uses the stand-in camera (`-inventoryStandInCamera YES`, simulator only) and deletes what it
  added.

## Requests to core

- `If-Match`/`If-None-Match` go out quoted since core's `ThuisHeadersMiddleware` fix (the generated
  client percent-encodes header values and the server refused `%221%22` with 422); inventory's
  repository tests check the header as sent.
- Core's `ThuisContainer.activityChanged`, `InventoryApp`'s `LegacyShellLaunch` branches and the
  overlay window's removed-phone layer were removed with `LegacyInventoryTab` (core's note).

(The drafts count at sign-out is `ThuisFeature.unsentCount()`, in the skeleton.)
