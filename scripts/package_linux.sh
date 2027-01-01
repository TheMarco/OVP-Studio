#!/usr/bin/env bash
# Native Debian package. Supply an already built target directory to package an instrumented build.
set -euo pipefail
cd "$(dirname "$0")/.."
arch="$(dpkg --print-architecture)"
bin_dir="${1:-target/release}"
if [[ $# -eq 0 ]]; then
    (cd apps/desktop && npm ci && npm run build)
    cargo build --release --locked -p ovp-desktop -p ovp-cli -p ovp-mcp
fi
out="$PWD/apps/desktop/dist-packages"
mkdir -p "$out"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
root="$stage/root"
doc="$root/usr/share/doc/ovp-studio"
mkdir -p "$stage/debian" "$root/DEBIAN" "$root/usr/bin" "$doc" "$root/usr/share/applications" "$root/usr/share/icons/hicolor/128x128/apps"
for program in ovp ovp-mcp ovp-desktop; do
    install -s -m 755 "$bin_dir/$program" "$root/usr/bin/"
    if ldd "$root/usr/bin/$program" | grep -F 'not found'; then exit 1; fi
done
python3 scripts/help_runtime.py --install "$root/usr/bin" "$doc"
strip "$root/usr/bin/ovp-help-model"
install -m 644 apps/desktop/src-tauri/icons/128x128.png "$root/usr/share/icons/hicolor/128x128/apps/ovp-studio.png"
python3 scripts/npm_notices.py "$doc/NpmNotices.txt"
python3 scripts/generate_inventory.py --notices "$doc/CargoNotices.txt"
install -m 644 LICENSE LICENSE-APACHE THIRD_PARTY_NOTICES.md SPDX-INVENTORY.json crates/ovp-io/vendor/pyaaf2-LICENSE website/assets/fonts/Manrope-LICENSE.txt "$doc/"
install -m 644 OVP-Developer-Kit-v5/{Studio-Help.html,MCP-GUIDE.md} "$doc/"
cat > "$doc/copyright" <<'COPYRIGHT'
OVP Studio
Copyright Marco van Hylckama Vlieg and contributors
License: GPL-3.0-or-later
The license text is available at /usr/share/common-licenses/GPL-3.
See THIRD_PARTY_NOTICES.md and pyaaf2-LICENSE for component notices.
COPYRIGHT
cat > "$root/usr/share/applications/ovp-studio.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=OVP Studio
Exec=ovp-desktop
Icon=ovp-studio
Terminal=false
Categories=AudioVideo;Video;AudioVideoEditing;
DESKTOP
cat > "$stage/debian/control" <<'CONTROL'
Source: ovp-studio
Section: video
Priority: optional
Maintainer: OVP Studio <TheMarco@users.noreply.github.com>

Package: ovp-studio
Architecture: any
Description: OVP Studio video editor
CONTROL
deps="$(cd "$stage" && dpkg-shlibdeps -O root/usr/bin/* | sed -n 's/^shlibs:Depends=//p')"
test -n "$deps"
cat > "$root/DEBIAN/control" <<CONTROL
Package: ovp-studio
Version: 0.10.0-1
Architecture: $arch
Section: video
Priority: optional
Maintainer: OVP Studio <TheMarco@users.noreply.github.com>
Depends: $deps, curl, ffmpeg, python3 (>= 3.9), bubblewrap, xdg-utils, gstreamer1.0-plugins-good, gstreamer1.0-pulseaudio
Recommends: libvulkan1, vulkan-icd
Description: OVP Studio video editor
 Local OVP timeline editor, command line interface and stdio MCP adapter.
CONTROL
dpkg-deb --root-owner-group --build "$root" "$out/ovp-studio_0.10.0-1_${arch}.deb"
