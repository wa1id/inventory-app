#!/usr/bin/env bash
# Builds the app in the Release configuration for a device, unsigned and without the app keys,
# and checks what would ship (docs/RELEASE.md, "Release build"):
#
#   - the build succeeds with no warning from our own sources (App/, Packages/InventoryKit/Sources);
#   - the Release build settings are sane (whole module, -O, dSYM, no testability, dead-code
#     stripping, no DEBUG condition, arm64 only);
#   - the built Info.plist, as Thuis from build 19 on (docs/thuis/release.md): identity and the
#     name Thuis, the version (build 19 or later), every setting substituted, orientations,
#     capabilities, URL schemes (with thuis), the label document types, ATS without local
#     networking, the Quick Snap shortcut, the launch screen, no key an App Store update must not
#     add, none of the retired INV* configuration keys, THUISOrigin production;
#   - the built en.lproj and nl.lproj InfoPlist.strings: the name and the usage texts, and
#     "Voorraad" nowhere;
#   - exactly one extension, ThuisShare.appex: identity, versions equal to the app's, languages,
#     name, ATS, its privacy manifest;
#   - PrivacyInfo.xcprivacy is in the app, well formed and declares what the code uses;
#   - the asset catalog carries the AppIcon and the AccentColor;
#   - no Demo/Fixtures file anywhere in the bundle;
#   - the app and extension binaries are arm64 only, iOS 26 minimum, and hold no DEBUG-only code
#     or strings (the demo and its transport, the Thuis dev launch, the galleries, preview hosts,
#     stand-in cameras, the UI-test identifier, the debug log sink).
#
#   scripts/release/check-release.sh          from this Linux checkout: takes a Mac build slot
#                                             (like scripts/mac.sh), syncs, runs the checks on the
#                                             Mac and copies the build log back to .build-logs/
#   bash scripts/release/check-release.sh     on the Mac, inside the synced native-ios folder
#
# Never set -x here: nothing secret is read, but keep the habit of scripts/release.
set -euo pipefail

NATIVE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if [ "$(uname -s)" != "Darwin" ]; then
  MAC_HOST="${MAC_HOST:-macbook-pro-2}"
  KEY="$(printf '%s' "$NATIVE_DIR" | sha1sum | cut -c1-10)"
  # The same slots as scripts/mac.sh (one of MAC_SLOTS, held on fd 9 until this script exits).
  slots="${MAC_SLOTS:-4}" dir="$HOME/.cache/inventory-mac-slots" waited=0
  mkdir -p "$dir"
  while :; do
    got=0
    for i in $(seq 1 "$slots"); do
      exec 9>"$dir/slot-$i.lock"
      if flock -n 9; then got=1; break; fi
    done
    [ "$got" -eq 1 ] && break
    if [ "$waited" -eq 0 ]; then echo "[release] all $slots build slots are busy; waiting…" >&2; waited=1; fi
    sleep 5
  done
  mkdir -p "$NATIVE_DIR/.build-logs"
  status=0
  "$NATIVE_DIR/scripts/mac.sh" shell "bash scripts/release/check-release.sh" || status=$?
  scp -q "$MAC_HOST:inventory-native/$KEY/native-ios/.build-logs/release-build.log" "$NATIVE_DIR/.build-logs/release-build.log" 2>/dev/null \
    && echo "[release] build log: $NATIVE_DIR/.build-logs/release-build.log"
  exit "$status"
fi

# ---------------------------------------------------------------------------------------------
# On the Mac.
# ---------------------------------------------------------------------------------------------
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
cd "$NATIVE_DIR"
DERIVED="$(cd .. && pwd)/ReleaseDerivedData"
LOG="$NATIVE_DIR/.build-logs/release-build.log"
mkdir -p "$(dirname "$LOG")"
failures=0
ok() { printf 'ok    %s\n' "$*"; }
bad() { printf 'FAIL  %s\n' "$*"; failures=$((failures + 1)); }

echo "== xcodegen"
xcodegen generate --quiet

echo "== Release build (generic/platform=iOS, unsigned, app keys forced empty)"
# The retired app keys are forced empty on the command line (they outrank
# Config/Secrets.xcconfig) for as long as today's clients still read them.
build_status=0
xcodebuild -project Inventory.xcodeproj -scheme Inventory -configuration Release \
  -destination 'generic/platform=iOS' -derivedDataPath "$DERIVED" \
  CODE_SIGNING_ALLOWED=NO INV_RECOGNITION_KEY= INV_SYNC_KEY= \
  clean build >"$LOG" 2>&1 || build_status=$?
if [ "$build_status" -ne 0 ]; then
  grep -E "error:|\*\* BUILD" "$LOG" | head -40 || true
  bad "xcodebuild failed with exit $build_status (log: $LOG)"
  exit 1
fi
ok "BUILD SUCCEEDED (log: $LOG)"

ours="$(grep -E "warning: " "$LOG" | grep -E "/native-ios/(App|Packages/InventoryKit/Sources)/" | sort -u || true)"
if [ -n "$ours" ]; then
  printf '%s\n' "$ours" | head -40
  bad "warnings in our sources: $(printf '%s\n' "$ours" | wc -l | tr -d ' ')"
else
  ok "no warnings in App/ or Packages/InventoryKit/Sources/"
fi
others="$(grep -E "warning: " "$LOG" | grep -vE "/native-ios/(App|Packages/InventoryKit/Sources)/" | sort -u || true)"
if [ -n "$others" ]; then
  echo "note: $(printf '%s\n' "$others" | wc -l | tr -d ' ') warning(s) outside our sources:"
  printf '%s\n' "$others" | sed 's/^/      /' | head -20
fi

echo "== Release build settings (target Inventory)"
xcodebuild -project Inventory.xcodeproj -target Inventory -configuration Release -showBuildSettings \
  -sdk iphoneos 2>/dev/null >"$DERIVED/release-settings.txt"
setting() { awk -F' = ' -v k="$1" '$1 ~ "^ *"k"$" {print $2; exit}' "$DERIVED/release-settings.txt"; }
expect_setting() {
  local name="$1" want="$2" got
  got="$(setting "$name")"
  if [ "$got" = "$want" ]; then ok "$name = $got"; else bad "$name = '$got' (want '$want')"; fi
}
expect_setting SWIFT_COMPILATION_MODE wholemodule
expect_setting SWIFT_OPTIMIZATION_LEVEL -O
expect_setting DEBUG_INFORMATION_FORMAT dwarf-with-dsym
expect_setting ENABLE_TESTABILITY NO
expect_setting DEAD_CODE_STRIPPING YES
expect_setting ENABLE_NS_ASSERTIONS NO
expect_setting VALIDATE_PRODUCT YES
expect_setting ONLY_ACTIVE_ARCH NO
expect_setting ARCHS arm64
expect_setting STRIP_INSTALLED_PRODUCT YES
expect_setting SWIFT_STRICT_CONCURRENCY complete
expect_setting SWIFT_VERSION 6.0
expect_setting IPHONEOS_DEPLOYMENT_TARGET 26.0
expect_setting TARGETED_DEVICE_FAMILY 1,2
expect_setting PRODUCT_BUNDLE_IDENTIFIER com.wystudio.inventory
expect_setting DEVELOPMENT_TEAM 4BQ3BX3UHK
expect_setting CODE_SIGN_STYLE Automatic
# The version is project.yml's; it must be above the last EAS build, 0.1.0 (15) (DECISIONS U1),
# Thuis started at build 19 (docs/thuis/release.md), and the plain returns ship from build 20.
MARKETING="$(setting MARKETING_VERSION)" BUILD="$(setting CURRENT_PROJECT_VERSION)"
if [ "$(printf '%s\n%s\n' 0.1.0 "$MARKETING" | sort -V | tail -1)" = "$MARKETING" ] && [ "$MARKETING" != 0.1.0 ]; then
  ok "MARKETING_VERSION = $MARKETING (above 0.1.0)"
else
  bad "MARKETING_VERSION = '$MARKETING' (must be above the last EAS version 0.1.0)"
fi
if [[ "$BUILD" =~ ^[0-9]+$ ]] && [ "$BUILD" -ge 20 ]; then ok "CURRENT_PROJECT_VERSION = $BUILD (20 or later)"; else bad "CURRENT_PROJECT_VERSION = '$BUILD' (the plain returns ship from build 20)"; fi
export MARKETING BUILD
conditions="$(setting SWIFT_ACTIVE_COMPILATION_CONDITIONS)"
if printf ' %s ' "$conditions" | grep -qw DEBUG; then bad "SWIFT_ACTIVE_COMPILATION_CONDITIONS has DEBUG ('$conditions')"; else ok "SWIFT_ACTIVE_COMPILATION_CONDITIONS = '$conditions' (no DEBUG)"; fi
defines="$(setting GCC_PREPROCESSOR_DEFINITIONS)"
if printf ' %s ' "$defines" | grep -q 'DEBUG=1'; then bad "GCC_PREPROCESSOR_DEFINITIONS has DEBUG=1"; else ok "GCC_PREPROCESSOR_DEFINITIONS has no DEBUG=1"; fi
plistdefs="$(setting INFOPLIST_PREPROCESSOR_DEFINITIONS)"
if [ -z "$plistdefs" ]; then ok "INFOPLIST_PREPROCESSOR_DEFINITIONS empty (no Debug-only Info.plist keys)"; else bad "INFOPLIST_PREPROCESSOR_DEFINITIONS = '$plistdefs'"; fi

APP="$DERIVED/Build/Products/Release-iphoneos/Inventory.app"
echo "== Built app: $APP"
[ -d "$APP" ] || { bad "no Inventory.app"; exit 1; }
[ -d "$DERIVED/Build/Products/Release-iphoneos/Inventory.app.dSYM" ] && ok "Inventory.app.dSYM built" || bad "no dSYM"

echo "== Info.plist, privacy manifest and asset catalog"
/usr/bin/python3 - "$APP" <<'PY' || failures=$((failures + 1))
import plistlib, sys, os, subprocess, json
app = sys.argv[1]
failed = 0
def ok(m): print(f"ok    {m}")
def bad(m):
    global failed
    failed += 1
    print(f"FAIL  {m}")
def expect(name, got, want):
    (ok if got == want else bad)(f"{name} = {got!r}" + ("" if got == want else f" (want {want!r})"))

with open(os.path.join(app, "Info.plist"), "rb") as f:
    info = plistlib.load(f)

def walk(value, path=""):
    if isinstance(value, dict):
        for k, v in value.items(): yield from walk(v, f"{path}.{k}" if path else k)
    elif isinstance(value, list):
        for i, v in enumerate(value): yield from walk(v, f"{path}[{i}]")
    else:
        yield path, value
unsubstituted = [p for p, v in walk(info) if isinstance(v, str) and "$(" in v]
(bad if unsubstituted else ok)(f"no unsubstituted $(…) values {unsubstituted if unsubstituted else ''}".strip())

expect("CFBundleIdentifier", info.get("CFBundleIdentifier"), "com.wystudio.inventory")
expect("CFBundleDisplayName", info.get("CFBundleDisplayName"), "Thuis")
expect("CFBundleName", info.get("CFBundleName"), "Thuis")
expect("CFBundleShortVersionString", info.get("CFBundleShortVersionString"), os.environ["MARKETING"])
expect("CFBundleVersion", info.get("CFBundleVersion"), os.environ["BUILD"])
expect("CFBundleDevelopmentRegion", info.get("CFBundleDevelopmentRegion"), "en")
expect("MinimumOSVersion", info.get("MinimumOSVersion"), "26.0")
expect("UIDeviceFamily", info.get("UIDeviceFamily"), [1, 2])
expect("UIRequiredDeviceCapabilities", info.get("UIRequiredDeviceCapabilities"), ["arm64"])
expect("LSRequiresIPhoneOS", info.get("LSRequiresIPhoneOS"), True)
expect("ITSAppUsesNonExemptEncryption", info.get("ITSAppUsesNonExemptEncryption"), False)
expect("UISupportedInterfaceOrientations", info.get("UISupportedInterfaceOrientations"),
       ["UIInterfaceOrientationPortrait", "UIInterfaceOrientationPortraitUpsideDown"])
expect("UISupportedInterfaceOrientations~ipad", sorted(info.get("UISupportedInterfaceOrientations~ipad", [])),
       sorted(["UIInterfaceOrientationPortrait", "UIInterfaceOrientationPortraitUpsideDown",
               "UIInterfaceOrientationLandscapeLeft", "UIInterfaceOrientationLandscapeRight"]))
schemes = [s for t in info.get("CFBundleURLTypes", []) for s in t.get("CFBundleURLSchemes", [])]
expect("CFBundleURLSchemes", schemes, ["inventory", "com.wystudio.inventory", "thuis"])
expect("NSAppTransportSecurity", info.get("NSAppTransportSecurity"), {"NSAllowsArbitraryLoads": False})
expect("UILaunchScreen", info.get("UILaunchScreen"), {})
expect("UIApplicationSceneManifest", info.get("UIApplicationSceneManifest"), {"UIApplicationSupportsMultipleScenes": False})
USAGE = {
    "en": {
        "NSCameraUsageDescription": "Thuis uses the camera so you can photograph items and return labels, and scan QR labels.",
        "NSPhotoLibraryUsageDescription": "Thuis can use a photo from your library: a picture of an item or a return label.",
    },
    "nl": {
        "NSCameraUsageDescription": "Thuis gebruikt de camera zodat je items en retourlabels kunt fotograferen en QR-labels kunt scannen.",
        "NSPhotoLibraryUsageDescription": "Thuis kan een foto uit je bibliotheek gebruiken: een foto van een item of een retourlabel.",
    },
}
for key, text in USAGE["en"].items():
    expect(key, info.get(key), text)

# What people read: InfoPlist.xcstrings compiled into each language's InfoPlist.strings.
for lang, texts in USAGE.items():
    path = os.path.join(app, f"{lang}.lproj", "InfoPlist.strings")
    if not os.path.exists(path):
        bad(f"{lang}.lproj/InfoPlist.strings missing")
        continue
    with open(path, "rb") as f:
        strings = plistlib.load(f)
    expect(f"{lang}.lproj CFBundleDisplayName", strings.get("CFBundleDisplayName"), "Thuis")
    expect(f"{lang}.lproj CFBundleName", strings.get("CFBundleName"), "Thuis")
    for key, text in texts.items():
        expect(f"{lang}.lproj {key}", strings.get(key), text)
    old = [k for k, v in strings.items() if isinstance(v, str) and "Voorraad" in v]
    (bad if old else ok)(f"{lang}.lproj/InfoPlist.strings never says Voorraad {old if old else ''}".strip())
old = [p for p, v in walk(info) if isinstance(v, str) and "Voorraad" in v]
(bad if old else ok)(f"Info.plist never says Voorraad {old if old else ''}".strip())

# "Open in Thuis" for a return label (label editor's import, release.md "Document types").
want_docs = {"com.adobe.pdf", "public.png", "public.jpeg", "public.heic"}
docs = info.get("CFBundleDocumentTypes", [])
got_docs = {t for d in docs for t in d.get("LSItemContentTypes", [])}
expect("CFBundleDocumentTypes content types", sorted(got_docs), sorted(want_docs))
for d in docs:
    name = d.get("CFBundleTypeName", "?")
    (ok if d.get("LSHandlerRank") == "Alternate" else bad)(f"document type {name}: LSHandlerRank {d.get('LSHandlerRank')!r}")
    (ok if d.get("CFBundleTypeRole") == "Viewer" else bad)(f"document type {name}: CFBundleTypeRole {d.get('CFBundleTypeRole')!r}")
expect("LSSupportsOpeningDocumentsInPlace", info.get("LSSupportsOpeningDocumentsInPlace"), False)
expect("UIApplicationShortcutItems", info.get("UIApplicationShortcutItems"), [{
    "UIApplicationShortcutItemType": "com.wystudio.inventory.quickSnap",
    "UIApplicationShortcutItemTitle": "Quick Snap",
    "UIApplicationShortcutItemIconSymbolName": "camera",
}])
for absent in ["UIBackgroundModes", "UIFileSharingEnabled",
               "UIDesignRequiresCompatibility", "UIRequiresFullScreen", "NSMicrophoneUsageDescription",
               "NSFaceIDUsageDescription", "NSLocalNetworkUsageDescription", "NSUserActivityTypes",
               "UILaunchStoryboardName", "NSPhotoLibraryAddUsageDescription", "NSBonjourServices",
               "UIUserInterfaceStyle", "CFBundleSignature", "LSMinimumSystemVersion"]:
    (bad if absent in info else ok)(f"{absent} absent")

# The Vercel recognition, the Worker backup and the household server are retired in build 19:
# their configuration goes with the clients that read it (inventory, migration.md). Only the
# names are printed, never a value.
retired = sorted(k for k in info if k.startswith("INV"))
(bad if retired else ok)(f"no retired INV* configuration keys {retired if retired else ''}".strip())
expect("THUISOrigin", info.get("THUISOrigin"), "https://thuis.wystudio.be")

icons = info.get("CFBundleIcons", {}).get("CFBundlePrimaryIcon", {})
expect("CFBundleIcons.CFBundlePrimaryIcon.CFBundleIconName", icons.get("CFBundleIconName"), "AppIcon")
expect("NSAccentColorName", info.get("NSAccentColorName"), "AccentColor")

# The asset catalog: AppIcon (one 1024 universal source, no alpha) and AccentColor (light and dark).
car = os.path.join(app, "Assets.car")
if not os.path.exists(car):
    bad("Assets.car missing")
else:
    out = subprocess.run(["xcrun", "--sdk", "iphoneos", "assetutil", "--info", car], capture_output=True, text=True)
    try:
        assets = json.loads(out.stdout)
    except json.JSONDecodeError:
        assets = []
        bad("assetutil --info did not return JSON")
    names = {a.get("Name") for a in assets if isinstance(a, dict)}
    for name in ["AppIcon", "AccentColor", "Tape", "TapeInk", "SearchMark", "PipRing"]:
        (ok if name in names else bad)(f"Assets.car has {name}")
    accents = [a for a in assets if isinstance(a, dict) and a.get("Name") == "AccentColor"]
    appearances = sorted({a.get("Appearance", "any") for a in accents})
    (ok if len(accents) >= 2 else bad)(f"AccentColor appearances: {appearances}")
    opaque = [a for a in assets if isinstance(a, dict) and a.get("Name") == "AppIcon" and a.get("Opaque") is True]
    (ok if opaque else bad)(f"AppIcon renditions marked opaque: {len(opaque)}")

# The data types the household's data holds (release.md, "Privacy manifest"): linked, never for
# tracking, app functionality only.
APP_DATA_TYPES = [
    "NSPrivacyCollectedDataTypePhotosorVideos",
    "NSPrivacyCollectedDataTypeOtherUserContent",
    "NSPrivacyCollectedDataTypeUserID",
    "NSPrivacyCollectedDataTypeDeviceID",
    "NSPrivacyCollectedDataTypeName",
    "NSPrivacyCollectedDataTypePurchaseHistory",
    "NSPrivacyCollectedDataTypePhysicalAddress",
]

# The privacy manifest at the bundle root, plus any shipped by the packages' resource bundles.
manifest_path = os.path.join(app, "PrivacyInfo.xcprivacy")
if not os.path.exists(manifest_path):
    bad("PrivacyInfo.xcprivacy is not in the app bundle")
else:
    lint = subprocess.run(["plutil", "-lint", manifest_path], capture_output=True, text=True)
    (ok if lint.returncode == 0 else bad)(f"plutil -lint PrivacyInfo.xcprivacy: {lint.stdout.strip() or lint.stderr.strip()}")
    with open(manifest_path, "rb") as f:
        manifest = plistlib.load(f)
    expect("NSPrivacyTracking", manifest.get("NSPrivacyTracking"), False)
    expect("NSPrivacyTrackingDomains", manifest.get("NSPrivacyTrackingDomains"), [])
    apis = {e["NSPrivacyAccessedAPIType"]: e["NSPrivacyAccessedAPITypeReasons"] for e in manifest.get("NSPrivacyAccessedAPITypes", [])}
    expect("NSPrivacyAccessedAPITypes", apis, {
        "NSPrivacyAccessedAPICategoryUserDefaults": ["CA92.1"],
        "NSPrivacyAccessedAPICategoryDiskSpace": ["E174.1"],
        "NSPrivacyAccessedAPICategoryFileTimestamp": ["C617.1"],
    })
    collected = sorted(e["NSPrivacyCollectedDataType"] for e in manifest.get("NSPrivacyCollectedDataTypes", []))
    expect("NSPrivacyCollectedDataTypes", collected, sorted(APP_DATA_TYPES))
    for e in manifest.get("NSPrivacyCollectedDataTypes", []):
        name = e["NSPrivacyCollectedDataType"]
        (ok if e.get("NSPrivacyCollectedDataTypeTracking") is False else bad)(f"{name}: not used for tracking")
        (ok if e.get("NSPrivacyCollectedDataTypePurposes") == ["NSPrivacyCollectedDataTypePurposeAppFunctionality"] else bad)(
            f"{name}: purpose {e.get('NSPrivacyCollectedDataTypePurposes')}")
for root, dirs, files in os.walk(app):
    for name in files:
        if name == "PrivacyInfo.xcprivacy" and root != app:
            print(f"note  dependency manifest: {os.path.relpath(os.path.join(root, name), app)}")

# The share extension: exactly one, ThuisShare (release.md, "Extensions").
plugins = os.path.join(app, "PlugIns")
found = sorted(os.listdir(plugins)) if os.path.isdir(plugins) else []
expect("extensions", found, ["ThuisShare.appex"])
appex = os.path.join(plugins, "ThuisShare.appex")
if os.path.isdir(appex):
    with open(os.path.join(appex, "Info.plist"), "rb") as f:
        xinfo = plistlib.load(f)
    expect("ThuisShare CFBundleIdentifier", xinfo.get("CFBundleIdentifier"), "com.wystudio.inventory.share")
    expect("ThuisShare NSExtensionPointIdentifier", xinfo.get("NSExtension", {}).get("NSExtensionPointIdentifier"), "com.apple.share-services")
    expect("ThuisShare CFBundleShortVersionString", xinfo.get("CFBundleShortVersionString"), info.get("CFBundleShortVersionString"))
    expect("ThuisShare CFBundleVersion", xinfo.get("CFBundleVersion"), info.get("CFBundleVersion"))
    expect("ThuisShare CFBundleLocalizations", xinfo.get("CFBundleLocalizations"), ["en", "nl"])
    expect("ThuisShare CFBundleDisplayName", xinfo.get("CFBundleDisplayName"), "Thuis")
    expect("ThuisShare MinimumOSVersion", xinfo.get("MinimumOSVersion"), "26.0")
    ats = xinfo.get("NSAppTransportSecurity")
    (ok if ats in (None, {"NSAllowsArbitraryLoads": False}) else bad)(f"ThuisShare NSAppTransportSecurity = {ats!r} (no local networking)")
    unsubstituted = [p for p, v in walk(xinfo) if isinstance(v, str) and "$(" in v]
    (bad if unsubstituted else ok)(f"ThuisShare: no unsubstituted $(…) values {unsubstituted if unsubstituted else ''}".strip())
    xmanifest = os.path.join(appex, "PrivacyInfo.xcprivacy")
    if os.path.exists(xmanifest):
        lint = subprocess.run(["plutil", "-lint", xmanifest], capture_output=True, text=True)
        (ok if lint.returncode == 0 else bad)(f"plutil -lint ThuisShare PrivacyInfo.xcprivacy: {lint.stdout.strip() or lint.stderr.strip()}")
        with open(xmanifest, "rb") as f:
            xm = plistlib.load(f)
        expect("ThuisShare NSPrivacyTracking", xm.get("NSPrivacyTracking"), False)
        xtypes = sorted(e["NSPrivacyCollectedDataType"] for e in xm.get("NSPrivacyCollectedDataTypes", []))
        # What a shared label is and carries: no device or user id of its own (it sends the
        # app's session).
        expect("ThuisShare NSPrivacyCollectedDataTypes", xtypes, sorted([
            "NSPrivacyCollectedDataTypePhotosorVideos", "NSPrivacyCollectedDataTypeOtherUserContent",
            "NSPrivacyCollectedDataTypeName", "NSPrivacyCollectedDataTypePurchaseHistory",
            "NSPrivacyCollectedDataTypePhysicalAddress",
        ]))
    else:
        bad("PrivacyInfo.xcprivacy is not in ThuisShare.appex")

# Demo fixtures are Debug-only app resources (EXCLUDED_SOURCE_FILE_NAMES in project.yml).
fixtures = []
for root, dirs, files in os.walk(app):
    for name in files:
        rel = os.path.relpath(os.path.join(root, name), app)
        if "/Demo/Fixtures/" in f"/{rel}" or name.startswith(("core-", "inventory-demo", "returns-demo")) and name.endswith(".json"):
            fixtures.append(rel)
(bad if fixtures else ok)(f"no demo fixtures in the bundle {fixtures[:5] if fixtures else ''}".strip())

# Bundle contents: nothing a release must not carry.
for root, dirs, files in os.walk(app):
    for name in dirs + files:
        rel = os.path.relpath(os.path.join(root, name), app)
        if name.endswith((".xctest", ".swiftmodule", ".swiftinterface")) or name in ("embedded.mobileprovision.debug",) or "Preview" in name and name.endswith(".dylib") or name.endswith(".debug.dylib"):
            bad(f"unexpected in the bundle: {rel}")
sys.exit(1 if failed else 0)
PY

echo "== Binaries (the app and ThuisShare)"
# DEBUG-only code and its strings: the demo (ShellDemo and the area hooks, Thuis's demo transport
# and responders), the Thuis dev launch and its launch arguments, the legacy-shell launch the old
# UI tests use, the galleries, the launch arguments they read, preview hosts, stand-in cameras and
# scanners, the UI-test identifier and the debug telemetry sink's prefix. Each is a type name (in
# Swift metadata) or a literal.
MARKERS=(ShellDemo HomeDemo AddDemo CaptureDemo ItemDemo LabelsDemo PlacesDemo DemoRepositories DemoGate
  DebugGallery ComponentsGallery MediaGallery FoundationGallery ComponentsFixtures ShellPreviewHost
  CaptureStandIn StandInQrScanner AppContainerPreviewData PreviewRegistry
  demoRoute demoTab demoSeed demoArea demoState demoToast demoOpen demoOnboarding
  galleryPage galleryAnchor galleryState debug-home-reselections '[telemetry]' '[telemetry:error]'
  'Cordless drill' 'Tool chest' c0ffee00c0ffee00c0ffee00c0ffee00 0123456789abcdef0123456789abcdef
  thuisDevSession ThuisDevLaunch thuisOrigin thuisTab thuisShow DemoTransport DemoResponder
  DemoDefaults legacyShell LegacyShellLaunch 'Sam Peeters' 'Holiday cabin')
check_binary() {
  local name="$1" bin="$2"
  [ -f "$bin" ] || { bad "$name: no binary at $bin"; return; }
  local archs minos found named
  archs="$(lipo -archs "$bin")"
  [ "$archs" = "arm64" ] && ok "$name architectures: $archs" || bad "$name architectures: $archs (want arm64 only)"
  minos="$(otool -l "$bin" | awk '/LC_BUILD_VERSION/{f=1} f&&/minos/{print $2; exit}')"
  [ "$minos" = "26.0" ] && ok "$name LC_BUILD_VERSION minos $minos" || bad "$name minos $minos (want 26.0)"
  if otool -L "$bin" | grep -qiE "XCTest|libXCTestSwiftSupport|Testing.framework|debug\.dylib|__preview"; then
    bad "$name links a test or preview library: $(otool -L "$bin" | grep -iE 'XCTest|Testing|debug\.dylib|__preview' | tr -s ' ' | head -3)"
  else
    ok "$name links no test or preview library"
  fi
  strings -a "$bin" >"$DERIVED/release-strings-$name.txt"
  found=0
  for marker in "${MARKERS[@]}"; do
    if grep -qF -- "$marker" "$DERIVED/release-strings-$name.txt"; then
      bad "$name binary contains '$marker'"
      found=$((found + 1))
    fi
  done
  [ "$found" -eq 0 ] && ok "$name binary holds none of the DEBUG-only markers"
  # The same by naming convention, so a demo, gallery, preview host, stand-in or test double added
  # after this list was written is caught too: Swift keeps every type's name in its metadata.
  # Allowed: the camera preview layer (CameraPreview, CameraPreviewLayerView, CameraPreviewUIView).
  named="$(grep -oE '[A-Z][A-Za-z0-9]*(Demo|Gallery|StandIn|Fixtures?|PreviewHost|PreviewData|PreviewRecord|PreviewRoute|PreviewBody|PreviewRegistry|Stub|Fake|Mock)[A-Za-z0-9]*' "$DERIVED/release-strings-$name.txt" \
    | grep -vE '^(CameraPreview[A-Za-z]*)$' | sort -u | head -20 || true)"
  if [ -n "$named" ]; then
    bad "$name binary holds DEBUG-looking type names: $(printf '%s' "$named" | tr '\n' ' ')"
  else
    ok "$name binary holds no type named like a demo, gallery, preview host, stand-in or test double"
  fi
}
check_binary Inventory "$APP/Inventory"
check_binary ThuisShare "$APP/PlugIns/ThuisShare.appex/ThuisShare"
[ ! -e "$APP/Inventory.debug.dylib" ] && [ ! -e "$APP/__preview.dylib" ] && ok "no debug dylib or preview stub in the bundle" || bad "debug dylib or preview stub in the bundle"

echo
if [ "$failures" -eq 0 ]; then
  echo "[release] all checks passed"
else
  echo "[release] $failures check(s) failed"
  exit 1
fi
