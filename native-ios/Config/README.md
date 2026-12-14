# Build configuration

| File | Committed | Purpose |
|---|---|---|
| `Shared.xcconfig` | yes | `THUIS_ORIGIN` (the production Thuis server, `https://thuis.wystudio.be`), and the earlier app's endpoints and timeouts until inventory retires those clients |
| `Debug.xcconfig`, `Preview.xcconfig`, `Release.xcconfig` | yes | Per-configuration environment name (`development`, `preview`, `production`). `Debug.xcconfig` also turns on the Debug-only Info.plist keys (below) |
| `Secrets.xcconfig` | **no** (gitignored) | `INV_RECOGNITION_KEY` and `INV_SYNC_KEY`, the shared app keys sent as `x-inventory-key` |
| `Local.xcconfig` | **no** (gitignored) | Debug-only developer overrides, e.g. `THUIS_ORIGIN = http:/$()/localhost:18180` for the shared dev server |

`THUIS_ORIGIN` reaches the app as the Info.plist key `THUISOrigin`, read **only in Debug** and only
when it is a development origin (docs/thuis/dev-loop.md); Release always talks to
`https://thuis.wystudio.be`, and `-thuisOrigin <url>` overrides it for one Debug run. The earlier
app's values reach it through custom Info.plist keys (`App/Resources/Info.plist`, `INV…`), which
`AppConfig` parses; build 19 removes them with the clients that read them (inventory), and
`scripts/release/check-release.sh` fails while they are still there. Everything here ships inside the app and is public by design, including the keys.
Still, never commit, print or paste them.

## The app keys (`Secrets.xcconfig`, the earlier app only)

Build 19 ships no app keys: `archive-and-upload.sh` no longer reads this file. It matters only
for a Debug build of the earlier app's recognition and backup clients while they still exist.

Write it from the EAS production environment with the release script. It runs `eas env:get` and
never prints a value:

```sh
native-ios/scripts/release/write-secrets.sh
```

The file it writes:

```
INV_RECOGNITION_KEY = <value>
INV_SYNC_KEY = <value>
```

Without it the app still builds. Recognition and sync requests then go out without the key and the
servers answer 401, which the app shows as a failed suggestion or a failed backup.

## Debug-only Info.plist keys

`App/Resources/Info.plist` goes through the C preprocessor (`INFOPLIST_PREPROCESS` in
`project.yml`). `Debug.xcconfig` defines `INV_DEBUG_LOCAL_NETWORK=1` in
`INFOPLIST_PREPROCESSOR_DEFINITIONS`, which adds `NSAllowsLocalNetworking` and
`NSLocalNetworkUsageDescription` for a `Local.xcconfig` that points at a dev server on the LAN.
Preview and Release define nothing, so they only talk to https hosts.
`scripts/release/check-release.sh` checks this on the built Release app.
