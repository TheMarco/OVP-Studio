"""Check a Studio release's public documentation and build the downloadable help."""
import argparse
import re
import subprocess
import sys
from pathlib import Path

import check_versions

ROOT = Path(__file__).resolve().parents[1]
HOME = "website/templates/home.html"
CHAPTERS = "website/templates/chapters.html"
KIT = "OVP-Developer-Kit-v5"


def previous_tag(root, version):
    """Skip the current tag on a tagged checkout and ignore unrelated tags."""
    if not (root / ".git").exists():
        return None  # A source archive can still run the offline documentation checks.
    tags = subprocess.check_output(
        ["git", "tag", "--merged", "HEAD", "--list", "v*", "--sort=-version:refname"],
        cwd=root, encoding="utf-8").splitlines()
    for tag in tags:
        if re.fullmatch(r"v\d+\.\d+\.\d+", tag) and older(tag, version):
            return tag
    return None


def older(tag, version):
    return tuple(map(int, tag[1:].split("."))) < tuple(map(int, version.split(".")))


# Only current release claims. Older project requirements, screenshot captions,
# previous source supplements and the V5 schema have independent versions.
def source_errors(root, version, *, published=False):
    v = version
    index = f"licenses/releases/{v}"
    release_links = [f"[Download {v}](https://github.com/TheMarco/OVP-Studio/releases/tag/v{v})"]
    readme = root / "README.md"
    if not published and readme.is_file() and "[Source preview " in readme.read_text(encoding="utf-8"):
        release_links = [
            f"[Source preview {v}](https://github.com/TheMarco/OVP-Studio/tree/codex/neural-hub-preview)",
            "[Download 0.9.0](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.9.0)",
        ]
    required = {
        "README.md": [
            *release_links,
            f"[What’s new in {v}](", f"[{v} source index]({index}/README.md)",
            f"ovp-studio_{v}-1_amd64.deb",
        ],
        "ROADMAP.md": [f"## Where we are in {v}\n", f"({index}/README.md)"],
        HOME: [f"New in Studio {v}<", f"What’s new in {v}?"],
        CHAPTERS: [f'<h3 id="whats-new">What’s new in {v}?</h3>'],
        f"{KIT}/MCP-GUIDE.md": [f"This guide covers Studio {v}. "],
        f"{KIT}/README.md": [f"[{v} guide](Studio-Help.html#whats-new)"],
        "THIRD_PARTY_NOTICES.md": [f"For Studio {v},", f"/{index})"],
        "licenses/README.md": [f"[{v} source and notice index](releases/{v}/README.md)"],
        f"{index}/README.md": [f"# OVP Studio {v} source and notices"],
    }
    for name, markers in required.items():
        path = root / name
        if not path.is_file():
            yield f"{name} is missing"
            continue
        text = path.read_text(encoding="utf-8")
        for marker in markers:
            if marker not in text:
                yield f"{name} needs a current release reference ({marker.strip()})"
        if name == "README.md":
            for deb in re.findall(r"ovp-studio_([0-9.]+)-[0-9]+_", text):
                if deb != v:
                    yield f"{name} still installs the {deb} Ubuntu package"


# Compare the actual description, ignoring markup and simple version bumps.
HIGHLIGHTS = {
    "README.md": r"\[What[’']s new in [^\n]+\n\s*\n(.+?)(?:\n\s*\n|$)",
    HOME: r'<div id="whats-new"[^>]*>(.*?)<div id="credits"',
    CHAPTERS: r'<h3 id="whats-new"[^>]*>.*?</h3>(.*?)<h3 ',
}


def highlights(name, source):
    section = re.search(HIGHLIGHTS[name], source, re.S)
    if not section:
        return ""
    text = re.sub(r"<[^>]*>|\]\([^)]*\)", " ", section[1])
    text = re.sub(r"\b\d+\.\d+\.\d+\b|@studio_version@", " ", text)
    return " ".join(text.split()).casefold()


def review_errors(root, previous):
    for name in HIGHLIGHTS:
        current = highlights(name, (root / name).read_text(encoding="utf-8"))
        if not current:
            yield f"{name} needs a release summary"
        elif previous:
            old = subprocess.check_output(
                ["git", "show", f"refs/tags/{previous}:{name}"], cwd=root, encoding="utf-8")
            if current == highlights(name, old):
                yield f"{name} still describes {previous}. Explain what changed in this release."


def run(script, *args):
    subprocess.run([sys.executable, script, *args], cwd=ROOT, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--refresh", action="store_true", help="Regenerate offline help and the SDK ZIP first")
    parser.add_argument("--published", action="store_true", help="Compare the public release and website with this checkout")
    parser.add_argument("--previous", default="auto", help="Compare with a preceding tag (default: auto)")
    parser.add_argument("site", nargs=argparse.REMAINDER, help="Pass website/build.py options after --")
    args = parser.parse_args()
    if args.site and args.site[0] != "--":
        parser.error("Pass website/build.py options after --")
    if args.published and (args.site or args.refresh):
        parser.error("--published checks the existing release without --refresh or custom site options")
    version = check_versions.workspace_version()
    if args.previous == "auto":
        args.previous = previous_tag(ROOT, version)
    else:
        if not re.fullmatch(r"v\d+\.\d+\.\d+", args.previous):
            parser.error("--previous needs a release tag such as v0.8.0")
        if not older(args.previous, version):
            parser.error(f"--previous must precede v{version}")
    failed = check_versions.main()
    errors = list(source_errors(ROOT, version, published=args.published))
    if not errors:
        errors.extend(review_errors(ROOT, args.previous))
    if failed or errors:
        for error in errors:
            print(error, file=sys.stderr)
        raise SystemExit("Review RELEASING.md and update the release sources before packaging.")
    if args.previous:
        print(f"Compared release highlights with {args.previous}.", flush=True)
    else:
        print("No earlier release tag available. Fetch tags to compare highlights.", file=sys.stderr)
    if args.refresh:
        run("scripts/studio_help.py")
        run("scripts/package_sdk.py")
    run("scripts/studio_help.py", "--check")
    options = args.site[1:]
    if args.published:
        import verify_published_docs
        assets, options = verify_published_docs.release(version)
    run("website/build.py", *options)
    run("website/check.py")
    print(f"Studio {version} documentation and downloads checked locally.")
    if args.published:
        verify_published_docs.verify(ROOT, assets, version)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode) from None
