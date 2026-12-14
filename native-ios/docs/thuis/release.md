# Release changes for build 19

Owner: core (`scripts/release/`, `docs/RELEASE.md`, the plists, string catalogs, entitlements,
privacy manifests, `project.yml`). Build 19 is the first build with a different name, a second
bundle (the share extension), new entitlements and a new server. Everything below that
`check-release.sh`, `archive-and-upload.sh` or `RELEASE.md` asserts today changes on purpose and
must be changed in those files in the same commit as the code.

| Item | Asserted today (build 18) | Build 19 |
|---|---|---|
| `CFBundleDisplayName`, `CFBundleName` in Info.plist | `Voorraad` | `Thuis` (bundle id, team, product name `Inventory` unchanged) |
| `App/Resources/InfoPlist.xcstrings` (overrides Info.plist at run time) | `CFBundleDisplayName`, `CFBundleName` = `Voorraad` in en and nl; the camera and photo texts name Voorraad | `Thuis` in en and nl; usage texts name Thuis and say what for: camera "photograph items and return labels, and scan QR labels"; photo library "pick a photo of an item or a return label". check-release reads the **built** `en.lproj`/`nl.lproj/InfoPlist.strings` and asserts these values (no "Voorraad" anywhere) |
| `CFBundleURLSchemes` | `["inventory", "com.wystudio.inventory"]` | `["inventory", "com.wystudio.inventory", "thuis"]` (`thuis://auth/callback`, `thuis://invite/<code>`, `thuis://returns/...`) |
| `CURRENT_PROJECT_VERSION` | at least 16 (18 now) | **19**, the same in the extension |
| `MARKETING_VERSION` | 0.2.0 | 0.3.0 (question for the user) |
| Document types | `CFBundleDocumentTypes`, `LSSupportsOpeningDocumentsInPlace` absent | PDF (`com.adobe.pdf`), PNG, JPEG, HEIC (`public.png`, `public.jpeg`, `public.heic`) with `LSHandlerRank` `Alternate`, role `Viewer`; `LSSupportsOpeningDocumentsInPlace` = `NO` (copies the file in; avoids ITMS-90737) |
| `UIFileSharingEnabled` | absent | still absent |
| Extensions | none ("Extensions: none") | exactly one: `ThuisShare.appex`, bundle id `com.wystudio.inventory.share`, `NSExtensionPointIdentifier` `com.apple.share-services`, versions equal to the app's, `CFBundleLocalizations` `[en, nl]`, `CFBundleDisplayName` `Thuis` |
| Entitlements (signed app and appex, read with `codesign -d --entitlements - --xml`) | app: `keychain-access-groups` absent or exactly `[4BQ3BX3UHK.com.wystudio.inventory]`; no app groups, push or associated domains | app: `keychain-access-groups` = `[4BQ3BX3UHK.com.wystudio.inventory, 4BQ3BX3UHK.com.wystudio.thuis.shared]` (own group **first**); ThuisShare: `[4BQ3BX3UHK.com.wystudio.thuis.shared]`; `application-identifier` of each; still no app groups, push or associated domains |
| Usage strings | camera and photo library mention Voorraad | as the catalog row above |
| ATS | `{NSAllowsArbitraryLoads: false}`; Debug-only local networking | unchanged, and the same in the extension (Debug-only `NSAllowsLocalNetworking`) |
| Config keys | `INVRecognitionURL` (Vercel), `INVSyncURL` (Worker), `INVHouseholdOrigin`, keys forced empty | removed; `THUISOrigin` = `https://thuis.wystudio.be` in Release (and ignored by Release code anyway) |
| Secrets | `archive-and-upload.sh` refuses without the recognition and sync keys | no app keys any more: drop that check and `Secrets.xcconfig`'s keys (the file may stay, empty) |
| Privacy manifest (app) | APIs CA92.1, E174.1, C617.1; data types PhotosorVideos, OtherUserContent, UserID, DeviceID | same APIs (re-check: Keychain and file timestamps only); data types per the user's answer: **Name** (display name), **PurchaseHistory** (return orders and amounts), and, for what return labels carry, **Name** and **PhysicalAddress**, all linked, none for tracking; DeviceID stays (the session's device name and push later). App Store privacy label to match |
| Privacy manifest (extension) | - | `ShareExtension/PrivacyInfo.xcprivacy` (in the skeleton): CA92.1, C617.1, OtherUserContent linked; gains the same data types as the app's after the user's answer. check-release asserts it is in the appex |
| Quick Snap Home Screen shortcut | present | unchanged (opens the Inventory tab through `handleQuickAction`) |
| Debug markers absent | DEBUG marker strings; type names Demo, Gallery, StandIn, Fixture, PreviewHost, Stub, Fake, Mock | also `thuisDevSession`, `ThuisDevLaunch`, `thuisOrigin`, `DemoTransport`, `DemoResponder`, and no `*/Demo/Fixtures/*` file in the bundle; checked in the app **and** the extension binary |

## Keychain

Adding `keychain-access-groups` changes which group new items default to: the first one listed.
With the app's own group first (`4BQ3BX3UHK.com.wystudio.inventory`, which is also its
application identifier), every build 18 item stays readable and new items land where they did.
Only the session item is written to the shared group, explicitly. Device check: install build 18,
create data, pair or set a recovery code, update to 19 over it (TestFlight), confirm the recovery
code still shows in Account and sign-in works.

## Signing (core's first task)

Today `archive-and-upload.sh` archives **unsigned** (`CODE_SIGNING_ALLOWED=NO`: over SSH the
Mac's login keychain is locked) and only the export signs, with the cloud-managed Apple
Distribution certificate through the API key. With no signature in the archive, the export takes
the entitlements from the provisioning profile, not from `Inventory.entitlements`; the script's
own comment says so for the Keychain groups. Build 19 would then most likely ship with only
`[application-identifier]`: the app's write to the shared group fails with
`errSecMissingEntitlement` (no sign-in can be stored on TestFlight phones) and the extension
never sees a session.

So, before any area relies on the shared group:

1. Fill both entitlement files (the app: its own group, then the shared one; ThuisShare: the
   shared one). Run `scripts/release/archive-and-upload.sh --archive-only` on the skeleton plus
   that change. The user decided that automatic signing creates the extension's App ID
   (`-allowProvisioningUpdates` may register `com.wystudio.inventory.share` with Keychain
   Sharing and its profiles). `--archive-only` never uploads.
2. Read `codesign -d --entitlements - --xml` of the exported app **and** of
   `PlugIns/ThuisShare.appex`. Both groups present in the right order: done, keep the flow.
3. Missing: sign the archive itself so the export keeps its entitlements. Either archive with
   ad hoc signing (`CODE_SIGN_IDENTITY=-`, `CODE_SIGNING_ALLOWED=YES`, `CODE_SIGN_STYLE=Manual`:
   no keychain identity is needed, and the archived binaries carry the processed `.xcent`), or
   unlock the login keychain over SSH and archive with automatic signing,
   `-allowProvisioningUpdates` and the API key. Repeat step 2.
4. The export check in `archive-and-upload.sh` then asserts exactly
   `[4BQ3BX3UHK.com.wystudio.inventory, 4BQ3BX3UHK.com.wystudio.thuis.shared]` for the app and
   `[4BQ3BX3UHK.com.wystudio.thuis.shared]` for ThuisShare, and the application identifiers of
   both; it fails the upload otherwise.

The extension's App ID `com.wystudio.inventory.share` must exist in the developer account with the
Keychain Sharing capability (no App Group, no push). Decided: automatic signing creates it (the
Mac's Xcode account must be allowed to; if it is not, stop and report, do not work around it).
The archive needs a distribution profile for both bundle ids.

## Cut-over (the order of things on the day)

Data keeps arriving in the old places until every phone runs build 19, and some data can only
reach Thuis through the admin. In this order:

1. **Invite everyone first.** Every TestFlight tester gets a Thuis invite (console) and signs in
   to the web console once, before build 19 is uploaded: TestFlight may update a phone on its own,
   and build 19 shows only the sign-in screen until the person is signed in. Their old data is
   safe meanwhile (nothing on the phone changes).
2. **Household import, first pass.** `thuis admin inventory import-household --space home` on the
   NAS (backend inventory.md, "(a)"), photos from the household's R2 (`--photos-dir` filled with
   rclone, or `--photos-worker`). Check the counts in the console.
3. **Upload build 19** (the checks below pass).
4. **Household import, second pass**, after the last phone shows build 19 (the console's
   Sessions list shows each phone's app sessions): the same command again. It is idempotent and
   the later `updated_at` wins, so writes made on build 18 phones after the first pass arrive
   now. Then switch the household server off.
5. **Old backups.** For each person whose Account shows "Your old backup code" (and for every
   import report that listed photos only in the old backup): `thuis admin inventory
   import-r2-backup` into **the same space their phone imported into**, reading the code from a
   file or stdin. It fills photos that arrived without bytes by id. Keep the Cloudflare Worker
   running until this is done for everyone, then retire it.
6. **App Store Connect**: rename the app record from Voorraad to Thuis (App Information > Name,
   in App Store Connect; TestFlight shows that name). The user does this; the build's own name
   comes from the plist and catalog.

## Before upload

1. The cut-over steps 1-2 are done.
2. The client was regenerated from the server that runs at `thuis.wystudio.be` (or the commit it
   runs), `prepare.mjs --check` and `reasons.mjs --check` pass (api-client.md); any reason
   without a text is listed in the release notes (it shows the English `detail` in English and
   the code's text in Dutch).
3. `check-release.sh` and `archive-and-upload.sh` pass with the changes above, the entitlement
   check included.
4. Device checks in `RELEASE.md` plus: sign in with the real passkey; open an invite QR from the
   app; "Open in Thuis" from Files and Mail for a PDF and a photo, signed in and signed out;
   share a label from Photos and from Mail to Thuis, position it and print it without leaving
   Mail; print a label on the household printer, and with the printer's computer off; airplane
   mode browsing, a QR scan and a queued Quick Snap sent after; sign out with an unsent draft;
   a revoked session from the console; Dutch; an iPad (platform `ipados`, drag a label onto
   Returns).
5. App Store privacy answers updated to the manifests.
