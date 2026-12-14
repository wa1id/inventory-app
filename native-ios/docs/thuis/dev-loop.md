# Development loop: the simulator against a local server

Goal: build on Linux, run in the simulator on the Mac (`macbook-pro-2`), talk to a Thuis server
running on this Linux machine, and be signed in without anyone's real passkey. Nothing here may
exist in a Release build or weaken production sign-in.

## 1. A local server (Linux)

Use the local stack from `backend/deploy/local` and `backend/README.md` (API on
`127.0.0.1:18180`, Pocket ID on `:18181` by default). Ports are shared with other projects on this
machine: check `ss -tlnp` first and pick free ones if those are taken; never stop someone else's
process. Never edit `backend/`; run the main tree's binary or a build of your worktree's copy.

Seed it:

```sh
thuis admin create-user --name "Dev" --admin --locale en      # prints the user id
thuis admin invite --name "Dev Two" --space <space-id>:member # for invite flows
```

## 2. Reach it from the simulator

The simulator shares the Mac's network, so a reverse tunnel makes the Linux port the Mac's
`localhost`:

```sh
ssh -N -R 18180:127.0.0.1:18180 macbook-pro-2   # add -R 18181:... for Pocket ID flows
```

Debug builds already allow plain HTTP to local hosts (`NSAllowsLocalNetworking`, Debug-only
through `INV_DEBUG_LOCAL_NETWORK`).

## 3. Point the app at it (Debug only)

`Config/Local.xcconfig` (gitignored, Debug only) sets `THUIS_ORIGIN = http:/$()/localhost:18180`.
Core reads `THUISOrigin` from the Info.plist **only under `#if DEBUG`**, and only when its host is
`localhost`, `127.0.0.1` or ends in `.local`; Release always uses `ThuisConfig.productionOrigin`.
A launch argument overrides it for one run: `-thuisOrigin http://localhost:18180`.

## 4. Be signed in without a passkey

Two ways; both reach the same `ThuisSession`.

**A. A minted session (the everyday loop; needs backend request 1).**

```sh
thuis admin app-session --user <user-id> --device-name "Simulator"   # prints the token once
scripts/mac.sh run -- -thuisOrigin http://localhost:18180 -thuisDevSession <token>
```

`-thuisDevSession` is read by `ThuisDevLaunch` (core), compiled only under `#if DEBUG`, accepted
only together with a loopback/`.local` origin, and stored like a real session (so a 401 behaves
as in production). `check-release.sh` asserts the strings `thuisDevSession` and `ThuisDevLaunch`
are absent from the Release binary (release.md). The server side is an admin CLI on the
server's machine: it needs shell access to the server, so it opens no new way in.

**B. The real flow with a newcomer invite (no backend change).** Configure the local Pocket ID
client (`THUIS_OIDC_*` for the local stack, see `backend/README.md`), tunnel `:18181` too, create
an invite for a new person, and scan or open it in the app. A newcomer signs up through Pocket
ID's one-time code page, so no passkey is needed. Use it to test sign-in itself and
`passkey_setup_url`; it costs a new user per run.

UI tests use A (`-thuisDevSession` from the test's launch arguments, the token from an
environment variable the test runner sets). They are skipped when it is not set.

## 5. Demo mode (no server)

`-demo YES` keeps working: in Debug, core's composition root swaps the transport for
`DemoTransport` (Debug only, `#if DEBUG`), which answers from each area's recorded fixtures
(`Fixtures/*.json`) and a fixed `/me`. Each area adds a `DemoResponder` for its own operations in
its own folder (`App/Thuis/Demo/<Area>DemoResponder.swift`). Screenshots and previews use it.

## 6. Commands

```sh
scripts/mac.sh test           # package tests (macOS host)
scripts/mac.sh build          # the app for the simulator, unsigned
scripts/mac.sh apptest        # app-hosted tests, signed ad hoc (Keychain works)
scripts/mac.sh run -- <args>  # install and launch with launch arguments
scripts/mac.sh openurl 'thuis://invite/<code>'
scripts/mac.sh screenshot     # light, dark, Dutch
```

`run` builds unsigned today, and the Keychain fails (-34018) in an unsigned simulator app; core
changes `run` to sign ad hoc like `apptest` (core.md).
