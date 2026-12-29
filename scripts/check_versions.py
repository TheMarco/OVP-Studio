"""Check that the current Studio app version agrees across metadata and packing scripts.

Compares the workspace release version against the desktop app manifests and the
filenames and labels baked into the Linux, Windows and website packing scripts.
Schema versions, dependency pins and historical release URLs are out of scope and
are never read here.
"""
import json
import re
import runpy
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    failures = []

    def check(label, found, where):
        print(f"{label}: {found} ({where})")
        if found != want:
            failures.append(f"{label} reports {found!r}, expected {want!r} ({where})")

    want = re.search(r'(?m)^version = "([\d.]+)"', (ROOT / "Cargo.toml").read_text())
    if not want:
        print("Cargo.toml: no top-level version", file=sys.stderr)
        return 1
    want = want[1]
    print(f"canonical: {want} (Cargo.toml)")

    package = json.loads((ROOT / "apps/desktop/package.json").read_text())
    check("desktop package.json", package["version"], "apps/desktop/package.json")
    tauri = json.loads((ROOT / "apps/desktop/src-tauri/tauri.conf.json").read_text())
    check("tauri.conf.json", tauri["version"], "apps/desktop/src-tauri/tauri.conf.json")

    mac = (ROOT / "apps/macos/scripts/build_app.sh").read_text()
    short_version = re.search(r"CFBundleShortVersionString</key>\s*<string>([^<]+)", mac)
    check("Mac bundle", short_version[1] if short_version else None, "apps/macos/scripts/build_app.sh")
    lock = json.loads((ROOT / "apps/desktop/package-lock.json").read_text())
    check("desktop lock", lock["packages"][""]["version"], "apps/desktop/package-lock.json")

    linux = (ROOT / "scripts/package_linux.sh").read_text()
    control = re.search(r'(?m)^Version: ([\d.]+)-\d+', linux)
    deb = re.search(r'ovp-studio_([\d.]+)-[^"\'\s]*\.deb', linux)
    if not control or not deb:
        failures.append("scripts/package_linux.sh carries no Version or .deb filename")
    else:
        check("linux control Version", control[1].split("-")[0], "scripts/package_linux.sh")
        check("linux .deb filename", deb[1], "scripts/package_linux.sh")

    windows = (ROOT / "scripts/package_windows.sh").read_text()
    win = re.search(r'OVP-Studio-([\d.]+)-windows-x64\.zip', windows)
    if not win:
        failures.append("scripts/package_windows.sh carries no OVP-Studio zip name")
    else:
        check("windows zip name", win[1], "scripts/package_windows.sh")

    build = (ROOT / "website/build.py").read_text()
    fallback = re.search(r'ovp-studio_([\d.]+)-\d+_[A-Za-z0-9_.+-]+\.deb', build)
    check("website .deb fallback", fallback[1] if fallback else None, "website/build.py")
    # Each card describes its own installer. Released builds can differ by platform.
    version_label = runpy.run_path(str(ROOT / "website/build.py"))["package_version"]
    for filename in (deb, win):
        if filename:
            check("website package label", version_label(filename[0]).removeprefix(" · "), "website/build.py")
    if version_label("https://example.org/releases/download/v1.2.3/OVP.dmg") != " · 1.2.3":
        failures.append("website/build.py should use the linked release tag for its installer label")

    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    print(f"All release versions agree on {want}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
