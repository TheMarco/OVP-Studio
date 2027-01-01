"""Verify notices in an installed Debian package or extracted Windows ZIP."""
import argparse
import json
from pathlib import Path
import re

import check_editor_payload

from windows_sources import (BASE, CODECS, LICENSES, LOADER, LOADER_SHA256,
                             LOADER_NOTICE_SHA256, ROOT, file_hash)


def verify(root, platform):
    # The Debian verification runs against a real /usr/share/doc directory.
    # The complete staging tree is scanned before dpkg-deb builds the archive.
    check_editor_payload.verify(root)
    for name in ("Studio-Help.html", "MCP-GUIDE.md"):
        if file_hash(root / name) != file_hash(ROOT / "OVP-Developer-Kit-v5" / name):
            raise ValueError(f"Stale packaged guide: {name}")
    for name in ("LICENSE", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md", "SPDX-INVENTORY.json"):
        if file_hash(root / name) != file_hash(ROOT / name):
            raise ValueError(f"Stale packaged file: {name}")
    for name in ("Manrope-LICENSE.txt", "pyaaf2-LICENSE", "NpmNotices.txt"):
        if not (root / name).read_bytes().strip():
            raise ValueError(f"Empty packaged notice: {name}")
    text = (root / "CargoNotices.txt").read_text(encoding="utf-8", errors="replace")
    sections = re.split(r"(?m)^--- (\S+ \S+) \| [^\n]* ---$", text)
    bodies = dict(zip(sections[1::2], sections[2::2]))
    packages = json.loads((root / "SPDX-INVENTORY.json").read_bytes())["packages"]
    for pkg in packages:
        if pkg["downloadLocation"].startswith("https://crates.io/"):
            key = f"{pkg['name']} {pkg['versionInfo']}"
            if pkg["downloadLocation"] not in bodies.get(key, ""):
                raise ValueError(f"Missing source reference in Cargo notices: {key}")
    for key, extra in json.loads((LICENSES / "cargo/supplements.json").read_bytes()).items():
        label = f"[{extra['notice']}]"
        if label not in bodies.get(key, "") or f"Supplemental text {label}" not in text:
            raise ValueError(f"Missing supplemental notice: {key}")
    if platform == "windows":
        verify_windows(root)


def verify_windows(root):
    if file_hash(root / "WebView2Loader.txt") != LOADER_NOTICE_SHA256:
        raise ValueError("Missing or stale WebView2 license")
    if file_hash(root / "RuntimeNotices.txt") != file_hash(LICENSES / "windows/RuntimeNotices.txt"):
        raise ValueError("Stale Windows runtime notices")
    records = json.loads((root / "RuntimeFiles.json").read_bytes())
    names = {p.name for p in root.iterdir() if p.suffix.lower() == ".dll"}
    names.update(["ffmpeg.exe", "ffprobe.exe"])
    if {r["file"] for r in records} != names or len(records) != len(names) or LOADER not in names:
        raise ValueError("Runtime inventory does not match packaged files")
    sources = (root / "Runtime-sources.txt").read_text(encoding="utf-8").split("\n\n")[1:]
    indexed = {record.splitlines()[0]: record.splitlines() for record in sources if record.strip()}
    for r in records:
        if file_hash(root / r["file"]) != r["sha256"]:
            raise ValueError(f"Packaged binary has changed: {r['file']}")
        if r["file"] == LOADER:
            if r["sha256"] != LOADER_SHA256:
                raise ValueError("Unreviewed WebView2 loader")
            continue
        entry = indexed[f"{r['package']} {r['version']}"]
        url = f"{BASE}{r['base']}-{r['version'].split(':')[-1]}.src.tar.zst"
        if r["source"] != url or url not in entry or "Signature " + url + ".sig" not in entry:
            raise ValueError(f"Invalid source record: {r['file']}")
        if r["base"] in CODECS and not any(re.fullmatch(r"SHA256 [0-9a-f]{64}", s) for s in entry):
            raise ValueError(f"Missing codec archive digest: {r['base']}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=["linux", "windows"])
    parser.add_argument("root", type=Path)
    args = parser.parse_args()
    verify(args.root, args.platform)
    print(f"Verified {args.platform} package notices.")
