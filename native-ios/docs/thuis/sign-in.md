# Sign-in and the session's life

Owner: core. Server side: `backend/CONVENTIONS.md` §10-11 (identity notes) and `backend/README.md`.

## First run

1. Launch reads the Keychain (`SessionState.loading`, no network). A stored session whose
   `origin` is not the app's current origin (a Debug build pointed elsewhere) counts as none and
   is left in place. No session: the **sign-in screen**: "Thuis" with one button, "Scan QR
   code" (opens the scanner), and under it who can show one. A Voorraad user also sees
   "Your inventory on this phone is safe. You can add it to Thuis after signing in."
   (migration.md).
2. With a session: the shell at once from the cache (`core_owner.me_json`), then `GET /me` in the
   background.
3. A document opened while signed out ("Open in Thuis" of a label) waits: core's router keeps it
   (in memory, and its file stays in `Documents/Inbox`) and hands it to the import flow after
   sign-in (core.md, "Routing").

## Joining

A QR code is the only way in, for someone new and for someone with a new phone. There is no
account, email, password, passkey or web page (from build 21 on; builds up to 20 signed in through
Pocket ID in an ASWebAuthenticationSession).

1. The admin shows a QR code (below). It holds `https://thuis.wystudio.be/invite/<code>`, works
   once, for 15 minutes.
2. The person taps "Scan QR code". `ThuisRoute.scanned` takes an invite on the app's own origin or
   `thuis://invite/<code>`; anything else says "This isn't a Thuis code, or it belongs to another
   Thuis."
3. `SessionModel.join(code:)` sends `POST /api/v1/auth/invite {code, device_name, platform}`
   (`platform` is `ios` on an iPhone and `ipados` on an iPad) and gets `{token, session_id,
   expires_at, user}`.
4. It saves `ThuisSession` (with `origin` = the config's origin) in the Keychain, then `GET /me`. If
   `/me.user.id` differs from `core_owner.user_id`, the cache is erased first. Then the shell shows
   and the features start.

**The Camera app** opens the same link in Safari (no Associated Domains): the server's page has an
"Open in Thuis" button, `thuis://invite/<code>`, and uses nothing up. A link that starts the app
waits in the router until the Keychain is read, because who is signed in decides what happens.

**Someone is signed in on this phone already:** the app asks to sign them out first (with the
drafts question, cache-and-sync.md), then joins.

| What went wrong (`SignInProblem`) | en text |
|---|---|
| 404: unknown, used or expired (`codeInvalid`) | This QR code has expired or was already used. Ask for a new one. |
| 429 (`tooManyTries`) | Too many tries. Try again in a minute. |
| any other answer (`failed`) | Signing in didn't work. Try again. |
| no answer (`unreachable`) | Can't reach Thuis. Check your connection. |

The device name is `UIDevice.current.name` (on iOS 26 this is the model name unless the person has
granted the user-assigned-name entitlement, which the app does not request).

## Inviting (the admin)

Account > **Invite someone** (`InviteScreen`, `InviteModel`; shown when `/me.user.is_admin`):

- **Someone new:** a name is all it takes. They get the preset "Partner" and edit rights in the
  household's space (the first shared space made; any other shared space starts at None). The
  preset and each space's role can be changed on the form. `POST /api/v1/invites {display_name,
  locale, preset_id, spaces}`; the locale is this app's language.
- **New phone:** everyone who is not switched off is listed; tapping a name makes a code for that
  person (`{user_id}`). Their other devices stay signed in. Someone who was invited and never came
  in is marked "Not in Thuis yet".
- **The QR code** is drawn on the phone from the answer's `url` (`QrCodeImage`), black on white in
  dark mode too. While it shows, the app asks `GET /api/v1/invites/{id}` every two seconds:
  `used` becomes "<name> is in"; `expired` or `revoked` offers "New QR code", which is always for
  the same person (the first invite made them already).
- The `url` is a secret: shown, never logged, stored or put on the pasteboard.

## The admin site on a computer

`https://thuis.wystudio.be/admin` shows a QR code of `https://thuis.wystudio.be/sign-in/<code>` (one
use, 5 minutes). Account > **Scan a Thuis code** (or the Camera app, whose page opens
`thuis://sign-in/<code>`) asks the server which browser it is (`BrowserSignIn.look`), then asks the
admin: "Open the admin site there? This signs in Chrome on Mac as you. Only continue if that is the
screen you just scanned." Sign in approves it (`BrowserSignIn.approve`) and the computer opens the
site within two seconds. Someone who does not run Thuis, or is signed out, is told so instead.

No phone at hand: `thuis admin login-link` on the server prints a one-time link for a browser
(backend/deploy/README.md, step 12).

## The session's life

| Event | What the app does |
|---|---|
| Any request | `BearerAuthMiddleware` adds the token. The server slides the session to 90 days after last use; `expires_at` is advisory only. |
| **401** on any request (expired, revoked from another device or the console, signed out elsewhere, the person deactivated) | `sessionRejected(token:)`: if it is still the current token, clear the Keychain item, stop the features and the event stream, show sign-in with "You were signed out. Scan a new QR code to continue." **Keep the cache** and the drafts: the same person signing in again sees their data at once and their drafts are sent. |
| `identity.session_revoked` for this session, or `event: closed` with `access_lost` | one `GET /me`; its 401 is the row above (a deactivation and a revocation look the same to the app: the server tells the person nothing else) |
| **Sign out** (Account > "Sign out") | Unsent drafts: ask first (cache-and-sync.md). Then `POST /api/v1/auth/logout` (best effort, 2 s), clear the Keychain item, erase the cache, stop features, show sign-in. Offline: still signs out locally; the server session expires on its own. |
| Sign out another device (Account > Sessions) | `DELETE /api/v1/sessions/{id}`, refresh the list. The current session is marked "This phone" and cannot be removed there (use Sign out). |
| A different person signs in | erase the cache before applying their `/me`; the previous person's drafts stay in their own folder |

Requests never retry a 401. Two requests failing with 401 at once report the same token; the
session model ignores a report for a token it no longer holds.

## Session sharing with the share extension

The token is stored as one Keychain generic password (service `com.wystudio.thuis.session`,
account `current`, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`) in the shared access group
`$(AppIdentifierPrefix)com.wystudio.thuis.shared`, holding the encoded `ThuisSession` **with its
origin**. Both the app and ThuisShare list that group in `keychain-access-groups`; the app lists
its own group **first**, so every existing Keychain item (recovery code, household session,
Expo-compatible items) keeps its default group and stays readable (release.md, "Keychain").
Whether the shipped app really carries both groups depends on how the archive is signed: core
checks this first (release.md, "Signing").

The extension only reads the session and talks to **the session's origin**: in Release that must
be the production origin (anything else: "Open Thuis to sign in."); in Debug it may also be a
development origin (`ThuisConfig.isDevelopmentOrigin`), and its Info.plist allows local
networking in Debug only, like the app's. On a 401 it shows "Open Thuis to sign in again." and
never clears the item. It writes nothing to the Keychain.

## Push (later, designed for now)

When an APNs key exists: register in the app, `PUT /api/v1/sessions/current/push {apns_token,
environment}` (`environment` `production` for TestFlight and the App Store, `sandbox` for Xcode
builds; `apns_token: null` stops), notification texts from the plain catalog keys
`<kind>.title`/`<kind>.body` with `loc-args` (README "Strings"). Nothing in build 19 asks for
notification permission.
