# Area: core

Everything the other areas stand on, the shell they live in, and the rename. Merges first.

## Owns

- `Packages/InventoryKit/Sources/ThuisAPI/` (generated; core regenerates), `Sources/AppCore/`,
  `Tests/AppCoreTests/`, `openapi/`, `scripts/openapi/`, `scripts/dev/`
- `App/InventoryApp.swift`, new `App/Thuis/` (composition root, sign-in, the outer tab shell,
  space switcher, Account, Sessions, Privacy, notifications, Debug-only dev launch and demo
  transport), and the app-wide shell files in `App/Shell/` (README, "Today's shell": `RootView`,
  `BootView`, `ShellAppDelegate`, `ShellOverlayWindow`, `ToastHost`, `ShellHaptics`,
  `ShellPlatform`, `ShellEnvironment`, `ScreenFrame`, `ShellDialogs`, `ConnectionBanner`)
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

Every area shows a write (Add, Edit, Move, Delete, Quick Snap, Import a label, Print, Drop off,
...) only where `/me` allows it: `me.mayWrite("inventory.write", in: spaceID)` (the permission and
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
settings" and, while open, "Add this phone's inventory"; returns' "Shops"); **Privacy**; "Your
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
Tapping one: `printing.*` and `returns.*` go to the returns feature's `open(notification:)`
(a printing kind's `job_id` finds its case through `returns_print_find`); `identity.person_joined`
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

## Tests

Unit (the skeleton has many of these): PKCE, URLs and callback parsing, middlewares and the 401
path, `RowVersion`, `FieldChange`, `FileNameHeader`, `ProblemTexts` (claimed reason, unknown
reason in en and nl, no reason), `SpaceSelection` scopes and filtering, rights and
`NewThingSpace`, session origin rules, SSE parsing and reconnect with `ManualClock`, `MeModel`
from recorded `/me` fixtures (admin and member), the session state machine (401, revoked event,
`access_lost` then 401, `account_disabled`, sign-out with drafts, another person signs in erases
the cache and keeps the drafts folder). App-hosted: `KeychainSessionStore` in the shared group
and the build 18 Keychain items still readable; the real `ProblemTexts` registry claims every
reason in every area's `reasons.txt` exactly once. UI: sign in with `-thuisDevSession`, switch
space and back to My spaces.
