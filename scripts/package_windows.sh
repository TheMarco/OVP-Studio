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
ffpkg="$(pacman -Q mingw-w64-ucrt-x86_64-ffmpeg)"
ffversion="${ffpkg##* }"
ffversion="${ffversion#*:}"
ffversion="${ffversion%-*}"
{
    printf 'MSYS2 package %s\n' "$ffpkg"
    printf 'https://ffmpeg.org/releases/ffmpeg-%s.tar.xz\n' "$ffversion"
    printf 'https://packages.msys2.org/base/mingw-w64-ffmpeg\n'
    printf 'https://github.com/msys2/MINGW-packages/commits/master/mingw-w64-ffmpeg/\n'
} > "$root/FFmpeg-source.txt"
# Capture the exact package owners, versions and distribution build recipes.
{
    printf 'MSYS2 UCRT64 runtime source packages and build recipes\n'
    printf 'Use pkgver and pkgrel below to select the matching PKGBUILD revision.\n'
    printf 'Build with makepkg-mingw -sCLf in the matching package directory.\n'
    for binary in "$root"/*.dll "$root"/ff*.exe; do
        source="$MSYSTEM_PREFIX/bin/$(basename "$binary")"
        [[ -f "$source" ]] || continue
        pacman -Qoq "$source"
    done | sort -u | while read -r package; do
        base="$(echo "$package" | sed 's/^mingw-w64-ucrt-x86_64-/mingw-w64-/')"
        version="$(pacman -Q "$package" | cut -d' ' -f2)"
        printf '\n%s %s\n' "$package" "$version"
        printf 'https://packages.msys2.org/base/%s\n' "$base"
        printf 'https://github.com/msys2/MINGW-packages/commits/master/%s/\n' "$base"
    done
    printf '\nx264 upstream: https://code.videolan.org/videolan/x264\n'
    printf 'x265 upstream: https://bitbucket.org/multicoreware/x265_git/\n'
} > "$root/Runtime-sources.txt"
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
mv "$stage/studio.zip" "$out/OVP-Studio-0.2.0-windows-x64.zip"
