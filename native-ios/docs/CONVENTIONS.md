# Conventions for the native port

Read `docs/spec/DECISIONS.md` first; it overrides the specs. Then read the spec that owns the code you are writing (`docs/spec/00-index.md` §3 maps every RN source file to its owner spec).

The React Native app (Voorraad, builds up to 18) and its servers (`home-server/`, `worker/`, `server/`) are no longer in the repository. The specs, the `// RN:` comments and the fixture generators name their files as they were in commit `65c185d`, the last one that has them: read them there (`git show 65c185d:src/repositories/items.ts`). Its `src/i18n/strings.ts` and `src/i18n/format.ts` moved to `scripts/strings/i18n/`.

## Building and testing

The code is written on Linux and compiled on the Mac over SSH. There is no Swift toolchain on Linux.

| Command | What it does |
|---|---|
| `native-ios/scripts/mac.sh test` | `swift test` for `Packages/InventoryKit` on the macOS host. Pass `--filter <regex>` to narrow. |
| `native-ios/scripts/mac.sh build` | Generates the Xcode project and builds the app for the iOS simulator. |
| `native-ios/scripts/mac.sh apptest` | Runs the app-hosted `InventoryTests` on this checkout's own simulator. |
| `native-ios/scripts/mac.sh uitest` | Runs the XCUITest `InventoryUITests` (in `UITests/`) on the same simulator. |
| `native-ios/scripts/mac.sh run out.png [args…]` | Builds, installs, launches (with launch arguments) and screenshots the app on this checkout's simulator. |
| `native-ios/scripts/mac.sh launch out.png [args…]` | Relaunches the installed app with launch arguments, without building, and screenshots it. |
| `native-ios/scripts/mac.sh openurl <url> out.png` | Opens a URL (e.g. `inventory://c/<token>`) in the simulator and screenshots it. |

`run`, `launch` and `openurl` honour `APPEARANCE=dark`, `CONTENT_SIZE=accessibility-extra-extra-extra-large` (any `simctl ui content_size` value) and `RUN_SETTLE_SECONDS` (the wait before the screenshot, default 4). Launch arguments reach the app as given: quote one that holds spaces or a `>` (`-demoRoute 'add>containerNew:Garage'`). Look at screenshots with the Read tool. In Debug builds, `-gallery <name> [-galleryPage <n>]` shows an area's gallery instead of the app (`App/Shared/DebugGallery.swift`), so views can be checked without navigating to them, and `-demo YES` (with `-demoTab`, `-demoRoute`, `-demoSeed`, `-demoArea`/`-demoState`, `-demoToast`, `-demoHousehold`, `-demoOpen`; `App/Shell/ShellDemo.swift`) runs the app on sample data in memory and opens any screen state without tapping. `docs/UI-KIT.md` ("Screen foundation") lists the route specs and the seeded names.

**Thuis (build 19).** `docs/thuis/` is the contract; read its README and your area's file before
`docs/spec/`. In Debug, `-demo YES` runs the Thuis shell against the demo transport (each area's
`DemoResponder`, dev-loop.md "Demo mode"); `-thuisTab inventory|returns` and
`-thuisShow account|invite|sessions|privacy|scanner` open a tab or a screen after sign-in for
screenshots; `-thuisOrigin http://localhost:18180 -thuisDevSession "$(~/thuis-dev/mint.sh <person>)"`
signs in to the shared dev server (dev-loop.md). `-legacyShell YES` shows the earlier app alone,
as build 18 did; today's UI tests launch with it until inventory's tab root replaces that app.
The generated client is regenerated with `scripts/openapi/generate.sh` (never edited by hand), and
`node native-ios/scripts/openapi/outputs.mjs --check`, `prepare.mjs --check` and `reasons.mjs
--check` say whether the committed outputs are current.

`docs/UI-KIT.md` explains how a screen is built on the shell and lists every shared component and media view.

Each checkout, including each git worktree, gets its own folder and simulator on the Mac, so parallel work never collides. Full logs land in `native-ios/.build-logs/`, and stdout shows a filtered summary.

`test`, `build`, `apptest`, `uitest` and `run` first take one of `MAC_SLOTS` (default 4) build slots, so many parallel checkouts don't exhaust the Mac's memory. While all slots are busy the command prints a waiting line and blocks, so run long commands in the background rather than letting a tool timeout kill them. When a worktree's work is finished and committed, run `mac.sh clean` to free its folder and simulator on the Mac.

## Code

- Swift 6 language mode with complete strict concurrency. No `@unchecked Sendable` or `nonisolated(unsafe)` without a comment that justifies it.
- Logic belongs in `Packages/InventoryKit` so it runs under `swift test` on macOS. Only views and code that needs UIKit, AVFoundation capture or VisionKit go in the app target (`App/`). Guard Apple-platform-only APIs with `#if canImport(UIKit)` where a package type needs them.
- Package types the app uses are `public`. Keep everything else `internal`.
- Behaviour must match the RN app unless `DECISIONS.md` says otherwise. Where parity is subtle, leave a short comment naming the RN source (`// RN: src/repositories/items.ts:120`). Don't comment the obvious.
- Avoid force unwraps and `try!` outside tests.
- Copy comes from `InventoryStrings` (`L10n`); never hard-code user-facing English in other modules. The exception is the strings the RN repositories hard-code themselves, which stay literal for parity (DECISIONS U9).
- Copy RN never had (a native-only state) goes in your area's own `scripts/strings/native/<area>.ts` (`home`, `account`, `labels`, `places`, `item`, `add`, `capture`), shaped like `strings.ts`; then run `node native-ios/scripts/strings/generate.mjs` and commit the outputs. Never edit `scripts/strings/i18n/strings.ts` for it, nor the generated outputs by hand. The generator fails on a key that already exists in `strings.ts` or another area's file (`scripts/strings/README.md`). Never show an error's own message: word failures with `describeError` (through `ErrorStateView` or `SaveNoticeCopy`).
- No new SwiftPM dependencies without a note in your report explaining why.

## Tests

- Swift Testing (`import Testing`, `@Test`, `#expect`, `#require`). Use parameterised `arguments:` for RN `it.each` tables.
- Use the shared test support instead of writing your own: `InventoryTestSupport` (`ManualClock`, `TemporaryDirectory`, `TemporaryDefaults`, `RecordingTelemetry`), `TelemetryReporter(sink:)` for injecting telemetry into models and services, and the seam fakes in `Tests/InventoryAppModelsTests/Support/SharedSeamsFakes.swift` (toasts, confirms, haptics, invalidation).
- Test targets are shared between areas. Give every top-level type in a test target (suites and helpers) a name that starts with your area, so parallel work never clashes.
- Port every RN test the owner spec lists for your area, and name each Swift test after the RN test it ports.
- The string generator has Node tests: `node --test native-ios/scripts/strings/generate.test.mjs` (they also check that the committed outputs are current). Run `(cd native-ios/scripts/strings && npm ci)` once first.
- **Parity vectors:** where Swift must match JS byte for byte (tokenizer, folding, base32, ids, formatting, strings), the expected outputs were generated by running the real TypeScript of the React Native app, and are committed as JSON under `Tests/<Target>/Fixtures/` (loaded with `Bundle.module`). Since that app left the repository, the vectors are fixed. To regenerate one, use a checkout of commit `65c185d` (`git worktree add ../inventory-rn 65c185d`, then `npm ci` there): write a throwaway Jest test at `src/__vectors__/__tests__/<name>.test.ts` (the `logic` project only matches `__tests__/*.test.ts`) that writes JSON, run it with `npx jest --selectProjects logic src/__vectors__`, delete the throwaway test afterwards, and copy the JSON back. The generators in `Tests/**/Fixtures/**/generator/` are such tests; their headers have the commands.
- Database fixtures at historical schema versions were produced the same way with `src/db/nodeDatabase.ts` (in that checkout), which runs the real migrations on `node:sqlite`.

### Time in tests

`swift test` runs the whole package at once, and the build Mac also builds other checkouts, so a test process can be starved for several seconds: a 100 ms timer has been seen to wake six seconds late. Tests must not depend on how fast the machine is.

- Never assert wall-clock durations. Inject the clock (every deadline, debounce and timer takes `clock:`) and drive it with `ManualClock`: `waitForSleepers` until the timer is armed, then `advance(by:)` exactly to the deadline. Pass `waitForSleepers` an explicit generous timeout (60 s) where the Mac may be loaded.
- A fake that holds a call must let a cancelled caller go (as a GRDB read is interrupted), and every wait on it needs a generous real-time limit that records an issue, so a regressed model fails instead of hanging the run (`ScanTestLatch`, `HomePerfCancellableReads`, `labelsEventually`).
- Real time is only a watchdog: `ScanTestLatch.patience` fails a test that is still waiting after 30–60 s. Waits that poll end as soon as their condition holds.
- Bound a polling wait by real time (60 s), never by a count of `Task.yield()`s: under load 100 000 yields have passed before the model's task ran.
- Network clients in tests get a `ManualClock` that never moves unless the test is about the deadline, so no exchange times out because the process was slow.
- Performance guards measure the CPU time of the thread that ran the work, inside the database closure, best of several runs, against limits far above what a quiet Mac measures (`InventoryPerformanceTests`, docs/PERFORMANCE.md). Measure-only reports run only with `INVENTORY_PERF=1` (`mac.sh shell 'cd Packages/InventoryKit && INVENTORY_PERF=1 swift test --scratch-path ~/inventory-native/<key>/spm-build --filter PerfReport'`).

## Git

- Work on the branch you are given and commit only files under `native-ios/`. Never modify the backend or the specs, unless your task says so.
- Commit messages: short imperative subject line and a body explaining what and why. No attribution trailers.
