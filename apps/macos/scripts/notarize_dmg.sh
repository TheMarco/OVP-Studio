#!/usr/bin/env bash
# Apple Developer ID hardened-runtime code signing & notarization for OVP Studio.app + DMG.
# Required environment variables:
#   APPLE_SIGNING_IDENTITY  e.g. "Developer ID Application: Your Name (TEAMID)"
#   NOTARY_KEYCHAIN_PROFILE Keychain profile created via `xcrun notarytool store-credentials`
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MACOS_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${OVP_DIST_DIR:-${MACOS_DIR}/dist}"
APP_BUNDLE="${DIST_DIR}/OVP Studio.app"
VERSION="${OVP_VERSION:-0.10.0}"
ARCH="$(uname -m)"
DMG_PATH="${DIST_DIR}/OVP-Studio-${VERSION}-${ARCH}.dmg"

if [[ -z "${APPLE_SIGNING_IDENTITY:-}" ]]; then
    echo "ERROR: Set APPLE_SIGNING_IDENTITY (e.g. 'Developer ID Application: ... (TEAMID)')." >&2
    exit 1
fi
if [[ -z "${NOTARY_KEYCHAIN_PROFILE:-}" ]]; then
    echo "ERROR: Set NOTARY_KEYCHAIN_PROFILE (configured via 'xcrun notarytool store-credentials')." >&2
    exit 1
fi
if [[ ! -d "${APP_BUNDLE}" ]]; then
    echo "ERROR: ${APP_BUNDLE} not found. Run apps/macos/scripts/build_app.sh first." >&2
    exit 1
fi

# Save the ID before waiting so an interrupted submission can be checked
# without another upload. An unsuccessful result must never reach stapling.
notarize() {
    local artifact="$1" kind="$2" response submission result status
    response="$DIST_DIR/notary-$kind-submission.json"
    result="$DIST_DIR/notary-$kind-result.json"
    xcrun notarytool submit "$artifact" --keychain-profile "$NOTARY_KEYCHAIN_PROFILE" \
        --no-progress --output-format json > "$response"
    submission="$(plutil -extract id raw "$response")"
    echo "Apple $kind submission $submission"
    xcrun notarytool wait "$submission" --keychain-profile "$NOTARY_KEYCHAIN_PROFILE" \
        --no-progress --output-format json > "$result"
    status="$(plutil -extract status raw "$result")"
    echo "Apple $kind result: $status"
    if [[ "$status" != "Accepted" ]]; then
        xcrun notarytool log "$submission" --keychain-profile "$NOTARY_KEYCHAIN_PROFILE" \
            "$DIST_DIR/notary-$kind-log.json"
        return 1
    fi
}

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
echo "==> [1/6] Signing bundled libraries, helpers and OVP Studio.app..."
find "${APP_BUNDLE}/Contents/Frameworks" -type f -name "*.dylib" -print0 | while IFS= read -r -d '' lib; do
    codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${lib}"
done
for helper in ovp ovp-check ovp-mcp ovp-help-model ffmpeg ffprobe; do
    if [[ -f "${APP_BUNDLE}/Contents/MacOS/${helper}" ]]; then
        codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${APP_BUNDLE}/Contents/MacOS/${helper}"
    fi
done
python3 "${MACOS_DIR}/../../scripts/generate_inventory.py" --bundle "${APP_BUNDLE}"
codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" --entitlements "${SCRIPT_DIR}/studio.entitlements" "${APP_BUNDLE}"
codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"

echo "==> [2/6] Submitting the signed app and attaching its ticket..."
ditto -c -k --keepParent "$APP_BUNDLE" "$WORK/OVP-Studio.zip"
notarize "$WORK/OVP-Studio.zip" app
xcrun stapler staple "$APP_BUNDLE"
xcrun stapler validate "$APP_BUNDLE"
spctl --assess --type execute -vv "$APP_BUNDLE"

echo "==> [3/6] Rebuilding compressed DMG from the stapled app..."
"${SCRIPT_DIR}/package_dmg.sh" --skip-build

echo "==> [4/6] Signing DMG..."
codesign --force --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${DMG_PATH}"
codesign --verify --verbose=2 "${DMG_PATH}"

echo "==> [5/6] Submitting DMG to Apple notarization service..."
notarize "$DMG_PATH" dmg

echo "==> [6/6] Stapling the disk image and verifying Gatekeeper assessment..."
xcrun stapler staple "${DMG_PATH}"
xcrun stapler validate "${DMG_PATH}"
spctl --assess --type open --context context:primary-signature -v "${DMG_PATH}"

echo "==> SUCCESS: Notarized & stapled ${DMG_PATH}"
