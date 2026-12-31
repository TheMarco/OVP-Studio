"""Read-only comparison of Studio's public GitHub preview and Pages site."""
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import subprocess
from urllib.request import urlopen
from zipfile import ZipFile, BadZipFile

import help_runtime

REPO = "TheMarco/OVP-Studio"
BASE = "https://themarco.github.io/OVP-Studio"
DELIVERABLES = ("assets/MCP-GUIDE.md", "assets/Afterglow.zip", "assets/north-atlantic.zip",
                "files/OVP-Developer-Kit-v5.zip", "files/OVP-Shader-SDK.zip", "files/Studio-Help.zip")


def release(version):
    # The GitHub "latest" endpoint skips Studio's prereleases.
    data = json.loads(subprocess.check_output(
        ["gh", "api", f"repos/{REPO}/releases/tags/v{version}"]))
    if data["draft"] or data["tag_name"] != f"v{version}" or not (data["body"] or "").strip():
        raise SystemExit(f"v{version} needs a published release with release notes.")
    assets = {item["name"]: item for item in data["assets"] if item["state"] == "uploaded" and item["size"]}
    installers = {"mac": f"OVP-Studio-{version}-arm64.dmg",
                  "windows": f"OVP-Studio-{version}-windows-x64.zip",
                  "linux": f"ovp-studio_{version}-1_amd64.deb"}
    expected = {*installers.values(), help_runtime.SOURCE_NAME, f"OVP-Studio-{version}-source.tar.gz", "SHA256SUMS",
                *(Path(path).name for path in DELIVERABLES)}
    if missing := expected - assets.keys():
        raise SystemExit("Missing release assets: " + ", ".join(sorted(missing)))
    source = assets[help_runtime.SOURCE_NAME]
    if source.get("digest") != "sha256:" + help_runtime.RUNTIME["sha256"]:
        raise SystemExit("Missing or incorrect llama.cpp source archive digest")
    options = ["--repository", REPO, "--base", BASE]
    for platform, name in installers.items():
        options.extend([f"--{platform}-url", assets[name]["browser_download_url"]])
    return assets, options


def matches(name, local, remote):
    if local == remote:
        return True
    if not name.endswith(".zip"):
        return False
    # Pages and release hosts can use different compression libraries.
    try:
        with ZipFile(BytesIO(local)) as a, ZipFile(BytesIO(remote)) as b:
            return (sorted(a.namelist()) == sorted(b.namelist())
                    and all(a.read(n) == b.read(n) for n in a.namelist()))
    except BadZipFile:
        return False


def get(url):
    try:
        with urlopen(url, timeout=25) as response:
            return response.read()
    except OSError as error:
        raise SystemExit(f"Cannot read {url}: {error}") from None


def verify(root, assets, version):
    site = root / "website/dist"
    stale = []
    # A subsequent website correction can make main look current even when
    # the source shipped at the tag contains outdated documentation.
    for name in ("README.md", "ROADMAP.md", "THIRD_PARTY_NOTICES.md", "licenses/README.md",
                 f"licenses/releases/{version}/README.md", "OVP-Developer-Kit-v5/README.md",
                 "OVP-Developer-Kit-v5/MCP-GUIDE.md", "OVP-Developer-Kit-v5/Studio-Help.html"):
        for ref in ("main", f"v{version}"):
            if (root / name).read_bytes() != get(f"https://raw.githubusercontent.com/{REPO}/{ref}/{name}"):
                stale.append(f"GitHub {ref}/{name}")
    for name in ("index.html", "manual/index.html", "format/index.html", "spec/index.html",
                 "llms.txt", "manual-search.js", "styles.css", "app.js", *DELIVERABLES):
        source = (site / name).read_bytes()
        if not matches(name, source, get(f"{BASE}/{name}")):
            stale.append(f"Pages {name}")
        if name in DELIVERABLES:
            asset = assets[Path(name).name]
            if asset.get("digest") != "sha256:" + sha256(source).hexdigest():
                if not matches(name, source, get(asset["browser_download_url"])):
                    stale.append(f"GitHub release {asset['name']}")
    if stale:
        raise SystemExit("Published files differ from this checkout:\n  " + "\n  ".join(stale))
    print("Documentation on main, the tag, the release and all four live pages matches this checkout.")
