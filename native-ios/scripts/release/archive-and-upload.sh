#!/usr/bin/env bash
# Archives the Release app and uploads it to App Store Connect (TestFlight, app 6795274058), signed
# automatically in team 4BQ3BX3UHK with the App Store Connect API key on the Mac
# (docs/RELEASE.md, "Archive and upload").
#
#   scripts/release/archive-and-upload.sh              from this Linux checkout: takes a Mac build
#                                                      slot, syncs this checkout to
#                                                      its folder on the Mac (scripts/mac.sh) and runs
#                                                      the archive and upload there
#   scripts/release/archive-and-upload.sh --preflight  only the checks (API key files, version);
#                                                      archives nothing, uploads nothing
#   scripts/release/archive-and-upload.sh --archive-only  archive and check it, but do not upload
#
# On the Mac it runs xcodegen, an unsigned `xcodebuild archive` (Release, generic/platform=iOS),
# signs the archived bundles ad hoc with their entitlements files (codesign, no keychain identity),
# signs a local copy with cloud signing through the API key and checks it, then
# `xcodebuild -exportArchive` with scripts/release/ExportOptions.plist (app-store-connect, upload,
# symbols), which signs the same way. The API key comes from ~/.appstoreconnect/beclean.env (ASC_KEY_ID, ASC_ISSUER_ID) and
# ~/.appstoreconnect/private_keys/AuthKey_<id>.p8 on the Mac.
#
# Build 19 (Thuis) ships no app keys (docs/thuis/release.md): nothing is read from
# Config/Secrets.xcconfig any more. No API key id or issuer id is ever printed, and this script
# never turns on tracing (set -x).
set -euo pipefail
set +x

NATIVE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MODE="upload"
ON_MAC=0
# How the archived bundles are signed before the export (docs/thuis/release.md, "Signing"):
# `adhoc` (the default) signs them ad hoc with their entitlements files, so the export keeps the
# keychain groups; `unsigned` is the build 18 way (the export then takes the entitlements from the
# profiles and the keychain groups are lost; kept only to repeat the signing check).
ARCHIVE_SIGNING="adhoc"
while [ $# -gt 0 ]; do
  case "$1" in
    --preflight) MODE="preflight" ;;
    --archive-only) MODE="archive" ;;
    --on-mac) ON_MAC=1 ;;
    --archive-signing) ARCHIVE_SIGNING="${2:-}"; shift ;;
    *) echo "usage: $0 [--preflight | --archive-only] [--archive-signing adhoc|unsigned]" >&2; exit 2 ;;
  esac
  shift
done
case "$ARCHIVE_SIGNING" in adhoc|unsigned) ;; *) echo "--archive-signing must be adhoc or unsigned" >&2; exit 2 ;; esac

fail() { echo "[release] $*" >&2; exit 1; }

if [ "$ON_MAC" -eq 0 ] && [ "$(uname -s)" != "Darwin" ]; then
  if [ "$MODE" != "preflight" ]; then
    # The same build slots as scripts/mac.sh (held on fd 9 until this script exits).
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
  fi
  flag=""
  case "$MODE" in preflight) flag="--preflight" ;; archive) flag="--archive-only" ;; esac
  # mac.sh shell syncs native-ios to this checkout's folder.
  exec "$NATIVE_DIR/scripts/mac.sh" shell "bash scripts/release/archive-and-upload.sh --on-mac $flag --archive-signing $ARCHIVE_SIGNING"
fi

# ---------------------------------------------------------------------------------------------
# On the Mac.
# ---------------------------------------------------------------------------------------------
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
cd "$NATIVE_DIR"

ASC_DIR="$HOME/.appstoreconnect"
[ -f "$ASC_DIR/beclean.env" ] || fail "$ASC_DIR/beclean.env is missing on the Mac"
# Read into this shell only (not exported to child processes beyond what the file itself exports);
# the values reach xcodebuild only through the flags below, and nothing is echoed.
# shellcheck disable=SC1091
. "$ASC_DIR/beclean.env" >/dev/null 2>&1
set +x
if [ -z "${ASC_KEY_ID:-}" ]; then
  # Fall back to the one key file's name (AuthKey_<id>.p8).
  keys=("$ASC_DIR"/private_keys/AuthKey_*.p8)
  [ "${#keys[@]}" -eq 1 ] && [ -f "${keys[0]}" ] || fail "ASC_KEY_ID is not set by beclean.env and there is not exactly one AuthKey_*.p8"
  ASC_KEY_ID="$(basename "${keys[0]}" .p8)"
  ASC_KEY_ID="${ASC_KEY_ID#AuthKey_}"
fi
[ -n "${ASC_ISSUER_ID:-}" ] || fail "ASC_ISSUER_ID is not set by $ASC_DIR/beclean.env"
ASC_KEY_PATH="${ASC_KEY_PATH:-$ASC_DIR/private_keys/AuthKey_$ASC_KEY_ID.p8}"
[ -f "$ASC_KEY_PATH" ] || fail "the App Store Connect API key file named by ASC_KEY_ID is missing in $ASC_DIR/private_keys"
echo "[release] App Store Connect API key: found (id and issuer not shown)"
AUTH=(-allowProvisioningUpdates -authenticationKeyPath "$ASC_KEY_PATH" -authenticationKeyID "$ASC_KEY_ID" -authenticationKeyIssuerID "$ASC_ISSUER_ID")

command -v xcodegen >/dev/null || fail "xcodegen is not installed on the Mac"
xcodegen generate --quiet
settings="$(xcodebuild -project Inventory.xcodeproj -target Inventory -configuration Release -showBuildSettings 2>/dev/null)"
MARKETING="$(printf '%s\n' "$settings" | awk -F' = ' '/^ *MARKETING_VERSION =/{print $2; exit}')"
BUILD="$(printf '%s\n' "$settings" | awk -F' = ' '/^ *CURRENT_PROJECT_VERSION =/{print $2; exit}')"
version="$MARKETING ($BUILD)"
export MARKETING BUILD
# App Store Connect refuses a build number it has seen: Voorraad went up to 0.2.0 (18), Thuis
# 0.3.0 was build 19, and the plain returns (cache migration returns.3) ship from build 20.
[[ "$BUILD" =~ ^[0-9]+$ ]] && [ "$BUILD" -ge 20 ] || fail "CURRENT_PROJECT_VERSION '$BUILD' must be above build 19"
echo "[release] version $version, bundle com.wystudio.inventory, team 4BQ3BX3UHK"
if [ "$MODE" = "preflight" ]; then
  echo "[release] preflight passed; nothing archived or uploaded"
  exit 0
fi

WORK="$(cd .. && pwd)/release"
STAMP="$(date +%Y%m%d-%H%M%S)"
ARCHIVE="$WORK/Inventory-$STAMP.xcarchive"
EXPORT="$WORK/export-$STAMP"
LOGS="$NATIVE_DIR/.build-logs"
mkdir -p "$WORK" "$LOGS"

# Over SSH the Mac's login keychain is locked, so codesign can't reach a local signing key
# (errSecInternalComponent), and xcodebuild refuses ad hoc signing for the device SDK ("Ad Hoc
# code signing is not allowed with SDK iOS"): the archive is built unsigned. An unsigned archive
# carries no entitlements, though, and the export then takes them from the provisioning profiles,
# which drops the keychain groups (the build 19 signing check, docs/thuis/release.md "Signing").
# So the archived bundles are then signed ad hoc with codesign itself (no keychain identity is
# needed), nested code first, each with its entitlements file; the export below re-signs them with
# the team's cloud-managed Apple Distribution certificate through the API key and keeps those
# entitlements.
echo "[release] archiving to $ARCHIVE (log: $LOGS/release-archive.log)"
status=0
xcodebuild -project Inventory.xcodeproj -scheme Inventory -configuration Release \
  -destination 'generic/platform=iOS' -archivePath "$ARCHIVE" \
  -derivedDataPath "$WORK/DerivedData" CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO \
  archive >"$LOGS/release-archive.log" 2>&1 || status=$?
if [ "$status" -ne 0 ]; then
  grep -E "error:|\*\* ARCHIVE" "$LOGS/release-archive.log" | head -40 >&2 || true
  fail "xcodebuild archive failed with exit $status"
fi
if [ "$ARCHIVE_SIGNING" = "adhoc" ]; then
  PRODUCT="$ARCHIVE/Products/Applications/Inventory.app"
  [ -d "$PRODUCT/PlugIns/ThuisShare.appex" ] || fail "the archive has no PlugIns/ThuisShare.appex"
  adhoc() { codesign --force --sign - --timestamp=none --generate-entitlement-der "$@" >>"$LOGS/release-archive.log" 2>&1; }
  # Nested code first (frameworks and dylibs anywhere in the bundle, without entitlements).
  while IFS= read -r nested; do
    adhoc "$nested" || fail "ad hoc signing $nested failed"
  done < <(find "$PRODUCT" \( -name '*.framework' -o -name '*.dylib' \) -prune -print | sort -r)
  adhoc --entitlements ShareExtension/ThuisShare.entitlements "$PRODUCT/PlugIns/ThuisShare.appex" \
    || fail "ad hoc signing ThuisShare.appex failed"
  adhoc --entitlements App/Resources/Inventory.entitlements "$PRODUCT" || fail "ad hoc signing Inventory.app failed"
  echo "[release] archived bundles signed ad hoc with their entitlements files"
fi
echo "[release] ** ARCHIVE SUCCEEDED **"

# Sign a local copy exactly as the upload will (same options, destination export) and check it:
# the version, the name, and the entitlements the session depends on (docs/thuis/release.md,
# "Signing"): the app's own keychain group first (the default group of every build 18 item), then
# the shared group the share extension reads the session from; the extension with the shared
# group only; the application identifiers of both; nothing else.
echo "[release] signing a local copy to check it (log: $LOGS/release-export-check.log)"
sed 's|<string>upload</string>|<string>export</string>|' "$NATIVE_DIR/scripts/release/ExportOptions.plist" >"$WORK/ExportOptions-check.plist"
status=0
xcodebuild -exportArchive -archivePath "$ARCHIVE" -exportOptionsPlist "$WORK/ExportOptions-check.plist" \
  -exportPath "$EXPORT-check" "${AUTH[@]}" >"$LOGS/release-export-check.log" 2>&1 || status=$?
if [ "$status" -ne 0 ]; then
  grep -E "error:|Error|\*\* EXPORT" "$LOGS/release-export-check.log" | grep -v DVTDeveloperAccountManager | head -40 >&2 || true
  fail "signing the local copy failed with exit $status"
fi
rm -rf "$EXPORT-check/unzipped" && mkdir -p "$EXPORT-check/unzipped"
# The .ipa is named after CFBundleName (Thuis), not after the target: take the one there is.
IPA="$(find "$EXPORT-check" -maxdepth 1 -name '*.ipa' | head -1)"
[ -n "$IPA" ] || fail "the export wrote no .ipa into $EXPORT-check"
(cd "$EXPORT-check/unzipped" && unzip -q "$IPA")
APP="$EXPORT-check/unzipped/Payload/Inventory.app"
/usr/bin/python3 - "$APP" <<'PY' || fail "the signed app failed its checks"
import plistlib, subprocess, sys, os
app = sys.argv[1]
APP_ID = "4BQ3BX3UHK.com.wystudio.inventory"
SHARE_ID = "4BQ3BX3UHK.com.wystudio.inventory.share"
SHARED_GROUP = "4BQ3BX3UHK.com.wystudio.thuis.shared"
bad = 0

def check(ok, text):
    global bad
    print(("ok    " if ok else "FAIL  ") + text)
    bad += not ok

def entitlements(path, name):
    # `--entitlements - --xml`: the `:-` form is deprecated (macOS 15 warns that it will stop working).
    out = subprocess.run(["codesign", "-d", "--entitlements", "-", "--xml", path], capture_output=True)
    try:
        ents = plistlib.loads(out.stdout) if out.stdout.strip() else None
    except Exception:
        ents = None
    if not isinstance(ents, dict):
        check(False, f"could not read the entitlements of {name} (codesign exit {out.returncode})")
        return {}
    # Printed whole: entitlements are not secret, and this is the evidence of the signing check
    # (docs/thuis/release.md, "Signing").
    print(f"      {name} entitlements: " + ", ".join(f"{k}={v}" for k, v in sorted(ents.items())))
    return ents

def no_extras(ents, name):
    for key in ("com.apple.developer.default-data-protection", "com.apple.security.application-groups",
                "aps-environment", "com.apple.developer.associated-domains"):
        check(key not in ents, f"{name}: no {key} entitlement")

info = plistlib.load(open(os.path.join(app, "Info.plist"), "rb"))
version = (info.get("CFBundleShortVersionString"), info.get("CFBundleVersion"))
want = (os.environ["MARKETING"], os.environ["BUILD"])
check(version == want, f"version {version[0]} ({version[1]})")
check(info.get("CFBundleDisplayName") == "Thuis", f"CFBundleDisplayName {info.get('CFBundleDisplayName')}")
for key in ("INVRecognitionKey", "INVSyncKey", "INVRecognitionURL", "INVSyncURL", "INVHouseholdOrigin"):
    check(key not in info, f"no {key} in the Info.plist (build 19 ships no app keys)")

# The app: its own group FIRST (the default group of every build 18 item), then the shared one.
ents = entitlements(app, "Inventory.app")
check(ents.get("application-identifier") == APP_ID, f"application-identifier {ents.get('application-identifier')}")
groups = ents.get("keychain-access-groups")
check(groups == [APP_ID, SHARED_GROUP], f"keychain-access-groups {groups} (want [{APP_ID}, {SHARED_GROUP}])")
no_extras(ents, "Inventory.app")

# Exactly one extension: ThuisShare, with the shared group only.
plugins = os.path.join(app, "PlugIns")
found = sorted(os.listdir(plugins)) if os.path.isdir(plugins) else []
check(found == ["ThuisShare.appex"], f"extensions {found}")
appex = os.path.join(plugins, "ThuisShare.appex")
if os.path.isdir(appex):
    xinfo = plistlib.load(open(os.path.join(appex, "Info.plist"), "rb"))
    xversion = (xinfo.get("CFBundleShortVersionString"), xinfo.get("CFBundleVersion"))
    check(xversion == want, f"ThuisShare version {xversion[0]} ({xversion[1]})")
    check(xinfo.get("CFBundleIdentifier") == "com.wystudio.inventory.share", f"ThuisShare bundle id {xinfo.get('CFBundleIdentifier')}")
    xents = entitlements(appex, "ThuisShare.appex")
    check(xents.get("application-identifier") == SHARE_ID, f"ThuisShare application-identifier {xents.get('application-identifier')}")
    xgroups = xents.get("keychain-access-groups")
    check(xgroups == [SHARED_GROUP], f"ThuisShare keychain-access-groups {xgroups} (want [{SHARED_GROUP}])")
    no_extras(xents, "ThuisShare.appex")
    check(os.path.isfile(os.path.join(appex, "PrivacyInfo.xcprivacy")), "ThuisShare carries PrivacyInfo.xcprivacy")
sys.exit(1 if bad else 0)
PY
if [ "$MODE" = "archive" ]; then
  echo "[release] --archive-only: not uploading. Archive: $ARCHIVE, signed copy: $IPA"
  exit 0
fi

echo "[release] exporting and uploading to App Store Connect (log: $LOGS/release-export.log)"
status=0
xcodebuild -exportArchive -archivePath "$ARCHIVE" \
  -exportOptionsPlist "$NATIVE_DIR/scripts/release/ExportOptions.plist" \
  -exportPath "$EXPORT" "${AUTH[@]}" >"$LOGS/release-export.log" 2>&1 || status=$?
if [ "$status" -ne 0 ]; then
  grep -E "error:|Error|\*\* EXPORT" "$LOGS/release-export.log" | grep -v DVTDeveloperAccountManager | head -40 >&2 || true
  fail "xcodebuild -exportArchive failed with exit $status"
fi
grep -E "Upload succeeded|Uploaded|\*\* EXPORT SUCCEEDED \*\*" "$LOGS/release-export.log" | head -5 || true
echo "[release] uploaded $version; it appears in TestFlight once App Store Connect has processed it"
