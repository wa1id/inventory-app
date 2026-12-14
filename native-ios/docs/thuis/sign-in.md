# Sign-in and the session's life

Owner: core. Server side: `backend/CONVENTIONS.md` §10 (identity) and `backend/README.md`.

## First run

1. Launch reads the Keychain (`SessionState.loading`, no network). No session: the **sign-in
   screen**: "Thuis" with one button, "Sign in", and below it "Got an invite? Open the link or
   scan the QR code." A Voorraad user also sees "Your inventory on this phone is safe. You can add
   it to Thuis after signing in." (migration.md).
2. With a session: the shell at once from the cache (`core_owner.me_json`), then `GET /me` in the
   background.

## Sign-in (an existing person)

1. `SignInRequest.make()` (PKCE verifier, `state`).
2. `ASWebAuthenticationSession(url: request.loginURL(origin:), callback: .customScheme("thuis"))`
   with `prefersEphemeralWebBrowserSession = false` (Pocket ID's passkey prompt works either way;
   shared cookies let a second sign-in skip the account picker).
   URL: `GET /auth/login?client=app&redirect_uri=thuis://auth/callback&code_challenge=<S256>&code_challenge_method=S256&state=<state>`.
3. The callback: `SignInCallback(url:expecting:)`. Wrong or missing `state`: ignore the URL.
   `error=`: show the text for that `SignInFailure` on the sign-in screen (table below).
4. `.code(c)`: within 60 s, `client.identityAuthToken(body: .json(.init(code: c, codeVerifier:
   request.codeVerifier, deviceName: config.deviceName, platform: "ios")))`. 200 gives `{token,
   token_type, session_id, expires_at, user, passkey_setup_url}`.
5. Save `ThuisSession` in the Keychain, then `GET /me`. If `/me.user.id` differs from
   `core_owner.user_id`, erase the cache first. Then show the shell and start the features.
6. If `passkey_setup_url` is set (a newcomer who has no passkey yet): open it in a second
   ASWebAuthenticationSession right away, with "Add a passkey so you can sign in again next
   time." before it. Cancelling is allowed (they stay signed in); Account shows "Add a passkey"
   until `/me` stops offering it.

The device name is `UIDevice.current.name` (on iOS 26 this is the model name unless the person has
granted the user-assigned-name entitlement, which build 19 does not request). Platform is `ios`.

## Invites

An invite is a QR code or a link `https://thuis.wystudio.be/invite/<code>`.

- **QR code scanned in the app** (the existing scanner, Account > "Join with an invite", or the
  sign-in screen's "Scan an invite"): if the payload is an invite link, run sign-in with
  `request.inviteURL(origin:code:)` instead of the login URL. The server skips its browser
  "Continue" page for `client=app`, goes to Pocket ID (a newcomer gets a one-time sign-up code,
  no passkey yet) and comes back on `thuis://auth/callback`.
- **Link opened elsewhere** (Camera app, Mail): without Associated Domains (later), the link opens
  Safari, which shows the server's invite page; it signs the person in to the web console. The
  app is not involved. The page should offer "Open in the Thuis app" pointing to
  `thuis://invite/<code>` (backend request to add that link, later; until then the person scans
  the QR code from the app). The app handles `thuis://invite/<code>` by running the invite flow
  above.
- Invite errors come back as `error=invite_invalid` or `not_invited`.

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
| **401** on any request (expired, revoked from another device or the console, signed out elsewhere) | `sessionRejected(token:)`: if it is still the current token, clear the Keychain item, stop the features and the event stream, show sign-in with "You were signed out. Sign in again to continue." Keep the cache: the same person signing in again sees their data at once. |
| `identity.session_revoked` event for this session, or `event: closed` with `access_lost` | as a 401 |
| Account deactivated (`identity.person_deactivated`, then 401 everywhere; or `account_disabled` at sign-in) | as a 401, with "This account is turned off. Ask the person who runs Thuis." and **erase the cache** |
| **Sign out** (Account > "Sign out") | `POST /api/v1/auth/logout` (best effort, 2 s), clear the Keychain item, erase the cache, stop features, show sign-in. Offline: still signs out locally; the server session expires on its own. |
| Sign out another device (Account > Sessions) | `DELETE /api/v1/sessions/{id}`, refresh the list. The current session is marked "This phone" and cannot be removed there (use Sign out). |
| A different person signs in | erase the cache before applying their `/me` |

Requests never retry a 401. Two requests failing with 401 at once report the same token; the
session model ignores a report for a token it no longer holds.

## Session sharing with the share extension

The token is stored as one Keychain generic password (service `com.wystudio.thuis.session`,
account `current`, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`) in the shared access group
`$(AppIdentifierPrefix)com.wystudio.thuis.shared`. Both the app and ThuisShare list that group in
`keychain-access-groups`; the app lists its own group **first**, so every existing Keychain item
(recovery code, household session, Expo-compatible items) keeps its default group and stays
readable (release.md, "Keychain"). The extension only reads the token; on a 401 it shows "Open
Thuis to sign in again." and never clears it.

## Push (later, designed for now)

When an APNs key exists: register in the app, `PUT /api/v1/sessions/current/push {token,
environment}`, notification texts from the `<kind>.title`/`<kind>.body` keys (README "Strings").
Nothing in build 19 asks for notification permission.
