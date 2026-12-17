# Area: core

Everything the other areas stand on, the shell they live in, and the rename. Merges first.

## Owns

- `Packages/InventoryKit/Sources/ThuisAPI/` (generated; core regenerates), `Sources/AppCore/`,
  `Tests/AppCoreTests/`, `openapi/`, `scripts/openapi/`, `scripts/dev/`
- `App/InventoryApp.swift`, new `App/Thuis/` (composition root, sign-in, the outer tab shell,
  space switcher, Account, Sessions, Privacy, notifications, Debug-only dev launch and demo
  transport), and the app-wide shell files in `App/Shell/` (README, "Today's shell": `RootView`,
  `BootView`, `ShellAppDelegate`, `ShellOverlayWindow`, `ToastHost`, `ShellHaptics`,
  `ShellPlatform`, `ShellEnvironment`, `ScreenFrame`, `ShellDialogs`, `OfflineLine`, which
  replaced build 18's `ConnectionBanner`)
- `App/Resources/` (Info.plist, InfoPlist.xcstrings, Assets.xcassets, Inventory.entitlements,
  PrivacyInfo.xcprivacy), `ShareExtension/{ThuisShare.entitlements,PrivacyInfo.xcprivacy}`,
  `Config/`, `project.yml`, `Package.swift`
- `scripts/mac.sh`, `scripts/release/`, `docs/RELEASE.md`, `docs/spec/DECISIONS.md`,
  `native-ios/README.md`, `docs/CONVENTIONS.md`, `scripts/strings/generate.mjs`,
  `scripts/strings/native/thuis.ts` and the `thuis` block of `locales/nl.ts`

## First work, in this order

1. The signing check of the shared Keychain group (release.md, "Signing"); the user chose
   automatic signing to create the extension's App ID. Its outcome decides whether the session store can rely on the
   shared group in TestFlight builds.
2. The shared dev server, the tunnel and the people for each builder (dev-loop.md), and
   `~/thuis-dev/mint.sh` checked against it. Tell the other areas the ports and their person.
3. Then the rest of this file.

## Public types (AppCore; the skeleton has them, core fills them in)

| Type | What |
|---|---|
| `ThuisConfig` | origin (production, or a Debug-only development origin), device name, language, platform (`ios`/`ipados`), `isDevelopmentOrigin`, `sameOrigin` |
| `ThuisClientFactory`, `BearerAuthMiddleware`, `ThuisHeadersMiddleware`, `ThuisDateTranscoder` | the one client (api-client.md) |
| `SessionTokenProvider`, `SessionStore`, `InMemorySessionStore`, `ThuisSession` (with `origin`, `belongs(to:)`), `SessionState`, `SignedOutReason` | the session |
| `SignInRequest`, `SignInCallback`, `SignInFailure` | PKCE, login and invite URLs, the callback |
| `ThuisProblem` (with `detail`), `ProblemCode`, `ProblemTextProvider`, `ProblemTexts(language:fallback:)` | problems and their texts |
| `RowVersion`, `IdempotencyKey`, `FieldChange`, `FileNameHeader` | headers, edits, uploads |
| `EventStreamMessage`, `StreamClosedReason`, `ThuisEvent`, `EventSubscriber` | live updates |
| `ThuisCache`, `CacheSchema`, `CoreCacheSchema` | the cache base |
| `ThuisFeature`, `ThuisDependencies`, `ThuisAccount`, `ThuisNotificationRef`, `ThuisModuleKey` | how features plug in |
| `SpaceSelection`, `Me.mayWrite(_:in:)`, `Me.writableSpaces(for:)`, `Me.personalSpace`, `NewThingSpace` | spaces and rights |

App target (core): `ThuisFeatureViews` (`App/Thuis/ThuisFeatureViews.swift`, in the skeleton).

To add (core): `KeychainSessionStore` (shared group, sign-in.md; written in AppCore itself, not
on InventoryStorage, which the extension may not link), `SessionModel` (`@MainActor
@Observable`, implements `SessionTokenProvider`, owns `SessionState`, sign-in and sign-out, the
drafts question through `ThuisFeature.unsentCount()`), `SignInCoordinator` (ASWebAuthenticationSession; app
target, since it needs a window), `MeModel` (`/me`, cached in `core_owner`, refreshed at launch,
foreground, `space.*`/`person.*` events, 403s) and `SpaceSwitcherModel` (`SpaceSelection`,
persisted per user in UserDefaults), both behind one `ThuisAccount` object; `EventStream` (actor:
connect, parse, backoff, dispatch); `ProblemTexts` wiring with core's code texts; output helpers
(`output.value(or:)` that maps documented problems to `ThuisProblem`); `ThuisDevLaunch` (Debug
only, dev-loop.md); `DemoTransport` and the `DemoResponder` protocol (Debug only).

## How a feature plugs in

`ThuisContainer` (core) builds `ThuisDependencies` once per signed-in person and makes each
feature with `InventoryFeature.make(deps)` and `ReturnsFeature.make(deps)`, listed once with
their `ThuisFeatureViews`. From then on core only calls the protocols:

| Hook | Core calls it when |
|---|---|
| `start()` / `stop()` | after sign-in, at launch, on foreground / on sign-out, another person |
| `receive(_:)` | every event stream message |
| `open(_ url:)` | a link the router does not handle itself (below); first area that returns true wins |
| `open(notification:)` | a notification is tapped in Home's list |
| `handleQuickAction(_:)` | a Home Screen quick action (Quick Snap); core then selects that feature's tab |
| `unsentCount()` | before sign-out: a sum above 0 asks first (cache-and-sync.md, "Drafts") |
| `tabRoot()`, `homeCard()`, `bottomAccessory()`, `accountRows()` | building the tab, Home, the accessory under the tab bar while the tab is selected, Account |

Until inventory's tab root lands, `App/Thuis/LegacyInventoryTab.swift` (core) shows today's
`MainShell` in the Inventory tab; inventory deletes it (README, "Today's shell").

## Tab bar

Server-driven: `GET /me` lists `modules` (`key`, `title`, `icon` an SF Symbol, `order`,
`home_card`), already in tab order. The tab bar is:

1. **Home**: "Thuis" overview, one card per module with `home_card` (the module's
   `homeCard()`: inventory "Recently added", returns "Money waiting"), and the notifications
   list (`events_notifications_list`, unread count from `events_notifications_count`, mark read).
2. One tab per `/me` module this build knows (`ThuisModuleKey`), in the server's order, with the
   server's icon and **the app's own title** for that key ("Inventory"/"Voorraad",
   "Returns"/"Retouren"): `/me`'s `title` follows the account's language setting, not the
   phone's, and would mix languages. Unknown keys are left out. No modules: Home only.

The Inventory tab holds today's whole app: its tabs (Home, Spaces -> Locations, Add, Scan, Drop
zone with its badge) become the Inventory tab's own navigation (inventory decides how), Add and
Quick Snap move to the Inventory tab's toolbar and its `bottomAccessory()`, and the Quick Snap
Home Screen shortcut stays (core hands it to `handleQuickAction`). Core owns the outer `TabView`;
inventory owns everything inside its tab. (Question for the user, with this as the
recommendation.)

**Toolbar on every tab:** the space switcher and the account button (initials) that opens
Account.

## Space switcher

A `Menu` with a check on the current choice:

- **My spaces** (`.mySpaces`, the default): the personal space and every shared space. Always
  first, so there is always a way back after choosing one space.
- each space from `/me.spaces`, personal first, with its role when it is not editor or owner
  ("View only");
- **All spaces** (`.all`), only for the admin (`/me.scopes` contains `all`), with "Includes other
  people's personal spaces."

Persisted per user. A space that disappears from `/me` falls back to My spaces with a toast.

## Rights

Every area shows a write (Add, Edit, Move, Delete, Quick Snap, Import a label, Print, Mark refund
as received, ...) only where `/me` allows it: `me.mayWrite("inventory.write", in: spaceID)` (the permission and
an editor or owner role; the admin everywhere), `me.holds("returns.print")` and
`me.holds("printing.print")` for Print. A viewer (a teenager in Home) or a house-sitter without
the permission sees the same screens without those buttons. A 403 anyway (rights changed in the
meantime) refreshes `/me`.

## Where new things go

One rule for every area (`NewThingSpace.resolve`): the switcher's one space when writable; else
the space the person last chose for that kind of thing (remembered per person and area); else
the only writable space; with several, ask with a small picker (personal first) and remember the
answer. Quick Snap uses the same rule and never asks twice in a row: the remembered space is the
default, shown on the capture screen ("Into: Home"), changeable there.

## Account (`App/Thuis/Account/`)

Name and spaces with roles; **Sessions** (`identity_sessions_list`, "This phone", sign out
others); **Passkeys** (sign-in.md); the areas' rows (`accountRows()`: inventory's "Inventory
settings" and, while open, "Add this phone's inventory"; returns adds none); **Privacy**; "Your
old backup code" when the legacy Keychain has one (with "Give this code to the person who runs
Thuis to bring your old backup over."); "Join with an invite"; **Sign out**. No "Invite someone"
in build 19 (README, "Who builds what").

**Privacy** (core writes the copy in `thuis.ts`): what Thuis keeps and where, in plain words:
your household's things, photos, return labels and amounts are stored on the household's own
Thuis server; this phone keeps a copy so it opens fast and works offline, removed when you sign
out; return labels carry names and addresses and stay on that server; photo suggestions send the
photo through the server to the recognition service the household set up; nothing is used for
advertising or tracking. Returns and inventory review the paragraphs about their data. The old
"stored only on this phone" and backup texts go (inventory removes its Privacy screen).

## Notifications

Home's list shows every notification with the app's own text for its kind
(`thuis.notifications.<kind>.title/body` with the `loc_args`; README "Strings": the contracts
table plus `identity.person_joined` and the five `system.*` kinds, which only the admin gets).
Tapping one: `printing.*` goes to the returns feature's `open(notification:)` (the `job_id`
finds its case through `returns_print_find`); returns sends no kinds of its own; `identity.person_joined`
opens Account; `system.*` shows its text with "Open the console on a computer for details."
The unread count follows `notification.created`/`notification.read` events.

## Routing

`App/Thuis/ThuisRouter.swift` (core) receives every URL (`onOpenURL`, document opens, quick
actions) and decides:

| URL | Goes to |
|---|---|
| `thuis://auth/callback?...` | the running sign-in (ASWebAuthenticationSession normally takes it first) |
| `thuis://invite/<code>`, a scanned `https://thuis.wystudio.be/invite/<code>` | the invite flow |
| `inventory://c/<token>` (printed QR labels) | the inventory feature's `open(_:)` |
| `thuis://returns/...` | the returns feature's `open(_:)` |
| a file URL (PDF, PNG, JPEG, HEIC) from "Open in Thuis" | label editor's `LabelImportFlow`, presented over the Returns tab with returns' printer; signed out: kept until sign-in, then opened; signed in without the returns module in `/me`: "Return labels aren't turned on for you. Ask the person who runs Thuis." and the file is deleted from `Documents/Inbox` |
| a file URL of another type | ignored |

Every "Open in" copy in `Documents/Inbox` is deleted once its upload succeeded or the person
cancelled the flow (label-editor.md).

## Rename and config (core)

- Display name and bundle name `Thuis` in Info.plist **and** `App/Resources/InfoPlist.xcstrings`
  (en and nl; the catalog wins at run time); product name stays `Inventory`; bundle id, team and
  `inventory://` unchanged; add `thuis` to `CFBundleURLSchemes`; usage texts name Thuis and
  return labels (release.md).
- `Config/Shared.xcconfig`: `THUIS_ORIGIN = https:/$()/thuis.wystudio.be`; Info.plist
  `THUISOrigin = $(THUIS_ORIGIN)`. Remove the `INV_*` recognition, sync and household keys and
  `AppConfig`'s use of them in the same change inventory retires those clients (coordinate: core
  removes the plist keys after inventory's merge, or inventory stops reading them first).
- Info.plist: add the empty `<!-- label editor: document types -->` markers for label editor.
- Entitlements: `keychain-access-groups` for the app and the extension (release.md, "Signing").
- `project.yml`: `CURRENT_PROJECT_VERSION: 19`, `MARKETING_VERSION` per the user's answer,
  `EXCLUDED_SOURCE_FILE_NAMES` of `*/Demo/Fixtures/*` for Preview and Release.
- `scripts/release/*` and `docs/RELEASE.md` per release.md; `scripts/mac.sh` already signs `run`
  ad hoc and forwards `THUIS_DEV_*` to UI tests (skeleton).

## Docs (core)

`docs/spec/DECISIONS.md`: the name decision becomes Thuis (display name only), U12 (the
household wire contract) is replaced by the OpenAPI contract (`openapi/thuis.json`), as
`backend/docs/architecture.html` says, and the Worker, household and Vercel decisions are marked
retired in build 19. `native-ios/README.md` and `docs/CONVENTIONS.md`: the Thuis targets, the
generated client, the dev loop, and this folder.

## Strings (`native/thuis.ts`, group `thuis`)

Sign-in, invites, passkeys, account, sessions, privacy, space switcher, offline line, the code
texts (`thuis.problems.<code>`, including `conflict` and `notFound`), `SignInFailure` texts, the
notifications list, and the notification kinds `thuis.notifications.<kind>.title/body`. For push
later the APNs keys must be literally `printing.job_printed.title`; the strings generator gets a
small addition then (a `MAP_SEGMENTS` style alias that writes those exact keys).

## Decisions core took where this contract was silent (build 19)

What core built, so the areas can rely on it. Each follows the rest of this folder.

**Plugging in.** `App/Thuis/ThuisFeatureViews.swift` holds `ThuisFeatureEntry` (`key`, the
area's cache `schemas`, `make(ThuisDependencies) -> ThuisFeatureParts`, and under `#if DEBUG`
its `demoResponder`) and `ThuisFeatureCatalog.entries`, the one list. An area adds its entry as
`<Area>FeatureEntry.entry` in its own folder and deletes core's stand-in for it:
`App/Thuis/LegacyInventoryTab.swift` (inventory) and `App/Thuis/ReturnsFeaturePending.swift`
(returns, `entry = nil` until then). `ThuisFeatureViews` gained
`importLabel(_ file: URL, finished: @escaping () -> Void) -> AnyView?` (default nil): the router
presents it for "Open in Thuis"; returns implements it with label editor's `LabelImportFlow` and
its printer, and calls `finished` when the flow ends (core then deletes the `Documents/Inbox`
copy). A `/me` module whose entry is missing gets no tab, as an unknown key.

**Toolbar.** The switcher and the account button are `ThuisShellToolbar` (a `ToolbarContent`):
each area adds `.toolbar { ThuisShellToolbar() }` to its tab root's screen. Home has it; the
legacy Inventory tab has its own toolbar until inventory's tab root lands.

**The legacy Inventory tab.** Today's `RootView` with its own `AppContainer`, made once per
process (`LegacyInventoryHost`), inside the Inventory tab, padded 16 pt above the outer tab
bar so the two bars never overlap. `inventory://` links and the Quick Snap shortcut reach its
router through `LegacyInventoryFeature`. Signing out of Thuis never touches its data. Debug's
`-legacyShell YES` shows it alone, as build 18 did, for today's UI tests (all of
`UITests/*.swift` pass it); inventory deletes it, and the two `#if DEBUG` lines that use it in
`InventoryApp.swift`, together with `LegacyInventoryTab.swift`.

**Session.** `SessionModel` is the client's token provider. A 401 counts only for the token in
use (two failing requests sign out once) and keeps the cache; Sign out tells the server within
2 s at most (offline still signs out here) and erases the cache; `account_disabled` erases it
too. A stored session of another origin counts as none and stays in the Keychain. A 401 while a
scope is starting (an expired session's first `/me`) ends with sign-in, never a half-built shell.
`passkey_setup_url` from the token answer is offered once after sign-in and not kept; Account's
Passkeys row reads `/me`'s `account_url` instead.

**Cache file.** `Library/Application Support/Thuis/cache.sqlite`, excluded from backup, opened
once per process with core's tables first and each area's schema once (a schema listed twice is
dropped, not migrated twice). A file that cannot be opened or migrated is deleted and made
again. Core's owner row holds the person and their last `/me`: another person's sign-in erases
every area's tables first (`eraseAll`), and `Thuis/local/<user id>/` (drafts) is never erased.
In demo mode the cache is in memory.

**Signed-in scope.** One `SignedInScope` per person: `/me`, the switcher, notifications, a fresh
`ProblemTexts` registry (areas register in `make`), the features and one `EventStream`. It is
built before the shell shows (the cached `/me` at once; the network one first only on a sign-in
without a cached `/me`), started after, stopped on background, sign-out, a 401 and another
person. Events: `session_revoked` and `space.*`/`person.*` refresh `/me` (a 401 there signs out;
a space that left falls back to My spaces with a notice), then go to every feature;
`access_lost` refreshes `/me` and restarts the stream unless that was a 401; `reset` makes every
feature reload; `notification.*` moves the unread count.

**Offline.** `Connectivity`: no network path, or the last request failed in transport (a
cancelled request says nothing); any response is online again. `ScreenFrame` shows the offline
line ("You're offline. Showing what's on this phone.") when it is in the environment (build 18's
`ConnectionBanner` went with the household client, inventory.md "Retired").

**Account.** Sessions lists only the person's own app and browser sessions (`user_id` filter:
the admin's list holds everyone's; print computers stay in the console), this phone first; this
phone is signed out with Account's Sign out, not from the list. A session already gone counts as
signed out. The Passkeys row shows whenever `/me` has `account_url` (`Me.accountPage`; `null` on
a server without Pocket ID, such as the dev server, and then no row) and opens that page
(sign-in.md, "Passkeys"). "Join with an invite" while signed in asks to sign out first, counting
unsent things. The version line reads `Thuis 0.3.0 (19)`.

**Texts.** The Home tab is "Home"/"Thuis" and Home's title "Thuis". An unknown notification kind
shows the server's own English title and body in English and "Er is iets dat je aandacht
vraagt" without a body in Dutch. `internal`, `precondition_required`, `method_not_allowed` and
any unknown code share the internal text. The share extension's privacy manifest also declares
PhotosorVideos (a label shared from Photos is a photo).

**Debug launch arguments** (all `#if DEBUG`, absent from Release per check-release):
`-thuisOrigin`, `-thuisDevSession`, `-demo YES` (core's demo person Sam Peeters, admin, spaces
Sam, Home, Garage and the viewer space Holiday cabin; notifications of several kinds; three
sessions), `-thuisTab inventory|returns`, `-thuisShow account|sessions|privacy|scanner`,
`-legacyShell YES`.

**Release gate.** `check-release.sh` asserts build 19 in full now, so until inventory removes
the `INV*` keys (with its household, backup and recognition clients) and label editor adds the
document types it fails on exactly those. Five compiler warnings in files this work does not
touch (`ComponentAnnouncer`, `ShellReadableColumn`, `PhotoViewerScreen`, `AppEnvironment`,
`ShellEnvironment`) also fail its "no warnings in our sources" line with the Mac's current
toolchain.

**Backend requests from core** (README, "Requests to the backend"): none open. `/me` names the
account page where passkeys are managed (`account_url`, request 5, done in backend `173828c`).

## Tests

Unit (the skeleton has many of these): PKCE, URLs and callback parsing, middlewares and the 401
path, `RowVersion`, `FieldChange`, `FileNameHeader`, `ProblemTexts` (claimed reason, unknown
reason in en and nl, no reason), `SpaceSelection` scopes and filtering, rights and
`NewThingSpace`, session origin rules, SSE parsing and reconnect with `ManualClock`, `MeModel`
from recorded `/me` fixtures (admin and member), the Passkeys row's page from `/me` with and
without `account_url`, the session state machine (401, revoked event, `access_lost` then 401,
`account_disabled`, sign-out with drafts, another person signs in erases the cache and keeps the
drafts folder). App-hosted: `KeychainSessionStore` in the shared group
and the build 18 Keychain items still readable; the real `ProblemTexts` registry claims every
reason in every area's `reasons.txt` exactly once. UI: sign in with `-thuisDevSession`, switch
space and back to My spaces.
