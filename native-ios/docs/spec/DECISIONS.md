# Decisions (binding for implementation)

These override any "RECOMMEND" or open question in the specs. Where a spec and this file disagree, this file wins. Section numbers refer to `00-index.md` §4 (U1–U12).

## Made by the user

| # | Decision |
|---|---|
| — | **The app is called Thuis from build 19 on** (docs/thuis/README.md). The name under the icon, `CFBundleDisplayName` and `CFBundleName` (Info.plist and `InfoPlist.xcstrings`, en and nl) are Thuis; the bundle id, the team, the product and module names (`Inventory`) and `inventory://` stay, and `thuis://` is added. It replaces the Voorraad decision below for the name only; English and Dutch stay. |
| — | **Superseded in build 19: the app was called Voorraad, and ships in English and Dutch** (December 2026). The name under the icon is Voorraad in both languages (`CFBundleDisplayName`, `CFBundleName`, the onboarding brand). What an update must keep stays as it was: bundle id `com.wystudio.inventory`, the `inventory://` scheme printed on QR labels, the Xcode target and module names. Dutch is the `nl` half of the String Catalog, written in `scripts/strings/locales/nl.ts` (see `scripts/strings/README.md`); this overrides the "English only" parts of U9 below: dates follow the language of the copy, the preset space names and the search results' second line are catalog entries. |
| — | **Replace in place.** Same bundle id `com.wystudio.inventory`, same team, ships as an update. On first launch, adopt everything the Expo build left on the device (02). |
| — | **Fully native look.** System fonts, stock SwiftUI controls, Liquid Glass. Keep only the brand colours listed under U2. |
| — | **iOS 26 minimum**, Swift 6 language mode with complete strict concurrency. |
| — | **Location.** `native-ios/` in this repo. The Expo-generated `ios/` folder is left alone. |
| U1 | **Release state: TestFlight only** (no App Store users yet). Last EAS build is `0.1.0 (15)`. The first native build is `0.2.0`, build number ≥ 16. Team ID `4BQ3BX3UHK`. App Store Connect app `6795274058`. The production app keys live in EAS env (`EXPO_PUBLIC_RECOGNITION_KEY`, `EXPO_PUBLIC_SYNC_KEY`) and are written to a gitignored `Config/Secrets.xcconfig`, never committed or printed. Preview config uses the production endpoints. The in-place adoption still has to work (testers have real data), but release gating is TestFlight-level, not App Store-level. |
| U2 | **AccentColor = ink**: `#1C211E` (light) / `#E8ECE8` (dark). A named `Tape` colour (`#FFD23F` light / `#F4CA3C` dark) is used only where yellow carries meaning: the short-code tape, the mark, the drop-zone badge, the camera accent. Never use `Tape` as a text or control tint. |
| U5 | **Middle Add tab.** Tabs: Home · Spaces · Add · Scan · Drop zone, as today. Selecting Add does not switch tabs; it presents the Add sheet. Long-press (context menu) on Add offers Quick Snap. Also add a Home Screen quick action "Quick Snap" (`UIApplicationShortcutItem`). Per-tab navigation stacks. Search stays on Home (no `Tab(role: .search)`). Primary actions (Save) stay in a bottom bar where RN had one. Deep links: only `inventory://c/<token>`, queued until onboarding completes. |
| U6 | **Fix data-loss bugs; keep visible parity otherwise.** Fix anything that loses data, blocks a queue forever or double-writes. That covers the 03 list (B1, B2, B3, B8, B11, B12, the sync-exclusivity races: restore waits for an in-flight pass, and `enable`/`backupNow` take the flag), an automatic pass silently clearing a backup error, and Quick Snap "Keep shooting" resetting the expected count. B12 (a reinstall with a surviving recovery code would upload an empty db over real backups): never upload a backup from a database that has no user rows when the account already has backups; offer Restore instead. Recognition sends the real media type, sniffed from magic bytes. Keep copy, timing and visible behaviour identical otherwise. Cosmetic RN quirks stay (parity). |

| — | **React Native is going away.** Once the native app ships, the RN app (and with it Android and the RN web build) will be removed. Don't spend effort on RN fixes, and don't keep native behaviour bug-compatible with RN for Android's sake. What still binds: (1) adopting the Expo build's on-device data (TestFlight testers update in place); (2) the unchanged backends' wire contracts; (3) the home server, which runs the shared TS data layer (`src/core`, `src/db`, `src/repositories`, via `home-server/tsconfig.json` paths) and serves the desk page at `home-server/web`. Household mode, household dumps and imports therefore keep exact schema and search parity with that code. `strings.ts` is imported once into the String Catalog, which then becomes the source of copy. |

## Defaults taken (from 00-index §4 recommendations)

| # | Decision |
|---|---|
| U3 | The icon is the brand mark as a storage box on tape yellow, with a dark and a tinted appearance, drawn by `scripts/icon/make-icon.py` (December 2026; before that, the Expo placeholder). Launch screen: plain system background (`UILaunchScreen` empty dict). |
| U4 | iPad stays supported (required). `TabView` with `.tabViewStyle(.sidebarAdaptable)`; content in a readable column of max 640 pt; capture screen portrait-only on iPhone, any orientation on iPad, with the preview rotating correctly. |
| U7 | Camera: keep the RN crop to the preview aspect (WYSIWYG). AVCam-style focus: tap = one-shot autofocus and exposure at the point, then return to continuous autofocus with subject-area-change monitoring. Zero shutter lag off. No pinch zoom or Camera Control in v1. Raise `maxPhotoQualityPrioritization` before starting the session (05 C5). |
| U8 | Preferences live in `UserDefaults` and may be included in device backups. |
| U9 | The String Catalog is **generated once from `src/i18n/strings.ts`** by a script in `native-ios/scripts/` (output committed; after RN is removed the catalog is edited directly). Keys mirror the strings.ts path (e.g. `boot.opening`). Dates and lists are pinned to en-GB formatting as in RN. Preset space names and the `'Home'` / `'This phone'` fallbacks stay literal. The hard-coded English search subtitles stay in the repository layer (parity with the home server, which runs the same TS). |
| U10 | No new features in v1: no background tasks, no telemetry vendor (no-op release sink), no SSE, no photo replacement, no copy button for the recovery code, no direct print. |
| U11 | First launch purges only `Caches/{ImageManipulator,Camera,ImagePicker}` and `label-*.png`. No `item-photos` sweep. The RN AsyncStorage directory is left in place. |
| U12 | **Replaced in build 19** by the Thuis server's OpenAPI contract (`openapi/thuis.json`, the client generated from it in `ThuisAPI`; `backend/docs/architecture.html`). Kept for the earlier app inside the Inventory tab until inventory retires it: data semantics stay at parity with the home server's shared TS data layer (including one-sided accent folding in search), because household mode and household imports run through it. The native app never ships a schema version (`user_version` > 7) or table the home server hasn't shipped. |

## Implementation-level defaults

- Project generated by **XcodeGen** from `native-ios/project.yml`; the `.xcodeproj` is gitignored and regenerated.
- Logic lives in the local SwiftPM package `native-ios/Packages/InventoryKit`, with platforms `.iOS(.v26)` and `.macOS(.v15)` so that `swift test` runs on the build Mac (macOS 15.7) without a simulator. Code that needs UIKit, AVFoundation capture, VisionKit or SwiftUI goes in the app target, or behind `#if canImport(UIKit)`.
- Dependencies (SwiftPM): GRDB 7 (system SQLite; no `DatabaseMigrator`); a WebP encoder (libwebp via `SDWebImageWebPCoder`, or a libwebp SwiftPM package) for photo encoding.
- Swift Testing (`import Testing`) for all new tests.

## Retired in build 19 (Thuis)

The household server (household mode, household dumps and imports, the desk page), the Worker
backup (`INVSyncURL`, `x-inventory-key`, the recovery code as a backup key) and the Vercel
recognition endpoint (`INVRecognitionURL`) are retired with build 19: the Thuis server holds the
household's data, backups and photo suggestions (docs/thuis/migration.md). The parts of U1, U6,
U10 and U12 and the React Native note above that speak of them bind only the earlier app's code
that still runs inside the Inventory tab until inventory replaces it; the app keys are no longer
shipped once inventory removes those clients. Build numbers continue from 19, version `0.3.0`.
