# Release changes for build 19

Owner: core (`scripts/release/`, `docs/RELEASE.md`, the plists, entitlements, `project.yml`).
Build 19 is the first build with a different name, a second bundle (the share extension), new
entitlements and a new server. Everything below that `check-release.sh`, `archive-and-upload.sh`
or `RELEASE.md` asserts today changes on purpose and must be changed in those files in the same
commit as the code.

| Item | Asserted today (build 18) | Build 19 |
|---|---|---|
| `CFBundleDisplayName`, `CFBundleName` | `Voorraad` | `Thuis` (bundle id, team, product name `Inventory` unchanged) |
| `CFBundleURLSchemes` | `["inventory", "com.wystudio.inventory"]` | `["inventory", "com.wystudio.inventory", "thuis"]` (`thuis://auth/callback`, `thuis://invite/<code>`) |
| `CURRENT_PROJECT_VERSION` | at least 16 (18 now) | **19**, the same in the extension |
| `MARKETING_VERSION` | 0.2.0 | 0.3.0 (question for the user) |
| Document types | `CFBundleDocumentTypes`, `LSSupportsOpeningDocumentsInPlace` absent | PDF (`com.adobe.pdf`), PNG, JPEG, HEIC (`public.png`, `public.jpeg`, `public.heic`) with `LSHandlerRank` `Alternate`, role `Viewer`; `LSSupportsOpeningDocumentsInPlace` = `NO` (copies the file in; avoids ITMS-90737) |
| `UIFileSharingEnabled` | absent | still absent |
| Extensions | none ("Extensions: none") | exactly one: `ThuisShare.appex`, bundle id `com.wystudio.inventory.share`, `NSExtensionPointIdentifier` `com.apple.share-services`, versions equal to the app's |
| Entitlements | app: `<dict/>`; `keychain-access-groups` absent or exactly `4BQ3BX3UHK.com.wystudio.inventory`; no app groups, push or associated domains | app and extension: `keychain-access-groups` = `[4BQ3BX3UHK.com.wystudio.inventory, 4BQ3BX3UHK.com.wystudio.thuis.shared]` for the app (own group **first**), `[4BQ3BX3UHK.com.wystudio.thuis.shared]` for the extension; still no app groups, push or associated domains |
| Usage strings | camera and photo library mention Voorraad | mention Thuis; same purposes (photos of items, return labels from the library) |
| ATS | `{NSAllowsArbitraryLoads: false}`; Debug-only local networking | unchanged |
| Config keys | `INVRecognitionURL` (Vercel), `INVSyncURL` (Worker), `INVHouseholdOrigin`, keys forced empty | removed; `THUISOrigin` = `https://thuis.wystudio.be` in Release (and ignored by Release code anyway) |
| Secrets | `archive-and-upload.sh` refuses without the recognition and sync keys | no app keys any more: drop that check and `Secrets.xcconfig`'s keys (the file may stay, empty) |
| Privacy manifest | APIs CA92.1, E174.1, C617.1; data types PhotosorVideos, OtherUserContent, UserID, DeviceID | same APIs (re-check: Keychain and file timestamps only); data types add **Name** (display name, linked), **PurchaseHistory** (return orders and amounts, linked) and keep the rest; nothing used for tracking (question for the user, App Store privacy label to match) |
| Quick Snap Home Screen shortcut | present | unchanged |
| Debug markers absent | DEBUG marker strings; type names Demo, Gallery, StandIn, Fixture, PreviewHost, Stub, Fake, Mock | also `thuisDevSession`, `ThuisDevLaunch`, `thuisOrigin`, `DemoTransport`, `DemoResponder`; checked in the app **and** the extension binary |

## Keychain

Adding `keychain-access-groups` changes which group new items default to: the first one listed.
With the app's own group first (`4BQ3BX3UHK.com.wystudio.inventory`, which is also its
application identifier), every build 18 item stays readable and new items land where they did.
Only the session item is written to the shared group, explicitly. Device check: install build 18,
create data, pair or set a recovery code, update to 19 over it (TestFlight), confirm the recovery
code still shows in Account.

## Signing

The extension's App ID `com.wystudio.inventory.share` must exist in the developer account with the
Keychain Sharing capability (no App Group, no push). Automatic signing creates it when the Mac's
Xcode account may; otherwise it is made in the portal first (question for the user). The archive
needs a distribution profile for both bundle ids.

## Before upload

1. The admin has run `thuis admin inventory import-household` on the server for the household's
   data (migration.md), and the server at `thuis.wystudio.be` runs a backend with every reason
   this build has texts for (core re-reads `backend/modules/*/src/errors.rs` and the OpenAPI
   document; a new reason without a text falls back to the code's text, which is acceptable but
   listed in the release notes).
2. `check-release.sh` and `archive-and-upload.sh` pass with the changes above.
3. Device checks in `RELEASE.md` plus: sign in with the real passkey; open an invite QR from the
   app; "Open in Thuis" from Files and Mail for a PDF and a photo; share a label from Photos to
   Thuis; print a label on the household printer; airplane mode browsing and a queued Quick Snap;
   sign out and back in; a revoked session from the console; Dutch.
4. App Store privacy answers updated to the manifest.
