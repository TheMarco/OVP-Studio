#!/usr/bin/env bash
# Apple Developer ID hardened-runtime code signing & notarization for OVP Studio.app + DMG.
# Required environment variables:
#   APPLE_SIGNING_IDENTITY  e.g. "Developer ID Application: Your Name (TEAMID)"
#   NOTARY_KEYCHAIN_PROFILE Keychain profile created via `xcrun notarytool store-credentials`
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MACOS_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${MACOS_DIR}/dist"
APP_BUNDLE="${DIST_DIR}/OVP Studio.app"
VERSION="${OVP_VERSION:-0.1.0}"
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

echo "==> [1/5] Signing bundled Frameworks, helpers, and OVP Studio.app with Hardened Runtime..."
find "${APP_BUNDLE}/Contents/Frameworks" -type f -name "*.dylib" -print0 | while IFS= read -r -d '' lib; do
    codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${lib}"
done
for helper in ovp ovp-mcp ffmpeg ffprobe; do
    if [[ -f "${APP_BUNDLE}/Contents/MacOS/${helper}" ]]; then
        codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${APP_BUNDLE}/Contents/MacOS/${helper}"
    fi
done
python3 "${MACOS_DIR}/../../scripts/generate_inventory.py" --bundle "${APP_BUNDLE}"
codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${APP_BUNDLE}"
codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"

echo "==> [2/5] Rebuilding compressed DMG from Developer ID signed app..."
"${SCRIPT_DIR}/package_dmg.sh" --skip-build

echo "==> [3/5] Signing DMG..."
codesign --force --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${DMG_PATH}"
codesign --verify --verbose=2 "${DMG_PATH}"

echo "==> [4/5] Submitting DMG to Apple notarization service..."
xcrun notarytool submit "${DMG_PATH}" \
    --keychain-profile "${NOTARY_KEYCHAIN_PROFILE}" \
    --wait

echo "==> [5/5] Stapling notarization ticket and verifying Gatekeeper assessment..."
xcrun stapler staple "${DMG_PATH}"
xcrun stapler validate "${DMG_PATH}"
spctl --assess --type open --context context:primary-signature -v "${DMG_PATH}"

echo "==> SUCCESS: Notarized & stapled ${DMG_PATH}"
