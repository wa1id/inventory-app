# Development loop: the simulator against a local server

Goal: build on Linux, run in the simulator on the Mac (`macbook-pro-2`), talk to a Thuis server
running on this Linux machine, and be signed in without anyone's real passkey. Nothing here may
exist in a Release build or weaken production sign-in. Owner: core, which sets it up once for all
four builders as part of its first work; the others use it.

## 0. Running now (set up by the orchestrator; use it, do not rebuild or reseed it)

- **Server**: `http://localhost:18180` on this Linux machine, from backend `329d1f6` exported to
  `~/thuis-dev/src` (started by `~/thuis-dev/serve.sh`, log `~/thuis-dev/serve.log`), database
  `thuis_dev_ios`, pdfium on. `curl -s localhost:18180/readyz`.
- **Tunnel**: `macbook-pro-2:18180 -> 127.0.0.1:18180`, already running: the simulator reaches the
  server at `http://localhost:18180`.
- **Print agent**: `~/thuis-dev/agent/` runs `thuis-print-agent` as printer "Dev printer" with a fake
  `lp`: every print lands as ZPL in `~/thuis-dev/prints/` (newest last) and reaches `printed`.
  The household Zebra is never involved.
- **People** (`~/thuis-dev/PEOPLE`): Walid (admin, for core), Dev Inventory, Dev Returns, Dev Labels
  (Partner preset: inventory.*, returns.*, printing.print; editors in House), plus the seed's
  Alice, Bob, Sam (invite open), Noor (invite expired). House and Garage hold seeded data and
  seven return cases.
- **A session without a passkey**: `TOKEN=$(~/thuis-dev/mint.sh "Dev Returns")` prints a real app
  session token (the backend's `thuis admin app-session`, so `scripts/dev/mint-session.sh` is no
  longer needed; core may delete it). Then
  `scripts/mac.sh run shot.png -thuisOrigin http://localhost:18180 -thuisDevSession "$TOKEN"`.
- **Rules**: never reseed or recreate `thuis_dev_ios`, never stop these processes, never point
  anything at production. Make your own test data under your own person (their personal space or
  House). The API document of this server is the one the client was generated from.

## 1. One shared dev server (core sets it up)

Four builders share this machine (32 GB, other projects' servers running too) and one Mac network
stack, so there is **one** Thuis dev server for all of them, not one per builder.

- **Source**: a copy of the main branch's latest commit, outside every checkout:
  `git -C /home/walid/inventory-app archive <commit> backend | tar -x -C ~/thuis-dev/src`
  (a plain export: no worktree, nothing in the main tree touched). Core refreshes it when the
  backend lands something the app needs, and regenerates the client from the same build
  (api-client.md).
- **Build**: `CARGO_BUILD_JOBS=4 cargo build -p thuis -p thuis-print-agent` in
  `~/thuis-dev/src/backend`, into the copy's own `target/` (the seed script expects
  `target/debug/thuis` there, so do not set `CARGO_TARGET_DIR`). Never build inside the main
  checkout or a worktree's `backend/`.
- **Database**: the backend's own `scripts/dev-db.sh` container (`thuis-dev-db`, 127.0.0.1:55433,
  shared with the backend agents) with a database of the app's own, **`thuis_dev_ios`**, so
  nobody's `thuis_dev` is touched. Seed it with the backend's `scripts/dev-seed.sh` run from the
  copy (`THUIS_SEED_DB=thuis_dev_ios`; it recreates that database): Walid (the admin), Alice,
  Bob, the shared spaces House and Garage, a printer with its print computer, return cases in
  every state and two label files. Core signs in as Walid (the admin, for All spaces); then one
  person per other builder, so their data never mixes: `thuis admin create-user --name "Dev
  Inventory" --locale en`, `"Dev Returns"`, `"Dev Labels"`, each added to House as an editor
  from the console. Re-seeding drops them: core re-creates them and tells the builders.
- **pdfium**: `THUIS_PDFIUM_LIBRARY="$(scripts/fetch-pdfium.sh)"` once (cached under
  `~/.cache/thuis/pdfium`); without it PDF labels answer 503.
- **Ports**: check `ss -tlnp` first and never stop another project's process. Defaults 18180
  (API) and 18181 (Pocket ID, only if flow B is used); pick the next free ones otherwise and
  write the choice in `~/thuis-dev/PORTS`.
- **Serve**: `THUIS_BIND=127.0.0.1:18180 THUIS_PUBLIC_ORIGIN=http://localhost:18180
  THUIS_FILES_DIR=~/thuis-dev/files thuis serve` (the public origin must be the host the
  simulator uses, `localhost`, for cookies and redirects to match). One long-running process.
- **Printing without paper**: `thuis-print-agent` with `server_url = "http://localhost:18180"`,
  a token of its own (`thuis admin agent-token --name "Dev print agent" --scope printing.agent`), and
  `lp_command` pointing at a script that writes the ZPL it gets to `~/thuis-dev/prints/<time>.zpl`
  and exits 0 (`lpstat_command` likewise answers "ready"). Prints then reach `printed`, and
  stopping the agent gives the "computer off" states. **Never** point a dev agent at the
  household's Zebra.
- **Memory**: the server, Postgres and the agent take well under 2 GB; nothing else runs per
  builder. No Pocket ID container unless flow B is needed.

## 2. Reach it from the simulator

The simulator shares the Mac's network, and every builder's simulator (one per checkout) sees
the same Mac `localhost`, so **one** reverse tunnel serves them all; core keeps it running:

```sh
ssh -N -o ServerAliveInterval=30 -R 18180:127.0.0.1:18180 macbook-pro-2
```

Debug builds allow plain HTTP to local hosts (`NSAllowsLocalNetworking`, Debug only through
`INV_DEBUG_LOCAL_NETWORK`, in the app and the share extension).

## 3. Point the app at it (Debug only)

`Config/Local.xcconfig` (gitignored, Debug only) may set `THUIS_ORIGIN = http:/$()/localhost:18180`.
Core reads `THUISOrigin` from the Info.plist **only under `#if DEBUG`**, and only when
`ThuisConfig.isDevelopmentOrigin` accepts it; Release always uses `ThuisConfig.productionOrigin`.
A launch argument overrides it for one run: `-thuisOrigin http://localhost:18180`. A session is
tied to its origin (sign-in.md), so switching origins between runs never sends one server's token
to the other: the app shows sign-in instead.

## 4. Signed in without a passkey

Two ways; both reach the same `ThuisSession`.

**A. A minted session (the everyday loop).**

```sh
export THUIS_DEV_TOKEN=$(scripts/dev/mint-session.sh --db thuis_dev_ios --user "Dev Returns")
scripts/mac.sh run /tmp/shot.png -thuisOrigin http://localhost:18180 -thuisDevSession "$THUIS_DEV_TOKEN"
```

`scripts/dev/mint-session.sh` (core) writes an ordinary app session row into the **local** dev
database through the dev container's psql (`SET app.system = 'on'`; the token is
`thuis_s_` + base64url of 32 random bytes and only its SHA-256 is stored, exactly as the kernel
does), refuses any database not named `thuis_dev_<name>` and any container not labelled by
`dev-db.sh`, and prints the token once. It changes nothing under `backend/` and is never part of
the app. When the backend adds `thuis admin app-session` (README, backend request 1) the script
calls that instead.

`-thuisDevSession` is read by `ThuisDevLaunch` (core), compiled only under `#if DEBUG`, accepted
only together with a development origin, and stored like a real session (with that origin), so
a 401 behaves as in production. `check-release.sh` asserts the strings `thuisDevSession` and
`ThuisDevLaunch` are absent from the Release binaries (release.md).

**B. The real flow with a newcomer invite.** Needs a local Pocket ID (the backend's
`deploy/local` compose), `THUIS_OIDC_*` for it, its admin API (`THUIS_POCKET_ID_URL` and
`THUIS_POCKET_ID_API_KEY_FILE`, so opening the invite creates the newcomer's account), the
tunnel for 18181 too, and `THUIS_PUBLIC_ORIGIN=http://localhost:18180`. Create an invite for a new
person in the console and scan its QR code in the app. Use it only to test sign-in itself and
`passkey_setup_url`; it costs a new person per run.

**UI tests** use A: the test reads `THUIS_DEV_TOKEN` from its environment and passes
`-thuisOrigin` and `-thuisDevSession` as launch arguments. xcodebuild hands the test runner only
variables named `TEST_RUNNER_<name>`; `mac.sh uitest` forwards every `THUIS_DEV_*` of the calling
shell that way. Without `THUIS_DEV_TOKEN` the server-backed UI tests skip.

## 5. Demo mode (no server)

`-demo YES` keeps working: in Debug, core's composition root swaps the transport for
`DemoTransport` (`App/Thuis/Demo/`, Debug only, `#if DEBUG`), which asks each area's
`DemoResponder` in turn and answers `/me` itself. Each area writes its responder **in its own
folder** (`App/Screens/Inventory/Demo/`, `App/Screens/Returns/Demo/`,
`App/Screens/LabelImport/Demo/`) and its recorded JSON in a `Demo/Fixtures/` folder beside it.
Test-target fixtures are not in the app bundle, so demo fixtures are app resources: core excludes
every `*/Demo/Fixtures/*` from the Preview and Release builds (`EXCLUDED_SOURCE_FILE_NAMES` per
configuration in `project.yml`), and `check-release.sh` asserts none is in the bundle.
Screenshots and previews use demo mode.

## 6. Commands

```sh
scripts/mac.sh test                       # package tests (macOS host)
scripts/mac.sh build                      # the app for the simulator, unsigned
scripts/mac.sh apptest                    # app-hosted tests, signed ad hoc (Keychain works)
scripts/mac.sh uitest                     # UI tests; THUIS_DEV_* reach them
scripts/mac.sh run out.png -demo YES      # build signed ad hoc, install, launch with arguments, screenshot
APPEARANCE=dark scripts/mac.sh launch dark.png -demo YES               # relaunch, dark
scripts/mac.sh launch nl.png -demo YES -AppleLanguages '(nl)'          # relaunch, Dutch
scripts/mac.sh openurl 'thuis://invite/<code>' invite.png
scripts/mac.sh screenshot now.png         # one screenshot of what is on screen
```

`run` signs ad hoc (the Keychain fails with -34018 in an unsigned simulator app); `run` and
`launch` take the screenshot path first, then the launch arguments.
