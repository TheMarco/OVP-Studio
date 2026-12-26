#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MACOS_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${OVP_DIST_DIR:-${MACOS_DIR}/dist}"
APP_BUNDLE="${DIST_DIR}/OVP Studio.app"
VERSION="${OVP_VERSION:-0.1.1}"
ARCH="$(uname -m)"
DMG_PATH="${DIST_DIR}/OVP-Studio-${VERSION}-${ARCH}.dmg"

if [[ "${1:-}" != "--skip-build" ]]; then
    "${SCRIPT_DIR}/build_app.sh"
fi

echo "==> [1/3] Verifying OVP Studio.app bundle integrity..."
codesign --verify --deep --strict "${APP_BUNDLE}"
if otool -L "${APP_BUNDLE}/Contents/MacOS/OVPStudio" | grep -q "/target/release/"; then
    echo "ERROR: Found non-relocatable target/release dylib path in OVPStudio binary!"
    otool -L "${APP_BUNDLE}/Contents/MacOS/OVPStudio"
    exit 1
fi
echo "    Signature OK & @rpath/libovp_engine.dylib verified relocatable."

echo "==> [2/3] Staging DMG payload..."
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

ditto "${APP_BUNDLE}" "${STAGE_DIR}/OVP Studio.app"
ln -s /Applications "${STAGE_DIR}/Applications"
cat > "${STAGE_DIR}/Quick Start.txt" << 'EOF'
OVP Studio 0.1.1 (macOS Native SwiftUI + Apple Metal — Self-Contained Bundle)

1. Drag "OVP Studio.app" into the Applications folder.
2. Self-contained: bundles libovp_engine.dylib, ovp CLI, ovp-mcp server, and FFmpeg
   tools and runtime libraries.
3. Launch OVP Studio — it boots straight into an HD 1280x720 Metal demo timeline with
   zero-copy VideoToolbox playback, 48 kHz CoreAudio meters, 3-way linear color grading +
   GPU video scopes, CoreText vector titles, ProRes proxies, OCIO/Suite handoff pipeline,
   OTIO/FCPXML/EDL export, linked AAF interchange, and local MCP review.
4. Linked AAF uses a local Python 3.9+ interpreter. The pyaaf2 module is included.
EOF

rm -f "${DMG_PATH}"
echo "==> [3/3] Creating compressed UDZO disk image ${DMG_PATH}..."
hdiutil create \
    -volname "OVP Studio ${VERSION}" \
    -srcfolder "${STAGE_DIR}" \
    -ov \
    -format UDZO \
    -imagekey zlib-level=9 \
    "${DMG_PATH}"

hdiutil verify "${DMG_PATH}"
ls -lh "${DMG_PATH}"
echo "==> SUCCESS: ${DMG_PATH}"
