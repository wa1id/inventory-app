# Area: core

Everything the other areas stand on, the shell they live in, and the rename. Merges first.

## Owns

- `Packages/InventoryKit/Sources/ThuisAPI/` (generated; core regenerates), `Sources/AppCore/`,
  `Tests/AppCoreTests/`, `openapi/`, `scripts/openapi/`
- `App/InventoryApp.swift`, `App/Shell/` (today's shell becomes the Inventory tab's insides, see
  "Tab bar"), new `App/Thuis/` (composition root, sign-in, the tab shell, space switcher,
  account and sessions, invites, notifications list, Debug-only dev launch and demo transport)
- `App/Resources/{Info.plist, Inventory.entitlements, PrivacyInfo.xcprivacy}`,
  `ShareExtension/ThuisShare.entitlements`, `Config/`, `project.yml`, `Package.swift`
- `scripts/mac.sh`, `scripts/release/`, `docs/RELEASE.md`, `scripts/strings/generate.mjs`,
  `scripts/strings/native/thuis.ts` and the `thuis` block of `locales/nl.ts`

## Public types (AppCore; skeleton has them, core fills them in)

| Type | What |
|---|---|
| `ThuisConfig` | origin (production, or Debug-only local), device name, language |
| `ThuisClientFactory`, `BearerAuthMiddleware`, `ThuisHeadersMiddleware`, `ThuisDateTranscoder` | the one client (api-client.md) |
| `SessionTokenProvider`, `SessionStore`, `InMemorySessionStore`, `ThuisSession`, `SessionState`, `SignedOutReason` | the session |
| `SignInRequest`, `SignInCallback`, `SignInFailure` | PKCE, login and invite URLs, the callback |
| `ThuisProblem`, `ProblemCode`, `ProblemTextProvider`, `ProblemTexts` | problems and their texts |
| `RowVersion`, `IdempotencyKey` | headers |
| `EventStreamMessage`, `StreamClosedReason`, `ThuisEvent`, `EventSubscriber` | live updates |
| `ThuisCache`, `CacheSchema`, `CoreCacheSchema` | the cache base |
| `ThuisFeature`, `ThuisModuleKey`, `SpaceSelection` | how features plug in |

To add (core): `KeychainSessionStore` (shared group, sign-in.md), `SessionModel` (`@MainActor
@Observable`, implements `SessionTokenProvider`, owns `SessionState`, sign-in and sign-out),
`SignInCoordinator` (ASWebAuthenticationSession; app target, since it needs a window),
`MeModel` (`/me`, cached in `core_owner`, refreshed at launch, foreground, `space.*`/`authz.*`
events, 403s), `SpaceSwitcherModel` (`SpaceSelection`, persisted per user in UserDefaults),
`EventStream` (actor: connect, parse, backoff, dispatch), `ProblemTexts` wiring with core's
provider, output helpers (`output.value(or:)` that maps documented problems to `ThuisProblem`),
`ThuisDevLaunch` (Debug only, dev-loop.md), `DemoTransport` (Debug only).

## Tab bar

Server-driven: `GET /me` lists `modules` (`key`, `title` in the person's language, `icon` an SF
Symbol, `order`, `home_card`), already in tab order. The tab bar is:

1. **Home**: "Thuis" overview, one card per module with `home_card` (the module's
   `HomeCard` view: inventory "Recently added", returns "Money waiting"), and the notifications
   list (`events_notifications_list`, unread count from `events_notifications_count`, mark read).
2. One tab per `/me` module this build knows (`ThuisModuleKey`), in the server's order, with the
   server's title and icon. Unknown keys are left out. No modules: Home only.

The Inventory tab holds today's whole app: its five tabs (Home, Spaces, Add, Scan, Settings)
become the Inventory tab's own navigation (a top segmented control or a sidebar-style list:
inventory decides), Add and Quick Snap move to the Inventory tab's toolbar and the
`tabViewBottomAccessory`, and the Quick Snap Home Screen shortcut stays (it opens the Inventory
tab). Core owns the outer `TabView`; inventory owns everything inside its tab. (Question for the
user, with this as the recommendation.)

**Toolbar on every tab:** the space switcher (a `Menu`: each space from `/me.spaces`, personal
first; "All spaces" for the admin when `scopes` contains `all`; a check on the current one) and
the account button (initials) that opens Account.

**Account** (`App/Thuis/Account/`): name, spaces and role; "Sessions" (`identity_sessions_list`,
"This phone", sign out others); "Invite someone" for admins (`identity_invites_create`, shows the
QR from `identity_invites_qr` and the link to share); "Add a passkey" while needed; inventory's
settings as a row ("Inventory settings"); "Add this phone's inventory" while the import offer is
open (migration.md); "Your old backup code" when one exists; "Sign out".

## Routing

`App/Thuis/ThuisRouter.swift` (core) receives every URL (`onOpenURL`, document opens, share
handoff) and decides:

| URL | Goes to |
|---|---|
| `thuis://auth/callback?...` | the running sign-in (ASWebAuthenticationSession normally takes it first) |
| `thuis://invite/<code>`, a scanned `https://thuis.wystudio.be/invite/<code>` | the invite flow |
| `inventory://c/<token>` (printed QR labels) | the Inventory tab's `open(_:)` |
| a file URL (PDF, PNG, JPEG, HEIC) from "Open in Thuis" | label editor's `LabelImportFlow` on top of the Returns tab |
| `thuis://returns/case/<id>` (in-app notifications, later push) | the Returns tab's `open(_:)` |

## Rename and config (core)

- Display name and bundle name `Thuis`; product name stays `Inventory`; bundle id, team and
  `inventory://` unchanged; add `thuis` to `CFBundleURLSchemes`; usage strings mention Thuis.
- `Config/Shared.xcconfig`: `THUIS_ORIGIN = https:/$()/thuis.wystudio.be`; Info.plist
  `THUISOrigin = $(THUIS_ORIGIN)`. Remove the `INV_*` recognition, sync and household keys and
  `AppConfig`'s use of them in the same change inventory retires those clients (coordinate: core
  removes the plist keys after inventory's merge, or inventory stops reading them first).
- Info.plist: add the empty `<!-- label editor: document types -->` markers for label editor.
- Entitlements: `keychain-access-groups` for the app and the extension (release.md).
- `CURRENT_PROJECT_VERSION: 19`, `MARKETING_VERSION` per the user's answer.
- `scripts/mac.sh run` signs ad hoc (Keychain), `scripts/release/*` and `docs/RELEASE.md` per
  release.md.

## Strings (`native/thuis.ts`, group `thuis`)

Sign-in, invites, account, sessions, space switcher, offline and generic problem texts (by
`ProblemCode`), `SignInFailure` texts, notifications list, and the notification kinds:
`thuis.notifications.<kind>.title/body` for every kind in the backend README table, worded as
there. For push later the APNs keys must be literally `printing.job_printed.title`; the strings
generator gets a small addition then (a `MAP_SEGMENTS` style alias that writes those exact keys).

## Tests

Unit: PKCE, URLs and callback parsing (skeleton has these), middlewares and the 401 path
(skeleton), `RowVersion`, `ProblemTexts` (fallback, no overlapping reasons once all areas
register: an app-hosted test builds the real registry), SSE parsing and reconnect with
`ManualClock`, `MeModel` from recorded `/me` fixtures (admin and member), `SpaceSelection`
scopes, session state machine (401, revoked event, `access_lost`, deactivated, sign-out, other
person signs in erases the cache). App-hosted: `KeychainSessionStore` in the shared group and the
build 18 Keychain items still readable. UI: sign in with `-thuisDevSession`, switch space.
