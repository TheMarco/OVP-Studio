"""Generate SPDX 2.3 for the locked workspace and optional macOS package."""
import argparse
import datetime
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
NONE = "NOASSERTION"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def cargo_notices(known):
    notices = bytearray()
    for (name, version), pkg in sorted(known.items()):
        if not (pkg.get("source") or "").startswith("registry+"):
            continue
        directory = Path(pkg["manifest_path"]).parent
        notices.extend(f"\n\n--- {name} {version} | {pkg['license'] or NONE} ---\n".encode())
        for doc in sorted(directory.iterdir()):
            if doc.is_symlink() or not doc.is_file() or not doc.name.upper().startswith(
                    ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT")):
                continue
            notices.extend(f"\n{doc.name}\n".encode() + doc.read_bytes() + b"\n")
    return notices


def write_notices(destination):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1"], cwd=ROOT))
    known = {(p["name"], p["version"]): p for p in metadata["packages"]}
    destination.write_bytes(cargo_notices(known))


def build(bundle=None, check=False):
    packages, edges = [], set()
    def add(kind, name, version, license=None, url=NONE, checksum=None, comment=None):
        key = f"{kind}:{name}:{version}:{checksum or ''}"
        ref = "SPDXRef-" + kind + "-" + digest(key.encode())[:24]
        record = dict(name=name, versionInfo=version, SPDXID=ref, downloadLocation=url,
                      licenseDeclared=re.sub(r"\s*/\s*", " OR ", license or NONE),
                      licenseConcluded=NONE, copyrightText=NONE, filesAnalyzed=False)
        if checksum:
            record["checksums"] = [dict(algorithm="SHA256", checksumValue=checksum)]
        if comment:
            record["comment"] = comment
        packages.append(record)
        return ref

    release = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    root = add("Studio", "ovp-studio", release, "GPL-3.0-or-later")
    edges.add(("SPDXRef-DOCUMENT", "DESCRIBES", root))
    locked = tomllib.loads((ROOT/"Cargo.lock").read_text())["package"]
    meta = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--all-features",
        "--format-version", "1"], cwd=ROOT))
    known = {(p["name"],p["version"]):p for p in meta["packages"]}
    missing = {(p["name"], p["version"]) for p in locked} - known.keys()
    if missing:
        raise SystemExit(f"Missing metadata for locked packages: {sorted(missing)}")
    if bundle:
        resources = bundle / "Contents/Resources"
        origins = json.loads((resources/"NativeOrigins.json").read_text())
        notices = cargo_notices(known)
        output = resources / "CargoNotices.txt"
        if check:
            if output.read_bytes() != notices:
                raise SystemExit("Stale Cargo notices in app")
            for record in origins.values():
                for notice in record["notices"]:
                    if not (resources/notice).is_file():
                        raise SystemExit(f"Missing notice {notice}")
        else:
            output.write_bytes(notices)
    refs = {}
    for item in locked:
        name, ver = item["name"], item["version"]
        p = known.get((name,ver), {})
        url = f"https://crates.io/api/v1/crates/{name}/{ver}/download" if item.get("checksum") else NONE
        if item.get("source", "").startswith("git+https://github.com/"):
            repository, _, commit = item["source"][4:].partition("#")
            url = f"{repository.partition('?')[0]}/tree/{commit}"
        ref = add("Cargo", name, ver, p.get("license"), url, item.get("checksum"),
                  "Cargo.lock entry. Build, test, optional and other platform dependencies are included.")
        if p:
            refs[p["id"]] = ref
            if name == "libsqlite3-sys":
                header = Path(p["manifest_path"]).parent/"sqlite3/sqlite3.h"
                version = re.search(r'#define SQLITE_VERSION\s+"([^"]+)"',header.read_text()).group(1)
                edges.add((ref,"CONTAINS",add("Native","sqlite",version,"blessing","https://sqlite.org/")))
        edges.add((root, "CONTAINS" if not item.get("source") else "OTHER", ref))
    for node in meta["resolve"]["nodes"]:
        for dep in node["dependencies"]:
            edges.add((refs[node["id"]], "DEPENDS_ON", refs[dep]))
    lock = json.loads((ROOT/"apps/desktop/package-lock.json").read_text())
    seen = set()
    for path, item in lock["packages"].items():
        if not path or item.get("dev"):
            continue
        name = item.get("name",path.split("node_modules/")[-1])
        key = (name,item["version"])
        if key not in seen:
            seen.add(key)
            edges.add((root,"DEPENDS_ON",add("Npm",*key,item.get("license"),item.get("resolved",NONE),
                      comment="Desktop fallback production dependency.")))
    wheel = ROOT/"crates/ovp-io/vendor/pyaaf2-1.7.1-py2.py3-none-any.whl"
    edges.add((root, "CONTAINS", add("Python","pyaaf2","1.7.1","MIT",
              "https://pypi.org/project/pyaaf2/1.7.1/",digest(wheel.read_bytes()))))
    # Only a built bundle fixes a specific version of the external FFmpeg tools.
    ver = subprocess.check_output([bundle/"Contents/MacOS/ffmpeg", "-version"],text=True).split()[2] if bundle else NONE
    ff_license = origins.get("ffmpeg",{}).get("license") if bundle else NONE
    edges.add((root,"DEPENDS_ON",add("Native","ffmpeg",ver,ff_license,url="https://ffmpeg.org/",
              comment="Review the build configuration and corresponding sources before distribution.")))
    if bundle:
        files = sorted((bundle/"Contents/Frameworks").glob("*.dylib"))
        files += [bundle/"Contents/MacOS"/name for name in ("ovp","ovp-check","ovp-mcp","ffmpeg","ffprobe")]
        for f in files:
            if f.name == "ovp-check":
                sdk = next(p for p in meta["packages"] if p["name"] == "ovp-sdk")
                version, license, note = sdk["version"], sdk["license"], "OVP SDK validator."
            elif f.name in ("ovp", "ovp-mcp", "libovp_engine.dylib"):
                version, license, note = release, "GPL-3.0-or-later", "OVP component."
            else:
                origin = origins.get(f.name, {})
                version, license = origin.get("version", NONE), origin.get("license", NONE)
                note = ("Homebrew formula " + origin["formula"] + ". License from the installed Homebrew SBOM."
                        if origin else "No Homebrew origin available.")
            ref = add("Binary",f.name,version,license,
                      checksum=digest(f.read_bytes()),comment=note+" Checksum after nested code signing.")
            edges.add((root,"CONTAINS",ref))
    relationships = [dict(spdxElementId=a,relationshipType=b,relatedSpdxElement=c,
                          **({"comment":"Listed in the workspace Cargo.lock."} if b=="OTHER" else {}))
                     for a,b,c in sorted(edges)]
    namespace = digest(json.dumps([packages,relationships],sort_keys=True).encode())
    created = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    return dict(spdxVersion="SPDX-2.3",dataLicense="CC0-1.0",SPDXID="SPDXRef-DOCUMENT",
                name=f"OVP-Studio-{release}",documentNamespace="https://ovp.studio/spdx/"+namespace,
                creationInfo=dict(created=created,creators=["Tool: ovp-inventory-1"]),
                packages=packages,relationships=relationships)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--bundle",type=Path)
    parser.add_argument("--check",action="store_true")
    parser.add_argument("--notices", type=Path, help="Only write locked crate notices to this file")
    args = parser.parse_args()
    if args.notices:
        write_notices(args.notices)
        raise SystemExit(0)
    output = (args.bundle/"Contents/Resources" if args.bundle else ROOT)/"SPDX-INVENTORY.json"
    inventory = build(args.bundle,args.check)
    if args.check:
        prior = json.loads(output.read_text())
        prior["creationInfo"]["created"] = inventory["creationInfo"]["created"]
        if prior != inventory:
            raise SystemExit("Stale inventory. Run python3 scripts/generate_inventory.py")
    else:
        output.write_text(json.dumps(inventory,indent=2)+"\n")
    print(f"{len(inventory['packages'])} package records in {output}")
