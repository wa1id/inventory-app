# Thuis on the iPhone: the contract (build 19)

Build 18 is "Voorraad", an inventory app that keeps its data on the phone and backs it up to a
Cloudflare Worker or a household server. Build 19 is **Thuis**: the same app (bundle id
`com.wystudio.inventory`, team `4BQ3BX3UHK`, `inventory://` kept) signed in to the household's
Thuis server (`https://thuis.wystudio.be`, source in `backend/`), with two modules, Inventory and
Returns. This folder is what four builders work from at the same time. It says who owns which
file, what the shared types are, and the rules for the few files everyone touches.

The design decisions it builds on are fixed (rename only the display name, the server as the
source of truth, Pocket ID sign-in through ASWebAuthenticationSession, a tab bar from `/me`,
inventory and returns on the server, plain UI copy in English and Dutch, push and Associated
Domains later, build number 19). Do not reopen them in code; raise a question instead.

| File | What it settles |
|---|---|
| [README.md](README.md) | Areas, ownership, shared files, how the areas meet, strings, tests, merge order, who builds each feature, what is left out, requests to the backend |
| [api-client.md](api-client.md) | The generated client: spec, generator, regenerating, headers, versions, edits, idempotency, paging, problems |
| [cache-and-sync.md](cache-and-sync.md) | The cache, the inventory sync loop, drafts, offline rules, conflicts, live updates |
| [sign-in.md](sign-in.md) | First run, sign-in, invites, passkeys, the session's whole life, the share extension's session |
| [dev-loop.md](dev-loop.md) | The shared local server, the simulator against it, signed in without a passkey, demo mode |
| [migration.md](migration.md) | The first launch of build 19 for someone with Voorraad data; nothing may be lost |
| [release.md](release.md) | What the release checks assert, what build 19 changes, signing, and the cut-over runbook |
| [core.md](core.md) | Area **core** |
| [inventory.md](inventory.md) | Area **inventory** |
| [returns.md](returns.md) | Area **returns** |
| [label-editor.md](label-editor.md) | Area **label editor** (label import, share extension, crop editor, print step) |

Backend sources this relies on (read them, never edit them): `backend/docs/contracts/{README,
inventory,returns,render}.md`, `backend/CONVENTIONS.md` §5 (problems), §10-11 (identity, events,
printing), `backend/README.md` (endpoints, CLI), and the admin console's returns pages
(`backend/modules/returns/src/console/`), which show the intended behaviour and English wording.
The backend is still being finished in the main tree: core re-reads the reasons and the OpenAPI
document before each merge (api-client.md, "Regenerating").

## Areas

Four areas, four builders. Each owns its files outright; nobody edits another area's files. A
change you need in someone else's file is a line in their "Requests" list (below) or a message to
them, never an edit. Every file under `native-ios/` has exactly one owner; a file not listed here
belongs to core until core hands it over.

| Area | Owns | Depends on |
|---|---|---|
| **core** | `Packages/InventoryKit/Sources/{ThuisAPI,AppCore}/`, `Tests/AppCoreTests/`, `openapi/`, `scripts/openapi/`, `scripts/dev/`, `App/InventoryApp.swift`, new `App/Thuis/` (composition root, sign-in, the outer tab shell, space switcher, account, sessions, privacy, notifications, Debug dev launch and demo transport), the shell files that stay app-wide (below), `App/Resources/` (Info.plist, InfoPlist.xcstrings, Assets.xcassets, entitlements, privacy manifest), `ShareExtension/{ThuisShare.entitlements,PrivacyInfo.xcprivacy}`, `Config/`, `project.yml`, `Package.swift`, `scripts/mac.sh`, `scripts/release/`, `docs/RELEASE.md`, `docs/spec/DECISIONS.md`, `README.md`, `docs/CONVENTIONS.md`, `scripts/strings/generate.mjs`, `scripts/strings/native/thuis.ts` | nothing |
| **inventory** | `Sources/FeatureInventory/`, `Tests/FeatureInventoryTests/`, everything already in `Sources/{InventoryCore,InventoryStorage,InventoryNetwork,InventoryServices,InventoryAppModels}/` and their tests, `Tests/InventoryPerformanceTests/`, `App/Screens/{Home,Places,Item,Add,Capture,Labels,Account,Shared}/`, new `App/Screens/Inventory/` (the tab, the shell files that move there, below, and its demo), `App/{Components,Design,Media,Navigation,Shared}/`, `AppTests/`, `UITests/` (each area owns its own subfolder there), `scripts/strings/native/{inventory,home,account,item,places}.ts` | core |
| **returns** | `Sources/FeatureReturns/`, `Tests/FeatureReturnsTests/`, new `App/Screens/Returns/` (and its demo), `AppTests/Returns/`, `UITests/Returns/`, `scripts/strings/native/returns.ts` | core; label editor's `LabelImportFlow`, `LabelCropEditor`, `LabelPrinting` |
| **label editor** | `Sources/{LabelEditor,LabelEditorUI}/`, `Tests/LabelEditorTests/`, `ShareExtension/` (except its entitlements and privacy manifest), new `App/Screens/LabelImport/` (and its demo), `AppTests/LabelImport/`, `UITests/LabelImport/`, `scripts/strings/native/labelEditor.ts` | core |

`App/Screens/Account/` stays inventory's: it becomes "Inventory settings" (inventory.md). Core's
Account, Sessions and Privacy screens are new, in `App/Thuis/Account/`, and show each feature's
rows through `ThuisFeatureViews.accountRows()`.

**Today's shell (`App/Shell/`), file by file.** Most of it is the Inventory tab's own behaviour.

| File | Owner in build 19 | What becomes of it |
|---|---|---|
| `RootView`, `BootView`, `ShellAppDelegate`, `ShellOverlayWindow`, `ToastHost`, `ShellHaptics`, `ShellPlatform`, `ShellEnvironment`, `ScreenFrame`, `ShellDialogs` | core | stay in `App/Shell/`; app-wide (boot by session state, quick actions handed to features, toasts, dialogs, the screen frame every area uses) |
| `ConnectionBanner` | core | rewritten as the offline line ("You're offline. Showing what's on this phone."), cache-and-sync.md "Offline" |
| `MainShell`, `ShellTabBarBridge` (Add tap and Quick Snap long press), `SearchButton`, `FocusDriving`, `ShellDemo`, `ShellPreview` | inventory | move to `App/Screens/Inventory/` in inventory's first commit and become the Inventory tab's insides |
| `BottomBar` | inventory | moves to `App/Components/` (UI kit; every area uses it, inventory owns it) |
| `RevokedOverlay` | inventory | deleted with the household client (a removed phone is now a 401, sign-in.md) |

Until inventory's `InventoryTabRoot` lands, core shows today's `MainShell` inside the Inventory
tab through one temporary file, `App/Thuis/LegacyInventoryTab.swift`. **The one sanctioned
cross-area edit:** inventory deletes that file in the commit that adds its own tab root.

Other files without an owner before: `App/Screens/Shared/` (`FoundationGallery`,
`PlacePickerHost`) is inventory's; `App/Resources/InfoPlist.xcstrings` and `Assets.xcassets` are
core's (an area that needs images adds `<Area>.xcassets` in its own folder); `docs/UI-KIT.md`,
`docs/PERFORMANCE.md` and `docs/spec/` stay with their current owners (inventory for the UI kit
and performance, core for `DECISIONS.md`).

### Shared files, and the rule for each

The skeleton already declares every target, product and dependency below, so most areas never
need to touch these files. When you must, keep the change inside your own marked block and
small; whoever merges second resolves by keeping both blocks.

| File | Rule |
|---|---|
| `Packages/InventoryKit/Package.swift` | Owned by core. Targets, products and dependencies for all areas are declared. An area that needs another dependency between existing targets adds it to its own target's `dependencies:` only. New SwiftPM packages: ask core (CONVENTIONS: justify each in the report). AppCore, LabelEditor, LabelEditorUI and FeatureReturns are linked by the share extension: nothing in them or their dependencies may use extension-unsafe API (`UIApplication.shared`; InventoryStorage is therefore not a dependency of AppCore). |
| `project.yml` | Owned by core. The ThuisShare target is owned by label editor: label editor may change its `settings`, `sources` and `dependencies` only. Nobody else edits it. |
| `App/Resources/Info.plist` | Owned by core. Label editor adds the document types block (`CFBundleDocumentTypes`, `LSSupportsOpeningDocumentsInPlace`) inside the `<!-- label editor: document types -->` markers core adds; nothing else. |
| App routing (`App/InventoryApp.swift`, `App/Thuis/ThuisRouter.swift`) | Owned by core. Each area exposes its links through `ThuisFeature.open(_:)`, `open(notification:)` and `handleQuickAction(_:)` (below); core wires them. A feature never adds a case to core's router itself: it asks. |
| `InventoryAppModels/Navigation/{DeepLink,Router}.swift` | Inventory's, for the Inventory tab only (`inventory://c/<token>` keeps working). |
| `scripts/strings/generate.mjs` | Owned by core. `NATIVE_AREAS` already lists `thuis`, `inventory`, `returns`, `labelEditor`. |
| `scripts/strings/locales/nl.ts` | Shared. Each area edits only between its own `// --- Thuis area: <area>` and `// --- end <area> ---` markers (already in the file), and inventory also edits its existing groups (`home`, `spaces`, ...). Never reorder or reformat other blocks. |
| Generated outputs (`L10n.swift`, `Localizable.xcstrings`, the parity fixtures, `ThuisAPI/Generated/`, the `reasons.txt` fixtures) | Never edit by hand and never resolve a conflict in them by hand: take either side and regenerate (`node native-ios/scripts/strings/generate.mjs`, `scripts/openapi/generate.sh`, `node scripts/openapi/reasons.mjs --write`). |

## How the areas meet

These types are in the skeleton (AppCore unless named otherwise). Signatures may grow (core adds
members), but nothing listed is renamed or removed without telling every area.

- **Client.** `ThuisClientFactory.make(config:session:appVersion:transport:) -> Client` builds the
  one `ThuisAPI.Client`. Areas receive the `Client` from the composition root; they never build
  one. Operations are named after the server's operation ids (`inventory_item_update` ->
  `client.inventoryItemUpdate(...)`).
- **Problems.** `ThuisProblem` (status, `ProblemCode`, `reason`, `params`, `type`, `detail`,
  `retryAfter`), built from any `Components.Schemas.Problem`. `ProblemTexts` is the registry; each
  area registers one `ProblemTextProvider` that claims exactly its reasons (`InventoryReasons.all`,
  `ReturnsReasons.all`, `LabelEditorReasons.all`; core has no reasons of its own today). Screens
  show `problemTexts.text(for:)`, never `title`.
- **Versions, keys and edits.** `RowVersion` (`ETag` <-> `If-Match: "3"`), `IdempotencyKey.make()`,
  `FieldChange` (send only what the person changed; api-client.md "Edits"), `FileNameHeader`
  (percent-encoded `X-File-Name`).
- **Session.** `SessionTokenProvider` (what the client asks), `SessionStore` (Keychain),
  `ThuisSession` (with the `origin` that issued it), `SessionState`, `SignedOutReason`,
  `SignInRequest` (PKCE, login and invite URLs), `SignInCallback`, `SignInFailure`.
- **Who, where, and may they.** `ThuisAccount` (`userID`, `me`, `selection`, `isOnline`,
  `refreshMe()`; core implements it), `SpaceSelection` (`.mySpaces`, `.space(id:)`, `.all`, with
  `listScope`, `spaceID`, `inventorySyncScope`, `shows(spaceID:memberOf:)`), `Me.mayWrite(_:in:)`,
  `Me.writableSpaces(for:)` and `NewThingSpace.resolve(...)` (core.md, "Rights" and "Where new
  things go"). The server's `?scope=mine` means the personal space only: never send it.
- **Live updates.** `EventStreamMessage` (`.event(ThuisEvent)`, `.reset`, `.closed(reason)`),
  `EventSubscriber` (main actor; filter by `event.module`).
- **Cache.** `ThuisCache` (one GRDB file) and `CacheSchema` (one per area: `area`, migrations named
  `<area>.<n>-<what>`, `erase`). `InventoryCacheSchema` is inventory's; returns adds
  `ReturnsCacheSchema` in FeatureReturns. Data that exists only on this phone (inventory's drafts)
  is never in the cache: it goes under `ThuisDependencies.localDataDirectory`.
- **Features.** `ThuisFeature` (an `EventSubscriber` with `key`, `static make(ThuisDependencies)`,
  `start()`, `stop()`, `open(_ url:)`, `open(notification:)`, `handleQuickAction(_:)`,
  `unsentCount()`),
  `ThuisDependencies` (config, client, cache, problem texts, account, local data folder),
  `ThuisNotificationRef`, `ThuisModuleKey` (`inventory`, `returns`). In the app target,
  `ThuisFeatureViews` (core, `App/Thuis/ThuisFeatureViews.swift`): `tabRoot()`, `homeCard()`,
  `bottomAccessory()`, `accountRows()`. Each feature area implements both once; core's
  composition root lists the features in one place and needs no further edits for them.
- **Label editor for returns.** LabelEditorUI exposes `LabelImportFlow` (file in; upload, frame,
  preview, **print**; reports the case id) and `LabelCropEditor(labelID:)`; returns calls them
  from its screens ("Import a label", "Edit label", "Add a new label"). LabelEditor declares
  `LabelPrinting` (`statusLine()`, `print(caseID:)`, `printAgain(caseID:)` returning
  `LabelPrintOutcome` with returns' words); returns' `ReturnsPrinter` implements it and the hosts
  (the app, the share extension) pass it in. Returns never draws crop geometry; the label editor
  never builds a print request.

The composition root (`App/Thuis/ThuisContainer.swift`, core) builds config, session, client,
cache, event stream and `ProblemTexts`, then `ThuisDependencies`, then each area's feature object
from it, in that order. Inventory's existing `AppContainer` keeps composing the inventory screens
and gets the Thuis pieces passed in (inventory.md, "Composition").

## Strings

Every user-visible string goes through `scripts/strings` (CONVENTIONS: copy comes from `L10n`),
in English and Dutch, in the same commit. New copy goes in the area's native file
(`native/<area>.ts`, one top-level group per area: `thuis`, `inventory`, `returns`,
`labelEditor`) and its Dutch between the area's markers in `locales/nl.ts`; never in
`src/i18n/strings.ts` (the React Native app's file, outside `native-ios/`). Inventory may keep
adding to its existing native files (`home`, `item`, `places`, `account`).

Wording: plain words, the admin console's English as the reference for returns and the label
editor ("Print", never "Print on Zebra"; "Fit", "Actual size", "Rotate"; "Remember this position
for <shop>"). No technical words in copy (no "sync", "server", "token", "SSE", "412").

**Server reasons.** Each area writes one text per reason it owns, under `<group>.problems`, with
the reason's params as function arguments where the text uses them (`too_long: (field, max) =>`).
Lookup maps cannot hold functions, so each provider is a hand-written `switch reason` in Swift
that calls the accessors.

| Owner | Reasons |
|---|---|
| core | the code texts: `unauthenticated`, `forbidden`, `not_found`, `conflict`, `precondition_failed`, `payload_too_large`, `unsupported_media_type`, `invalid`, `precondition_required`, `too_many_requests`, `unavailable`, `internal`, unknown (api-client.md, "Problems"), and the sign-in callback's `error=` values (`SignInFailure`). No `identity.*`, `authz.*` or `platform.*` reason exists today; one that appears is core's. |
| inventory | `inventory.*` (`sync_restart`) and `recognize.*` (`not_configured`, `busy`, `not_working`, `timeout`, `too_many`, `photo_too_large`, `photo_type`, `photo_empty`, `photo_cut_off`, `hint_too_long`) |
| returns | `ReturnsReasons.all`: the field, owner, receipt (`receipt_in_use` too), shop (`shop_changed` too), template, state-machine and print reasons (`print_in_progress` too), `list_restart`, and the kernel's `printing.no_printer`, `printing.key_reused`, `printing.not_cancellable` (a return's print passes them through; nothing else prints in build 19) |
| label editor | `LabelEditorReasons.all`: `file_*`, `upload_interrupted`, `too_many_pages`, `page_too_large`, `no_such_page`, `frame_invalid`, `preview_size`, `render_*` |

The server's lists are files, not memory: `node native-ios/scripts/openapi/reasons.mjs --write`
reads the backend's sources (read-only; string literals of the modules minus permissions, entity
names, notification kinds and jobs, plus every kernel `.reason("..")`) and writes each area's
`Tests/<Area>Tests/Fixtures/reasons.txt`; each area's test requires its provider's set to equal
its file. `--check` (core, before each merge) fails when the server gained or lost a reason.

**A reason no area knows** (a server newer than the app): in English the app shows the server's
`detail`, which is English written for people (the backend contract's own fallback); in Dutch it
shows the code's text, never English. `ProblemTexts(language:fallback:)` does this; areas do
nothing. `conflict` and `not_found` have code texts because many refusals carry no reason (most
inventory 409s): areas prevent those in their UI and word the rest per operation.

**Notification kinds** (in-app now, push later): core adds `thuis.notifications.<kind>.title`
and `.body` in en and nl for every kind the server sends: the contracts README table
(`printing.job_printed`, `_expired`, `_failed`, `returns.drop_off_due`, `refund_due`,
`refund_due_yesterday`, `refund_overdue`) worded exactly as there, plus the kernel's
`identity.person_joined` (`[name]`) and the admin's `system.backup_failed`, `backup_overdue`
(`[job, hours]`), `backup_recovered`, `storage_low` (`[free_percent]`) and `storage_recovered`
(`backend/crates/kernel/src/status/notice.rs`, `identity/record.rs`). An unknown kind shows the
server's English `title`/`body` in English and a plain "Something needs your attention" in
Dutch. For push later the keys must be plain catalog keys (`printing.job_printed.title`): core.md
says how.

## Tests

CONVENTIONS apply (Swift Testing, `ManualClock`, test type names start with the area's name:
`AppCore...`, `FeatureInventory...`, `FeatureReturns...`, `LabelEditor...`). Per area:

- **Package unit tests** (`scripts/mac.sh test`, macOS host): everything that is not a view.
  Server responses come from `Fixtures/<operation_id>.<case>.json`, recorded from the shared dev
  server (dev-loop.md), fed through a `ClientTransport` that replays them (the skeleton's
  `AppCoreClientTests` and `FeatureInventorySyncScopeTests` show the pattern). No network.
- **App-hosted tests** (`mac.sh apptest`): the Keychain (needs signing), the composition root
  (including: every reason in every `reasons.txt` is claimed by exactly one provider of the real
  registry), anything touching UIKit.
- **UI tests** (`mac.sh uitest`): at most three per area, the flows a person would notice broken:
  core sign-in with the dev session and switching space; inventory add and find an item;
  returns print and mark dropped off; label editor import, Fit, Rotate, save, print. They read
  `THUIS_DEV_TOKEN` (mac.sh forwards every `THUIS_DEV_*`) and skip when it is not set.
- **Screenshots** of every new screen in light, dark and Dutch (`APPEARANCE=dark mac.sh run`,
  `-AppleLanguages '(nl)'`), against the demo transport (dev-loop.md, "Demo mode") so they need
  no server.

Existing tests keep passing at every merge. Tests of retired code (Worker backup, household
client, Vercel recognition) move or go with the code, in the same commit (migration.md).

## Merge order

1. **core** first, alone. Its first commit, before anything else depends on it: the signing
   check of the shared Keychain group (release.md, "Signing", step 1), because the session
   store's design depends on its outcome. Then the shell, sign-in, session, client, events,
   cache base, the rename (Info.plist **and** InfoPlist.xcstrings) and the plist, project and
   release changes, and the shared dev server (dev-loop.md). The others branch from the skeleton
   and rebase on core when it lands.
2. **label editor** and **inventory**, in either order: they share no files.
3. **returns** last: its screens use LabelEditorUI's flows and implement `LabelPrinting`.

Each merge: `mac.sh test`, `mac.sh build`, `mac.sh apptest`, the strings `--check` and
`check.mjs`, `node --test 'native-ios/scripts/strings/*.test.mjs'`, `prepare.mjs --check` against
the current server document and `reasons.mjs --check` all pass.

## Who builds what

Every feature of build 19 and every gap the review found, with its owner. A row marked
**left out** is not in build 19, for the reason given.

| Feature | Owner | Where specified |
|---|---|---|
| Sign-in, invites received (QR, `thuis://invite/<code>`), passkey setup, sessions, sign-out | core | sign-in.md |
| Tab bar from `/me` with the app's own titles; Home with module cards and notifications | core | core.md |
| Space switcher with "My spaces", each space, and "All spaces" for the admin | core | core.md |
| Rights: no write offered where the role is viewer or the permission is missing | core (helpers), each area (its buttons) | core.md "Rights" |
| Where new things go (items, places, labels, returns without a label) | core (rule), each area (picker) | core.md "Where new things go" |
| Notification texts for every kind, `system.*` and `identity.person_joined` included; opening them | core (list, texts), returns (`returns.*`, `printing.*` through `returns_print_find`) | core.md, returns.md |
| Privacy screen for the server model, return labels included | core | core.md "Account" |
| Onboarding ("How it works") and Inventory settings without Household and Backup | inventory | inventory.md "Screens that change" |
| Rename in Info.plist and InfoPlist.xcstrings (name, usage texts), checked by check-release | core | release.md |
| Share extension: privacy manifest, `CFBundleLocalizations`, Debug local networking | core (manifest), label editor (plist) | release.md, label-editor.md (done in the skeleton) |
| Inventory on the server, drafts, offline browsing and search, offline QR scanning from cache | inventory | inventory.md, cache-and-sync.md |
| Drop zone per writable space, Quick Snap's target space | inventory | inventory.md "Spaces" |
| Search performance guard on the cache (10 000 items, PERFORMANCE.md) | inventory | inventory.md "Tests" |
| Import offer for every phone with legacy rows, paired phones included; report of skipped rows and photos only in the old backup | inventory | migration.md |
| Cut-over runbook (invites first, household import twice, Worker kept until backups are imported) | core | release.md "Cut-over" |
| Returns tab, cases, actions, money summary, reminders in the list | returns | returns.md |
| Printer state shown before Print (`printing_status_get`) | returns (`LabelPrinting.statusLine`) | returns.md "Print" |
| Shops with their remembered label positions (list, delete) | returns | returns.md "Shops" |
| Label import: Open in Thuis, share extension, Files, Photos, camera, **Paste** | label editor | label-editor.md |
| Drop a label file on the Returns tab (iPad drag and drop) | returns (the drop target), label editor (the flow) | returns.md |
| Print at the end of the import flow, in the app and in the share extension | label editor (step), returns (`ReturnsPrinter`) | label-editor.md "Print step" |
| Fit from `suggested` or the suggestion endpoint; "Remember this position" as the console does it | label editor | label-editor.md |
| Shared dev server with pdfium, a fake print agent, per-builder people, session minting | core | dev-loop.md |
| `DECISIONS.md` (name now Thuis; U12 replaced by the OpenAPI contract), native README, CONVENTIONS | core | core.md "Docs" |
| App Store Connect app name Voorraad -> Thuis | the user (App Store Connect), core (runbook step) | release.md |
| **Left out:** creating invites in the app | - | The admin invites from the console, which has the full form (name, language, preset, spaces and roles) and shows the QR to scan; the app would need presets and space pickers for a rare admin task. Receiving invites stays. |
| **Left out:** the system status screen (`platform_system_status`) | - | The admin's phone is told through the `system.*` notifications ("your phone tells you"); the full check list stays in the console. |
| **Left out:** a signed-out, read-only view of the phone's old inventory | - | Nothing on the phone is changed, so nothing is lost by waiting; the runbook invites everyone before build 19 reaches TestFlight, so nobody waits. Keeping the local repository stack alive for this would block retiring it. |
| **Left out:** fetching photos from the Worker inside the app | - | The Worker needs the app key that build 19 stops shipping. Photos only in the old backup are listed in the import report, and the admin's `import-r2-backup` into the same space fills them by id (migration.md). |

## Requests to the backend (written down, not made)

Nothing under `backend/` changes from this work. These are asked of whoever owns the backend:

1. **`thuis admin app-session --user <id> [--device-name <name>]`**: mints an app session (as
   `POST /auth/token` would) and prints its token once. **Done**: the dev server's
   `~/thuis-dev/mint.sh` calls it (dev-loop.md), and core removed its stand-in script.
2. **Publish `ReturnsCaseFilter` and `ReturnsCaseSort` in the OpenAPI components.** **Done**
   (backend `ca4d36e`): the document defines both, and `prepare.mjs` adds nothing.
3. **`Idempotency-Key` on `inventory_item_create` and `inventory_photo_create`** (same rules as
   printing: per person and key, replay answers with the first result). **Done** (backend
   `ca4d36e`): offline drafts send their keys, and a lost response is simply retried
   (cache-and-sync.md, "Sending a draft").
4. **Agent and console operations out of the app's document**, or a tag the app can filter on.
   **Done** (backend `ca4d36e`): the server marks them with `x-thuis-audience`, and `prepare.mjs`
   drops what is marked (api-client.md, "Regenerating").
5. **The identity provider's account page on `/me`**. **Done** (backend `173828c`): `/me`
   carries `account_url` (`null` without Pocket ID), so Account shows "Passkeys" to everyone
   whenever the server signs in through Pocket ID, not only to newcomers who got
   `passkey_setup_url` on this phone (sign-in.md, "Passkeys"). `/me` still does not say whether
   the person has a passkey; the app does without it (Account never nags "Add a passkey").
6. Later: an "Open in the Thuis app" link on the invite page (`thuis://invite/<code>`), and for
   push nothing new beyond the existing `PUT /sessions/current/push`.
7. **`space_id` on `GET /api/v1/returns/summary`**, as on the case list, so the money card of one
   chosen space can show that space's own figures, drop-off ones included. **Done** (backend
   `173828c`): returns asks with it (returns.md, "One summary for one space").

## Requests between areas

Keep this list current in each area's file ("Requests to ..."). Core answers first, because the
others build on it.
