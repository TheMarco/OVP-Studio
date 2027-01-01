#!/usr/bin/env bash
# Run in the MSYS2 UCRT64 shell after building the frontend with npm.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "${MSYSTEM:-}" == UCRT64 ]] || { echo "Use a native MSYS2 UCRT64 shell" >&2; exit 1; }
test -f apps/desktop/dist/index.html
pkg-config --exists libavformat libavcodec libavutil libswscale libswresample 'OpenColorIO >= 2.1'
cargo build --release --locked -p ovp-desktop -p ovp-cli -p ovp-mcp
out="$PWD/apps/desktop/dist-packages"
mkdir -p "$out"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root="$stage/OVP Studio"
mkdir -p "$root/Notices"
cp target/release/{ovp,ovp-mcp,ovp-desktop}.exe "$root/"
cp "$MSYSTEM_PREFIX"/bin/{ffmpeg,ffprobe}.exe "$root/"
python scripts/help_runtime.py --install "$root" "$root"
python scripts/npm_notices.py "$root/NpmNotices.txt"
python scripts/generate_inventory.py --notices "$root/CargoNotices.txt"
cp LICENSE LICENSE-APACHE SPDX-INVENTORY.json THIRD_PARTY_NOTICES.md crates/ovp-io/vendor/pyaaf2-LICENSE website/assets/fonts/Manrope-LICENSE.txt "$root/"
cp OVP-Developer-Kit-v5/{Studio-Help.html,MCP-GUIDE.md} "$root/"
# Resolve the complete runtime graph without copying arbitrary DLLs from PATH.
queue=("$root"/*.exe)
declare -A seen=()
while (( ${#queue[@]} )); do
    file=${queue[0]}
    queue=("${queue[@]:1}")
    objdump -p "$file" > "$stage/imports.txt"
    while read -r dll; do
        [[ -n "$dll" && -z "${seen[${dll,,}]:-}" ]] || continue
        seen["${dll,,}"]=1
        # Tauri's GNU build installs its architecture-matched WebView2
        # loader alongside the executable, outside MSYS2's bin directory.
        if [[ "${dll,,}" == webview2loader.dll ]]; then
            path="target/release/WebView2Loader.dll"
        else
            path="$MSYSTEM_PREFIX/bin/$dll"
        fi
        if [[ -f "$path" ]]; then
            cp "$path" "$root/"
            queue+=("$root/$dll")
        elif [[ "${dll,,}" != api-ms-* && "${dll,,}" != ext-ms-* && ! -f "/c/Windows/System32/$dll" ]]; then
            echo "Missing dependency of $file: $dll" >&2
            exit 1
        fi
    done < <(awk '/DLL Name:/{print $3}' "$stage/imports.txt" | tr -d '\r')
done
test -s "$root/WebView2Loader.dll"
# Keep the full MSYS2 component notices with the offline runtime.
cp -R "$MSYSTEM_PREFIX/share/licenses/." "$root/Notices/"
pacman -Q > "$root/BuildPackages.txt"
"$root/ffmpeg.exe" -version > "$root/FFmpeg-build.txt"
# Preserve the association between each file and its installed package.
# The SDK loader is a separate redistribution, checked by windows_sources.py.
for binary in "$root"/*.dll "$root"/ff*.exe; do
    name="$(basename "$binary")"
    [[ "$name" != WebView2Loader.dll ]] || continue
    owner="$(pacman -Qoq "$MSYSTEM_PREFIX/bin/$name")"
    version="$(pacman -Q "$owner")"
    printf '%s\t%s\n' "$name" "$version"
done > "$stage/owners.txt"
python scripts/windows_sources.py --owners "$stage/owners.txt" \
    --db /var/lib/pacman/local --root "$root"
# Remove the build toolchain from executable search paths for the installation test.
cp -R OVP-Developer-Kit-v4/fixture "$stage/edit"
(
    cd "$stage"
    export PATH="$root:/c/Windows/System32:/c/Windows"
    ovp.exe --help
    ovp-mcp.exe --help
    ovp.exe render export edit --out cut.mov
    frames=$(ffprobe.exe -v error -count_frames -select_streams v:0 -show_entries stream=nb_read_frames -of csv=p=0 cut.mov)
    [[ "${frames%$'\r'}" == 144 ]]
)
(cd "$stage" && zip -q -r studio.zip "OVP Studio")
mv "$stage/studio.zip" "$out/OVP-Studio-0.10.0-windows-x64.zip"
