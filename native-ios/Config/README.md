# Build configuration

| File | Committed | Purpose |
|---|---|---|
| `Shared.xcconfig` | yes | `THUIS_ORIGIN` (the production Thuis server, `https://thuis.wystudio.be`) |
| `Debug.xcconfig`, `Preview.xcconfig`, `Release.xcconfig` | yes | Per-configuration settings. `Debug.xcconfig` turns on the Debug-only Info.plist keys (below) |
| `Secrets.xcconfig` | **no** (gitignored) | nothing in build 19 (it held build 18's `INV_RECOGNITION_KEY` and `INV_SYNC_KEY`); still included when present |
| `Local.xcconfig` | **no** (gitignored) | Debug-only developer overrides, e.g. `THUIS_ORIGIN = http:/$()/localhost:18180` for the shared dev server |

`THUIS_ORIGIN` reaches the app as the Info.plist key `THUISOrigin`, read **only in Debug** and only
when it is a development origin (docs/thuis/dev-loop.md); Release always talks to
`https://thuis.wystudio.be`, and `-thuisOrigin <url>` overrides it for one Debug run. Build 18's
`INV…` Info.plist keys (Vercel recognition, the Worker backup, the household origin and their app
keys) went with the clients that read them (inventory, migration.md); `scripts/release/check-release.sh`
fails if one comes back. Everything here ships inside the app and is public by design.

## The app keys (`Secrets.xcconfig`)

Build 19 ships no app keys and reads none: photo suggestions go through the Thuis server
(`/api/v1/recognize`). `scripts/release/write-secrets.sh`, which wrote the file from the Expo
project's EAS environment, left the repository with the Expo app; a build 18 checkout still has it.

## Debug-only Info.plist keys

`App/Resources/Info.plist` goes through the C preprocessor (`INFOPLIST_PREPROCESS` in
`project.yml`). `Debug.xcconfig` defines `INV_DEBUG_LOCAL_NETWORK=1` in
`INFOPLIST_PREPROCESSOR_DEFINITIONS`, which adds `NSAllowsLocalNetworking` and
`NSLocalNetworkUsageDescription` for a `Local.xcconfig` that points at a dev server on the LAN.
Preview and Release define nothing, so they only talk to https hosts.
`scripts/release/check-release.sh` checks this on the built Release app.
