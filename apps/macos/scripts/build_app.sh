#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MACOS_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${MACOS_DIR}/../.." && pwd)"
DIST_DIR="${OVP_DIST_DIR:-${MACOS_DIR}/dist}"
APP_BUNDLE="${DIST_DIR}/OVP Studio.app"
BUNDLE_FFMPEG="${OVP_BUNDLE_FFMPEG:-1}"

echo "==> [1/5] Building Rust C ABI Engine (libovp_engine.dylib) + Bundled ovp-mcp & ovp CLI..."
(cd "${REPO_ROOT}" && cargo build --release --locked -p ovp-sdk -p ovp-ffi -p ovp-mcp -p ovp-cli)

echo "==> [2/5] Building Native macOS SwiftUI + Metal App (OVPStudio)..."
(cd "${MACOS_DIR}" && swift build -c release)
SWIFT_BIN_DIR="$(cd "${MACOS_DIR}" && swift build -c release --show-bin-path)"

echo "==> [3/5] Packaging self-contained OVP Studio.app..."
rm -rf "${APP_BUNDLE}"
mkdir -p "${APP_BUNDLE}/Contents/MacOS"
mkdir -p "${APP_BUNDLE}/Contents/Frameworks"
mkdir -p "${APP_BUNDLE}/Contents/Resources"

cp "${SWIFT_BIN_DIR}/OVPStudio" "${APP_BUNDLE}/Contents/MacOS/OVPStudio"
cp "${REPO_ROOT}/target/release/ovp-check" "${APP_BUNDLE}/Contents/MacOS/ovp-check"
cp "${REPO_ROOT}/target/release/ovp-mcp" "${APP_BUNDLE}/Contents/MacOS/ovp-mcp"
cp "${REPO_ROOT}/target/release/ovp" "${APP_BUNDLE}/Contents/MacOS/ovp"
cp "${REPO_ROOT}/target/release/libovp_engine.dylib" "${APP_BUNDLE}/Contents/Frameworks/libovp_engine.dylib"

cp "${REPO_ROOT}/LICENSE" "${REPO_ROOT}/LICENSE-APACHE" "${REPO_ROOT}/apps/StudioCredits.json" "${APP_BUNDLE}/Contents/Resources/"
cp "${REPO_ROOT}/website/assets/fonts/Manrope-LICENSE.txt" "${APP_BUNDLE}/Contents/Resources/"
cp "${REPO_ROOT}/licenses/FreeType.txt" "${APP_BUNDLE}/Contents/Resources/"
cp "${REPO_ROOT}/OVP-Developer-Kit-v5/"{Studio-Help.html,MCP-GUIDE.md} "${APP_BUNDLE}/Contents/Resources/"
cp "${REPO_ROOT}/crates/ovp-io/vendor/pyaaf2-LICENSE" "${APP_BUNDLE}/Contents/Resources/"
# Bundle SPDX inventory & third-party notices for clean-machine distribution (SHIP-001)
[ -f "${REPO_ROOT}/THIRD_PARTY_NOTICES.md" ] && cp "${REPO_ROOT}/THIRD_PARTY_NOTICES.md" "${APP_BUNDLE}/Contents/Resources/"
[ -f "${REPO_ROOT}/SPDX-INVENTORY.json" ] && cp "${REPO_ROOT}/SPDX-INVENTORY.json" "${APP_BUNDLE}/Contents/Resources/"

# Rewrite main binary dylib reference & rpaths
OLD_DYLIB_REF="$(otool -L "${APP_BUNDLE}/Contents/MacOS/OVPStudio" | awk '/libovp_engine\.dylib/{print $1; exit}')"
install_name_tool -id "@rpath/libovp_engine.dylib" "${APP_BUNDLE}/Contents/Frameworks/libovp_engine.dylib"
if [ -n "${OLD_DYLIB_REF}" ] && [ "${OLD_DYLIB_REF}" != "@rpath/libovp_engine.dylib" ]; then
    install_name_tool -change "${OLD_DYLIB_REF}" "@rpath/libovp_engine.dylib" "${APP_BUNDLE}/Contents/MacOS/OVPStudio"
fi

for BIN in "${APP_BUNDLE}/Contents/MacOS/OVPStudio" "${APP_BUNDLE}/Contents/MacOS/ovp-mcp" "${APP_BUNDLE}/Contents/MacOS/ovp"; do
    install_name_tool -delete_rpath "${REPO_ROOT}/target/release" "${BIN}" 2>/dev/null || true
    install_name_tool -add_rpath "@executable_path/../Frameworks" "${BIN}" 2>/dev/null || true
    install_name_tool -delete_rpath "/opt/homebrew/lib" "${BIN}" 2>/dev/null || true
done
install_name_tool -add_rpath "@loader_path" "${APP_BUNDLE}/Contents/Frameworks/libovp_engine.dylib" 2>/dev/null || true

# [4/5] Recursively vendor non-system FFmpeg & transitive Homebrew dylibs into Contents/Frameworks
# so OVP Studio.app runs on clean Apple Silicon Macs with ZERO Homebrew installation required!
if [ "${BUNDLE_FFMPEG}" = "1" ]; then
    echo "==> [4/5] Bundling non-system FFmpeg & codec dylibs into Contents/Frameworks..."
    python3 - "${APP_BUNDLE}" << 'PYBUNDLE'
import json, os, re, shutil, subprocess, sys
from pathlib import Path

app = sys.argv[1]
fw_dir = os.path.join(app, "Contents", "Frameworks")
macos_dir = os.path.join(app, "Contents", "MacOS")
resources = Path(app, "Contents", "Resources")
provenance = {}
# Allow exact, locally installed library files when Homebrew's active bottle
# targets a newer macOS than FFmpeg. Never change the user's Homebrew links.
overrides = {}
for value in filter(None, os.getenv("OVP_RUNTIME_LIBRARIES", "").split(os.pathsep)):
    source = Path(value)
    if (not source.is_absolute() or not source.is_file() or source.suffix != ".dylib"
            or source.name in overrides or source.is_symlink()
            or not any(parent.name == "Cellar" for parent in source.parents)):
        raise SystemExit(f"Expected a unique Homebrew library file for {source.name}.")
    overrides[source.name] = str(source)

def check_compatibility(binary, base, selected):
    def versions(filename):
        listing = subprocess.check_output(["otool", "-arch", "arm64", "-L", filename], text=True)
        for entry in listing.splitlines()[1:]:
            name, _, version = entry.strip().partition(" (compatibility version ")
            if os.path.basename(name) == base:
                parts = re.fullmatch(r"([\d.]+), current version ([\d.]+)\)", version)
                if parts:
                    return tuple(tuple(map(int, v.split("."))) for v in parts.groups())
        raise SystemExit(f"Cannot verify the compatibility of {base}.")
    if versions(binary)[0] > versions(selected)[1]:
        raise SystemExit(f"{base} is too old for {os.path.basename(binary)}.")

def record_origin(dst, source):
    # Only record package metadata. Never copy local receipt files or build paths.
    for base in Path(source).resolve().parents:
        if base.parent.parent.name != "Cellar":
            continue
        package = base.parent.name
        sbom = base / "sbom.spdx.json"
        records = json.loads(sbom.read_text())["packages"] if sbom.exists() else []
        info = next((p for p in records if p["name"] == package), {})
        record = dict(formula=package, version=info.get("versionInfo",base.name),
                      license=info.get("licenseConcluded") or "NOASSERTION", notices=[])
        for doc in sorted(base.iterdir()):
            if doc.is_symlink() or not doc.is_file() or not doc.name.upper().startswith(
                    ("COPYING", "LICENSE", "LICENCE", "NOTICE", "COPYRIGHT", "AUTHORS",
                     "LGPL-", "AGPL-", "GPL-", "MPL-", "APACHE-", "BSD-")):
                continue
            path = Path("Notices",package,base.name,doc.name)
            (resources / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(doc, resources / path)
            record["notices"].append(str(path))
        if package == "freetype":
            record["notices"].append("FreeType.txt")
        # Preserve the exact installed build recipe, including upstream
        # source URL, checksums, build flags and any inline patches.
        recipe = base / ".brew" / (package + ".rb")
        if recipe.is_file() and not recipe.is_symlink():
            relative = Path("Notices", package, base.name, recipe.name)
            (resources / relative).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(recipe, resources / relative)
            record["recipe"] = str(relative)
        provenance[os.path.basename(dst)] = record
        break

def otool_deps(path):
    out = subprocess.check_output(["otool", "-L", path], text=True)
    deps = []
    for line in out.splitlines()[1:]:
        dep = line.strip().split(" (compatibility version")[0]
        if not dep:
            continue
        if dep.startswith("/System/") or dep.startswith("/usr/lib/") or dep.startswith(("@executable_path/", "@loader_path/")):
            continue
        deps.append(dep)
    return deps

def resolve_real(dep):
    if os.path.exists(dep):
        return os.path.realpath(dep)
    return None

queue = [
    os.path.join(macos_dir, "OVPStudio"),
    os.path.join(macos_dir, "ovp-mcp"),
    os.path.join(macos_dir, "ovp"),
    os.path.join(fw_dir, "libovp_engine.dylib"),
]
for tool in ("ffmpeg", "ffprobe"):
    src = shutil.which(tool)
    if not src:
        raise SystemExit(f"{tool} is required for an offline bundle")
    dst = os.path.join(macos_dir, tool)
    shutil.copy2(src, dst)
    record_origin(dst, src)
    os.chmod(dst, 0o755)
    subprocess.run(["install_name_tool", "-add_rpath", "@executable_path/../Frameworks", dst], check=True)
    queue.append(dst)
origins = {}
seen = set()
copied = 0

while queue:
    cur = queue.pop(0)
    if cur in seen or not os.path.exists(cur):
        continue
    seen.add(cur)
    deps = otool_deps(cur)
    for dep in deps:
        base = os.path.basename(dep)
        dst = os.path.join(fw_dir, base)
        if base in overrides:
            check_compatibility(cur, base, overrides[base])
        if not os.path.exists(dst):
            source = dep
            if dep.startswith("@rpath/"):
                source = os.path.join(origins.get(cur, fw_dir), base)
            real = resolve_real(overrides.get(base, source))
            if not real:
                raise SystemExit("Missing library: "+dep)
            origins[dst] = os.path.dirname(real)
            shutil.copy2(real, dst)
            record_origin(dst, real)
            os.chmod(dst, 0o755)
            subprocess.run(["install_name_tool", "-id", f"@rpath/{base}", dst], check=True)
            subprocess.run(["install_name_tool", "-add_rpath", "@loader_path", dst], stderr=subprocess.DEVNULL)
            copied += 1
            queue.append(dst)
        if dep.startswith("@rpath/"):
            continue
        subprocess.run(["install_name_tool", "-change", dep, f"@rpath/{base}", cur], check=True, stderr=subprocess.DEVNULL)

for name in overrides:
    if os.path.join(fw_dir, name) not in origins:
        raise SystemExit(f"Unreferenced library override for {name}.")

# Retained absolute runpaths make a bundle depend on the build host.
def absolute_rpaths(binary):
    lines = subprocess.check_output(["otool", "-l", binary], text=True).splitlines()
    for i, line in enumerate(lines):
        if line.strip() == "cmd LC_RPATH":
            value = lines[i+2].strip().removeprefix("path ").rsplit(" (offset ", 1)[0]
            if value.startswith("/") and not value.startswith(("/System/Library/", "/usr/lib/")):
                yield value

for binary in sorted(seen):
    for path in set(absolute_rpaths(binary)):
        subprocess.run(["install_name_tool", "-delete_rpath", path, binary], check=True)
    if list(absolute_rpaths(binary)):
        raise SystemExit(f"Non-portable runpath remains in {binary}")

(resources / "NativeOrigins.json").write_text(json.dumps(provenance, sort_keys=True, indent=2)+"\n")
print(f"    Bundled {copied} standalone Homebrew/FFmpeg dylibs into Contents/Frameworks.")
PYBUNDLE
else
    echo "==> [4/5] Skipping FFmpeg dylib vendoring (OVP_BUNDLE_FFMPEG=0)..."
fi

# Use the supplied multi-resolution icon unchanged.
cp "${MACOS_DIR}/Resources/AppIcon.icns" "${APP_BUNDLE}/Contents/Resources/AppIcon.icns"
if [[ -n "${NEURAL_HUB_SDK:-}" ]]; then
    cp "$NEURAL_HUB_SDK/NeuralHubHelp.html" "${APP_BUNDLE}/Contents/Resources/"
fi

# Write macOS Info.plist
cat > "${APP_BUNDLE}/Contents/Info.plist" << 'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>OVP Studio</string>
    <key>CFBundleExecutable</key>
    <string>OVPStudio</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>NSMicrophoneUsageDescription</key>
    <string>OVP Studio uses the microphone when you record a voiceover for your timeline.</string>
    <key>CFBundleIdentifier</key>
    <string>org.ovp.studio.macos</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>OVP Studio</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.10.0</string>
    <key>CFBundleVersion</key>
    <string>16</string>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key><string>Open Video Project</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Owner</string>
            <key>LSTypeIsPackage</key><true/>
            <key>LSItemContentTypes</key>
            <array><string>org.ovp.studio.project</string></array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>OVP Shader</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Owner</string>
            <key>LSItemContentTypes</key>
            <array><string>org.ovp.studio.shader</string></array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Media</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array><string>public.audio</string><string>public.movie</string><string>public.video</string><string>public.image</string></array>
        </dict>
        <!-- Some codecs have no system type, or a third-party type outside the media hierarchy. -->
        <dict>
            <key>CFBundleTypeName</key><string>Additional Audio Formats</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key>
            <array>
                <string>flac</string><string>ogg</string><string>oga</string><string>opus</string><string>mka</string>
                <string>wma</string><string>ac3</string><string>eac3</string><string>dts</string><string>wv</string>
                <string>ape</string><string>mp2</string><string>mp3</string><string>m4a</string><string>aac</string>
                <string>aiff</string><string>aif</string><string>aifc</string><string>wav</string><string>wave</string>
                <string>caf</string><string>au</string><string>snd</string><string>amr</string><string>w64</string>
                <string>rf64</string><string>voc</string><string>mpga</string><string>mpc</string><string>spx</string>
                <string>alac</string><string>mp1</string><string>mpa</string><string>3ga</string><string>adts</string>
                <string>ra</string><string>m4b</string><string>wavpack</string><string>mp4a</string><string>tak</string>
                <string>tta</string><string>sd2</string><string>paf</string><string>iff</string><string>svx</string>
                <string>ircam</string><string>pvf</string><string>xi</string><string>htk</string><string>sds</string>
                <string>avr</string><string>wavex</string><string>wve</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Additional Movie Formats</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key>
            <array>
                <string>mkv</string><string>webm</string><string>avi</string><string>mov</string><string>mp4</string>
                <string>m4v</string><string>mpg</string><string>mpeg</string><string>mxf</string><string>m2ts</string>
                <string>mts</string><string>ts</string><string>ogv</string><string>flv</string><string>wmv</string>
                <string>3gp</string><string>3g2</string><string>mpg2</string><string>mpeg2</string><string>mpv</string>
                <string>m2v</string><string>m2t</string><string>vob</string><string>dv</string><string>hevc</string>
                <string>h264</string><string>h265</string><string>av1</string><string>vp9</string><string>y4m</string>
                <string>3gpp</string><string>asf</string><string>mpegts</string><string>mpeg4</string><string>mjpeg</string>
                <string>mjpg</string><string>m2p</string><string>ogm</string><string>rmvb</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Editing Timelines</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key>
            <array><string>aaf</string><string>otio</string><string>fcpxml</string><string>prproj</string></array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Timed Transcripts</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key>
            <array><string>srt</string><string>vtt</string></array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Color Profiles and Lookup Tables</string>
            <key>CFBundleTypeRole</key><string>Viewer</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key>
            <array><string>ocio</string><string>cube</string></array>
        </dict>
    </array>
    <key>UTExportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeIdentifier</key><string>org.ovp.studio.media-pool-item</string>
            <key>UTTypeDescription</key><string>Studio Media Pool item</string>
            <key>UTTypeConformsTo</key><array><string>public.data</string></array>
        </dict>
        <dict>
            <key>UTTypeIdentifier</key><string>org.ovp.studio.project</string>
            <key>UTTypeDescription</key><string>Open Video Project</string>
            <key>UTTypeConformsTo</key><array><string>com.apple.package</string><string>public.content</string></array>
            <key>UTTypeTagSpecification</key>
            <dict><key>public.filename-extension</key><array><string>ovp</string></array></dict>
        </dict>
        <dict>
            <key>UTTypeIdentifier</key><string>org.ovp.studio.shader</string>
            <key>UTTypeDescription</key><string>OVP Shader</string>
            <key>UTTypeConformsTo</key><array><string>public.json</string></array>
            <key>UTTypeTagSpecification</key>
            <dict><key>public.filename-extension</key><array><string>ovpshader</string></array></dict>
        </dict>
    </array>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.video</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSpeechRecognitionUsageDescription</key>
    <string>OVP Studio uses on-device Apple Speech recognition to align spoken words to 48 kHz sequence samples for transcript-based video editing.</string>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
    <key>NSRequiresAquaSystemAppearance</key>
    <false/>
</dict>
</plist>
EOF

# A consistent identity lets local previews reuse their own Keychain items
# after a rebuild. Release signing and notarization remain separate.
sign_args=(--force --sign "${OVP_PREVIEW_SIGNING_IDENTITY:--}")
if [[ -n "${OVP_PREVIEW_SIGNING_IDENTITY:-}" ]]; then
    sign_args+=(--options runtime --timestamp=none)
fi
echo "==> [5/5] Signing bundled frameworks & OVP Studio.app..."
for lib in "${APP_BUNDLE}/Contents/Frameworks/"*.dylib; do
    codesign "${sign_args[@]}" "${lib}"
done
for helper in ovp ovp-check ovp-mcp ffmpeg ffprobe; do
    if [ -f "${APP_BUNDLE}/Contents/MacOS/${helper}" ]; then
        codesign "${sign_args[@]}" "${APP_BUNDLE}/Contents/MacOS/${helper}"
    fi
done
if [ "${BUNDLE_FFMPEG}" = "1" ]; then
    python3 "${REPO_ROOT}/scripts/generate_inventory.py" --bundle "${APP_BUNDLE}"
    "${APP_BUNDLE}/Contents/MacOS/ffmpeg" -version > "${APP_BUNDLE}/Contents/Resources/FFmpeg-build.txt"
    for tool in ffmpeg ffprobe; do
        PATH=/usr/bin:/bin "${APP_BUNDLE}/Contents/MacOS/${tool}" -version >/dev/null
    done
fi
codesign "${sign_args[@]}" --entitlements "${SCRIPT_DIR}/studio.entitlements" "${APP_BUNDLE}"
codesign --verify --deep --strict "${APP_BUNDLE}"

echo "==> SUCCESS: ${APP_BUNDLE}"
