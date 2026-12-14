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
| [README.md](README.md) | Areas, ownership, shared files, how the areas meet, strings, tests, merge order, requests to the backend |
| [api-client.md](api-client.md) | The generated client: spec, generator, regenerating, headers, versions, idempotency, paging, problems |
| [cache-and-sync.md](cache-and-sync.md) | The cache, the inventory sync loop, offline rules, conflicts, live updates |
| [sign-in.md](sign-in.md) | First run, sign-in, invites, passkey setup, the session's whole life |
| [dev-loop.md](dev-loop.md) | Running the app in the simulator against a local server, without a real passkey |
| [migration.md](migration.md) | The first launch of build 19 for someone with Voorraad data; nothing may be lost |
| [release.md](release.md) | What the release checks assert today and what build 19 changes |
| [core.md](core.md) | Area **core** |
| [inventory.md](inventory.md) | Area **inventory** |
| [returns.md](returns.md) | Area **returns** |
| [label-editor.md](label-editor.md) | Area **label editor** (label import, share extension, crop editor) |

Backend sources this relies on (read them, never edit them): `backend/docs/contracts/{README,
inventory,returns,render}.md`, `backend/CONVENTIONS.md` §5 (problems), §10 (identity, events,
printing), `backend/README.md` (endpoints, CLI), and the admin console's returns pages
(`backend/modules/returns/src/console/`), which show the intended behaviour and English wording.

## Areas

Four areas, four builders. Each owns its files outright; nobody edits another area's files. A
change you need in someone else's file is a line in their "Requests" list (below) or a message to
them, never an edit.

| Area | Owns | Depends on |
|---|---|---|
| **core** | `Packages/InventoryKit/Sources/{ThuisAPI,AppCore}/`, `Tests/AppCoreTests/`, `openapi/`, `scripts/openapi/`, the app shell (`App/InventoryApp.swift`, `App/Shell/`, new `App/Thuis/`), `App/Resources/{Info.plist,Inventory.entitlements,PrivacyInfo.xcprivacy}`, `ShareExtension/ThuisShare.entitlements`, `Config/`, `project.yml`, `scripts/mac.sh`, `scripts/release/`, `docs/RELEASE.md`, `scripts/strings/native/thuis.ts` | nothing |
| **inventory** | `Sources/FeatureInventory/`, `Tests/FeatureInventoryTests/`, everything already in `Sources/{InventoryCore,InventoryStorage,InventoryNetwork,InventoryServices,InventoryAppModels}/` and their tests, `App/Screens/{Home,Places,Item,Add,Capture,Labels,Account}/`, `App/{Components,Design,Media,Navigation,Shared}/`, `AppTests/`, `UITests/`, `scripts/strings/native/{inventory,home,account,item,places}.ts` | core |
| **returns** | `Sources/FeatureReturns/`, `Tests/FeatureReturnsTests/`, new `App/Screens/Returns/`, `scripts/strings/native/returns.ts` | core; label editor's public types for "Edit label" |
| **label editor** | `Sources/{LabelEditor,LabelEditorUI}/`, `Tests/LabelEditorTests/`, `ShareExtension/` (except its entitlements), new `App/Screens/LabelImport/`, `scripts/strings/native/labelEditor.ts` | core |

`App/Screens/Account/` stays inventory's: it is today's Settings screen. Core's account and
sessions screen is new, in `App/Thuis/Account/`, and links to inventory's settings as one row.

### Shared files, and the rule for each

The skeleton already declares every target, product and dependency below, so most areas never
need to touch these files. When you must, keep the change inside your own marked block and
small; whoever merges second resolves by keeping both blocks.

| File | Rule |
|---|---|
| `Packages/InventoryKit/Package.swift` | Owned by core. Targets, products and dependencies for all areas are declared. An area that needs another dependency between existing targets adds it to its own target's `dependencies:` only. New SwiftPM packages: ask core (CONVENTIONS: justify each in the report). |
| `project.yml` | Owned by core. The ThuisShare target is owned by label editor: label editor may change its `settings`, `sources` and `dependencies` only. Nobody else edits it. |
| `App/Resources/Info.plist` | Owned by core. Label editor adds the document types block (`CFBundleDocumentTypes`, `LSSupportsOpeningDocumentsInPlace`) inside the `<!-- label editor: document types -->` markers core adds; nothing else. |
| App routing (`App/InventoryApp.swift`, `App/Thuis/ThuisRouter.swift`) | Owned by core. Each area exposes one entry view and one URL handler (below); core wires them. A feature never adds a case to core's router itself: it asks. |
| `InventoryAppModels/Navigation/{DeepLink,Router}.swift` | Inventory's, for the Inventory tab only (`inventory://c/<token>` keeps working). |
| `scripts/strings/generate.mjs` | Owned by core. `NATIVE_AREAS` already lists `thuis`, `inventory`, `returns`, `labelEditor`. |
| `scripts/strings/locales/nl.ts` | Shared. Each area edits only between its own `// --- Thuis area: <area>` and `// --- end <area> ---` markers (already in the file), and inventory also edits its existing groups (`home`, `spaces`, ...). Never reorder or reformat other blocks. |
| Generated outputs (`L10n.swift`, `Localizable.xcstrings`, the parity fixtures, `ThuisAPI/Generated/`) | Never edit by hand and never resolve a conflict in them by hand: take either side and regenerate (`node native-ios/scripts/strings/generate.mjs`, `scripts/openapi/generate.sh`). |

## How the areas meet

These types are in the skeleton (AppCore unless named otherwise). Signatures may grow (core adds
members), but nothing listed is renamed or removed without telling every area.

- **Client.** `ThuisClientFactory.make(config:session:appVersion:transport:) -> Client` builds the
  one `ThuisAPI.Client`. Areas receive the `Client` from the composition root; they never build
  one. Operations are named after the server's operation ids (`inventory_item_update` ->
  `client.inventoryItemUpdate(...)`).
- **Problems.** `ThuisProblem` (status, `ProblemCode`, `reason`, `params`, `type`, `retryAfter`),
  built from any `Components.Schemas.Problem`. `ProblemTexts` is the registry; each area registers
  one `ProblemTextProvider` that claims exactly its reasons (`InventoryReasons.all`,
  `ReturnsReasons.all`, `LabelEditorReasons.all`, core's identity and kernel ones). Screens show
  `problemTexts.text(for:)`, never `title` or `detail`.
- **Versions and keys.** `RowVersion` (`ETag` <-> `If-Match: "3"`), `IdempotencyKey.make()`.
- **Session.** `SessionTokenProvider` (what the client asks), `SessionStore` (Keychain),
  `ThuisSession`, `SessionState`, `SignedOutReason`, `SignInRequest` (PKCE, login and invite URLs),
  `SignInCallback`, `SignInFailure`.
- **Live updates.** `EventStreamMessage` (`.event(ThuisEvent)`, `.reset`, `.closed(reason)`),
  `EventSubscriber` (main actor; filter by `event.module`).
- **Cache.** `ThuisCache` (one GRDB file) and `CacheSchema` (one per area: `area`, migrations named
  `<area>.<n>-<what>`, `erase`). `InventoryCacheSchema` is inventory's; returns adds
  `ReturnsCacheSchema` in FeatureReturns.
- **Shell.** `ThuisFeature` (an `EventSubscriber` with `key`, `start()`, `stop()`),
  `ThuisModuleKey` (`inventory`, `returns`), `SpaceSelection` (`.mine`, `.space(id:)`, `.all`).
  Each feature area gives core: a `ThuisFeature` object, a root view for its tab
  (`InventoryTabRoot`, `ReturnsTabRoot`), an optional Home card view, and a URL handler
  `func open(_ url: URL) -> Bool` for its own links.
- **Label editor for returns.** LabelEditorUI exposes `LabelImportFlow` (file in, case out) and
  `LabelCropEditor(labelID:)`; returns calls them from the case screen ("Edit label", "Add a
  new label"). Returns never draws crop geometry itself.

The composition root (`App/Thuis/ThuisContainer.swift`, core) builds config, session, client,
cache, event stream, problem texts and `ProblemTexts`, then each area's feature object from them,
in that order. Inventory's existing `AppContainer` keeps composing the inventory screens and gets
the Thuis pieces passed in (inventory.md, "Composition").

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
that calls the accessors. The reason sets:

| Owner | Reasons |
|---|---|
| core | the kernel codes (`unauthenticated`, `forbidden`, `not_found`, `conflict`, `precondition_failed`, `payload_too_large`, `unsupported_media_type`, `invalid`, `precondition_required`, `too_many_requests`, `unavailable`, `internal`, unknown), the sign-in callback's `error=` values (`SignInFailure`), and any `identity.*`, `authz.*`, `platform.*`, `printing.*` reason |
| inventory | `inventory.*` (`sync_restart`) and `recognize.*` (`not_configured`, `busy`, `not_working`, `timeout`, `too_many`) |
| returns | `ReturnsReasons.all`: the field, owner, receipt, shop, template, state-machine and print reasons, `list_restart` |
| label editor | `LabelEditorReasons.all`: `file_*`, `upload_interrupted`, `too_many_pages`, `page_too_large`, `no_such_page`, `frame_invalid`, `preview_size`, `render_*` |

A test in each area lists the reasons from `backend/modules/<module>/src/errors.rs` (read with
`grep`, at test-writing time, into the area's Fixtures as `reasons.txt`) and checks its provider
covers them. The main tree may still add reasons while this is built; core re-reads them before
the merge (release.md, "Before upload").

**Notification kinds** (in-app now, push later): core adds `<kind>.title` and `<kind>.body` keys
for every kind in the backend contracts README ("Notification kinds") in en and nl, exactly as
that table words them, under `thuis.notifications`. For push later they must be plain catalog
keys `printing.job_printed.title` in the main app's `Localizable.xcstrings`: core.md says how.

## Tests

CONVENTIONS apply (Swift Testing, `ManualClock`, test type names start with the area's name:
`AppCore...`, `FeatureInventory...`, `FeatureReturns...`, `LabelEditor...`). Per area:

- **Package unit tests** (`scripts/mac.sh test`, macOS host): everything that is not a view.
  Server responses come from `Fixtures/<operation_id>.<case>.json`, recorded from a local server
  (dev-loop.md), fed through a `ClientTransport` that replays them (the skeleton's
  `AppCoreClientTests` shows the pattern). No network.
- **App-hosted tests** (`mac.sh apptest`): the Keychain (needs signing), the composition root,
  anything touching UIKit.
- **UI tests** (`mac.sh uitest`): at most three per area, the flows a person would notice broken:
  core sign-in with the dev session and switching space; inventory add and find an item;
  returns import a label, print, mark dropped off; label editor Fit, Rotate, save.
- **Screenshots** of every new screen in light, dark and Dutch (`mac.sh screenshot`), against the
  demo transport (dev-loop.md, "Demo mode") so they need no server.

Existing tests keep passing at every merge. Tests of retired code (Worker backup, household
client, Vercel recognition) move or go with the code, in the same commit (migration.md).

## Merge order

1. **core** first, alone: the shell, sign-in, session, client, events, cache base, the rename and
   the plist, project and release changes. The others branch from the skeleton and rebase on core
   when it lands.
2. **label editor** and **inventory**, in either order: they share no files.
3. **returns** last: its case screen uses LabelEditorUI's flows.

Each merge: `mac.sh test`, `mac.sh build`, `mac.sh apptest`, the strings `--check` and
`check.mjs`, and `node --test 'native-ios/scripts/strings/*.test.mjs'` all pass.

## Requests to the backend (written down, not made)

Nothing under `backend/` changes from this work. These are asked of whoever owns the backend:

1. **`thuis admin app-session --user <id> [--device-name <name>]`**: mints an app session (as
   `POST /auth/token` would) and prints its token once. For the simulator dev loop and UI tests
   (dev-loop.md). Without it the dev loop needs Pocket ID set up locally.
2. **Publish `ReturnsCaseFilter` and `ReturnsCaseSort` in the OpenAPI components.** `GET
   /api/v1/returns/cases` refers to them but the document does not define them; `prepare.mjs`
   adds them from `modules/returns/src/model.rs` until then.
3. **`Idempotency-Key` on `inventory_item_create` (and place, container, photo create).** Lets the
   app retry a create after a lost response without making two items (cache-and-sync.md,
   "Offline"). Until then the app checks before resending.
4. **Agent and console operations out of the app's document**, or a tag the app can filter on
   (today `prepare.mjs` drops a fixed list of operation ids).
5. Later, for push: nothing new beyond the existing `PUT /sessions/current/push`.

## Requests between areas

Keep this list current in each area's file ("Requests to ..."). Core answers first, because the
others build on it.
