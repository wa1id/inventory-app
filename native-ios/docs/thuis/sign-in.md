# Sign-in and the session's life

Owner: core. Server side: `backend/CONVENTIONS.md` §10-11 (identity notes) and `backend/README.md`.

## First run

1. Launch reads the Keychain (`SessionState.loading`, no network). A stored session whose
   `origin` is not the app's current origin (a Debug build pointed elsewhere) counts as none and
   is left in place. No session: the **sign-in screen**: "Thuis" with one button, "Sign in", and
   below it "Got an invite? Scan the QR code." (opens the scanner). A Voorraad user also sees
   "Your inventory on this phone is safe. You can add it to Thuis after signing in."
   (migration.md).
2. With a session: the shell at once from the cache (`core_owner.me_json`), then `GET /me` in the
   background.
3. A document opened while signed out ("Open in Thuis" of a label) waits: core's router keeps it
   (in memory, and its file stays in `Documents/Inbox`) and hands it to the import flow after
   sign-in (core.md, "Routing").

## Sign-in (an existing person)

1. `SignInRequest.make()` (PKCE verifier, `state`).
2. `ASWebAuthenticationSession(url: request.loginURL(origin:), callback: .customScheme("thuis"))`
   with `prefersEphemeralWebBrowserSession = false` (Pocket ID's passkey prompt works either way;
   shared cookies let a second sign-in skip the account picker).
   URL: `GET /auth/login?client=app&redirect_uri=thuis://auth/callback&code_challenge=<S256>&code_challenge_method=S256&state=<state>`.
3. The callback: `SignInCallback(url:expecting:)`. Wrong or missing `state`: ignore the URL.
   `error=`: show the text for that `SignInFailure` on the sign-in screen (table below).
4. `.code(c)`: within 60 s, `client.identityAuthToken(body: .json(.init(code: c, codeVerifier:
   request.codeVerifier, deviceName: config.deviceName, platform: config.platform)))`. `platform`
   is `ios` on an iPhone and `ipados` on an iPad (`UIDevice.current.userInterfaceIdiom`). 200 gives
   `{token, token_type, session_id, expires_at, user, passkey_setup_url}`.
5. Save `ThuisSession` (with `origin` = the config's origin) in the Keychain, then `GET /me`. If
   `/me.user.id` differs from `core_owner.user_id`, erase the cache first. Then show the shell
   and start the features.
6. If `passkey_setup_url` is set (a newcomer who has no passkey yet): show "Add a passkey so you
   can sign in again next time." with Continue and Later; Continue opens it in a second
   ASWebAuthenticationSession. Pocket ID's page never calls back, so the person leaves it with
   Cancel/Done: treat every ending as "maybe done", without an error or a retry prompt. The offer
   is made once, after this sign-in; nothing of it is kept (Account reads the same page from
   `/me`, below).

The device name is `UIDevice.current.name` (on iOS 26 this is the model name unless the person has
granted the user-assigned-name entitlement, which build 19 does not request).

**Passkeys.** `/me` carries `account_url`, the identity provider's account page (Pocket ID's
`<issuer>/settings/account`, the same page as `passkey_setup_url`), for every signed-in person
whenever the server signs in through Pocket ID, and `null` when it does not (the shared dev server
has none). Account shows "Passkeys" ("Add or manage the passkeys you sign in with") whenever it is
set, for everyone and on every phone, and opens it in an ASWebAuthenticationSession as the offer
above does (every ending is "maybe done"). `Me.accountPage` reads it (only an `http`/`https`
address with a host counts). `/me` does not say whether the person has a passkey, so Account
never nags "Add a passkey".

## Invites

An invite is a QR code or a link `https://thuis.wystudio.be/invite/<code>`. The admin makes them
in the console (the app does not create invites in build 19: README, "Who builds what").

- **QR code scanned in the app** (the sign-in screen's scanner, or the existing scanner while
  signed in: Account > "Join with an invite"): if the payload is an invite link on the app's
  origin, run sign-in with `request.inviteURL(origin:code:)` instead of the login URL. The server
  skips its browser "Continue" page for `client=app`, goes to Pocket ID (a newcomer gets a
  one-time sign-up code, no passkey yet) and comes back on `thuis://auth/callback`.
- **Link opened elsewhere** (Camera app, Mail): without Associated Domains (later), the link opens
  Safari, which shows the server's invite page; it signs the person in to the web console. The
  app is not involved. The page should offer "Open in the Thuis app" pointing to
  `thuis://invite/<code>` (backend request 6); until then the person scans the QR code from the
  app. The app handles `thuis://invite/<code>` by running the invite flow above. Note that the
  first browser to open a newcomer's invite owns it: opening it in Safari first and then in the
  app gives the "opened on another device" page; the admin makes a new invite.
- Invite errors come back as `error=invite_invalid`, `not_invited` or `wrong_account`.
- Signing in with an invite while another person is signed in on this phone: sign-out of the
  current person first (with its drafts question, cache-and-sync.md), then the invite flow.

## Sign-in failures (`SignInFailure`, texts in `thuis.signIn.failed`)

| `error=` | en text |
|---|---|
| `not_invited` | This account isn't part of the household yet. Ask the person who runs Thuis for an invite. |
| `invite_invalid` | This invite has expired or was already used. Ask for a new one. |
| `account_disabled` | This account is turned off. Ask the person who runs Thuis. |
| `account_in_use` | This passkey belongs to someone else in the household. |
| `wrong_account` | You signed in with a different account than the invite was for. |
| `access_denied` | Sign-in was cancelled. |
| `expired` | Sign-in took too long. Try again. |
| `sign_in_failed` | Signing in didn't work. Try again. |
| `temporarily_unavailable` | Thuis can't sign you in right now. Try again in a few minutes. |

The person cancelling ASWebAuthenticationSession shows nothing. A 429 on `/auth/token` shows the
too-many-tries text. A transport error shows "Can't reach Thuis. Check your connection."

## The session's life

| Event | What the app does |
|---|---|
| Any request | `BearerAuthMiddleware` adds the token. The server slides the session to 90 days after last use; `expires_at` is advisory only. |
| **401** on any request (expired, revoked from another device or the console, signed out elsewhere, the person deactivated) | `sessionRejected(token:)`: if it is still the current token, clear the Keychain item, stop the features and the event stream, show sign-in with "You were signed out. Sign in again to continue." **Keep the cache** and the drafts: the same person signing in again sees their data at once and their drafts are sent. |
| `identity.session_revoked` for this session, or `event: closed` with `access_lost` | one `GET /me`; its 401 is the row above (a deactivation and a revocation look the same to the app: the server tells the person nothing else) |
| `account_disabled` at sign-in | the failure text above, and **erase the cache** (the account is off; its data is the household's, not this phone's). Drafts stay in that person's folder. |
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
