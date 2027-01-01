#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MACOS_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${OVP_DIST_DIR:-${MACOS_DIR}/dist}"
APP_BUNDLE="${DIST_DIR}/OVP Studio.app"
VERSION="${OVP_VERSION:-0.10.0}"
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
cat > "${STAGE_DIR}/Quick Start.txt" <<EOF
OVP Studio ${VERSION} · Quick start

1. Drag "OVP Studio.app" into the Applications folder.
2. Choose New Project, Open Project or Open Demo. Use Project Settings to change
   the canvas or frame rate. Open Cuts to try an alternate edit.
   In Finder, open an .ovp project or choose Open With → OVP Studio on a movie,
   recording or image. If no project is active, choose where to create one.
   Choose Help → OVP Studio Help for the offline manual.
3. Try Motion with the Afterglow sample or import your own footage and music.
   Select a music clip and choose Fit music to length to preview the joins.
   Mark In and Out for a background preview. Use Dynamic loudness on a voice clip.
   Choose Help → OVP Studio Help → What’s new in ${VERSION} for the other tools.
   To bring in a Premiere Pro cut, use File → Timeline Interchange and relink media.
4. Use Connect Agent, then restart your agent after upgrading. Type requests in
   the agent's chat. Trusted lets it prepare an alternate cut. Choose Autonomous
   to work together on Original. Pause or cancel a task above the viewer.
   To undo its mix without losing a trim, preview the change in History.
   To change an existing permission, choose Revoke and reconnect.
5. Linked AAF uses local Python 3.9+. New vision analysis needs optional setup.
   The manual explains how to install it. Saved motion edits play without the models.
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
