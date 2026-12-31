"""Build the standalone, subpath-safe Studio site using Python 3.11+."""
import argparse
import html
import json
import re
import shutil
import sys
import tomllib
from pathlib import Path
from urllib.parse import unquote, urlsplit
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(ROOT / "scripts"))
from guide_content import glossary
KIT = ROOT / "OVP-Developer-Kit-v5"
OUT = HERE / "dist"
TPL = HERE / "templates"
SPEC = "OVP-Architecture-v5.md"
SCHEMA = KIT / "schemas"
ESC = html.escape
READ = lambda path: path.read_text(encoding="utf-8")
STUDIO_VERSION = tomllib.loads(READ(ROOT / "Cargo.toml"))["workspace"]["package"]["version"]
DEFAULT_DEB = f"ovp-studio_{STUDIO_VERSION}-1_amd64.deb"
PAGES = {
    "home": ("OVP Studio — Open-source video editing for Mac, Windows and Ubuntu",
             "Trim a shot while your agent mixes sound on the same timeline. Try live collaboration, review each edit and keep control of the cut."),
    "format": ("Open Video Project — The OVP format",
               "Follow an edit from a ripple trim to a batch of scene cuts. Explore caption timing, audio routing and the V5 SDK."),
    "spec": ("Open Video Project — Format specification",
             "Technical reference for implementing OVP readers, writers, editing operations and validators."),
    "manual": ("OVP Studio — Editor manual",
               "Learn to cut an interview, mix speech and deliver a movie. Explore Studio’s editing tools and see what changed in this release."),
}


def release_url(value, name):
    if value and not re.fullmatch(r"https://[A-Za-z0-9./_%+-]+", value):
        raise ValueError(f"Use an HTTPS release asset URL for {name}")
    return value


def package_version(url):
    """Use the release tag for each installer. Platform releases can differ."""
    path = unquote(urlsplit(url).path)
    tag = re.search(r"/releases/download/v?([0-9]+[.][0-9]+[.][0-9]+(?:-[a-zA-Z0-9.-]+)?)/", path)
    if not tag:
        tag = re.search(r"(?:^|[-_])v?([0-9]+[.][0-9]+[.][0-9]+)(?=[._-]|$)", path.rsplit("/", 1)[-1])
    return f" · {tag[1]}" if tag else ""


def highlight(text):
    """Highlight valid JSON without modifying the text copied by visitors."""
    def token(m):
        style = "key" if m[2] else "val" if m[1].startswith('"') else "num"
        return f'<span class="{style}">{ESC(m[1], quote=False)}</span>'
    return re.sub(r'("(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?|true|false|null)(?=(\s*:)?)',
                  token, text)


def spec_html(source):
    """Render the heading, prose, link, list and fenced code subset in the kit."""
    def inline(line):
        line = re.sub(r'`([^`]+)`', r'<code>\1</code>', ESC(line, quote=False))
        line = re.sub(r'\*\*(.+?)\*\*', r'<strong>\1</strong>', line)
        return re.sub(r'\[([^\]]+)\]\(([^)]+)\)', r'<a href="\2">\1</a>', line)
    toc, sections = [], []
    for part in source.split("\n## ")[1:]:
        heading, body = part.strip().split("\n", 1)
        number, label = heading.split(". ", 1)
        anchor = "section-" + number
        toc.append(f'<a href="#{anchor}">{ESC(label)}</a>')
        sections.append(f'<section id="{anchor}"><h2>{ESC(heading)}</h2>')
        for n, chunk in enumerate(body.split("```")):
            if n % 2:
                lang, code = chunk.strip().split("\n", 1)
                content = highlight(code) if lang == "json" else ESC(code)
                sections.append(f'<pre><code>{content}</code></pre>')
                continue
            for block in re.split(r'\n\s*\n', chunk.strip()):
                if not block:
                    continue
                if re.match(r"^1\. ", block):
                    items = "".join(f"<li>{inline(item)}</li>" for item in re.split(r"(?m)^\d+\. ", block)[1:])
                    sections.append(f"<ol>{items}</ol>")
                else:
                    sections.append(f"<p>{inline(block)}</p>")
        sections.append("</section>")
    if not toc or len(sections) < 3:
        raise ValueError("Missing specification chapters")
    return "\n".join(toc), "\n".join(sections)


def build(args):
    if args.repository and not re.fullmatch(r"[\w.-]+/[\w.-]+", args.repository):
        raise ValueError("Expected OWNER/REPO")
    repo = "https://github.com/" + args.repository if args.repository else ""
    mac_arg = release_url(args.mac_url, "--mac-url")
    windows_url = release_url(args.windows_url, "--windows-url")
    linux_url = release_url(args.linux_url, "--linux-url")
    if args.base and not re.fullmatch(r"https://[A-Za-z0-9.-]+(?:/[A-Za-z0-9._~/-]*)?", args.base):
        raise ValueError("Use the absolute HTTPS base URL of the published site")
    # Publish a clean tree so a previous local build cannot leak a test DMG.
    if OUT.exists():
        shutil.rmtree(OUT)
    files = OUT / "files"
    files.mkdir(parents=True)
    (OUT / ".nojekyll").touch()
    for f in ["styles.css", "app.js", "manual-search.js"]:
        shutil.copyfile(HERE / f, OUT / f)
    shutil.copytree(HERE / "assets", OUT / "assets", ignore=shutil.ignore_patterns(".DS_Store"))
    shutil.copytree(SCHEMA, OUT / "spec/schemas")
    (OUT / "spec/examples").mkdir()
    reference = [KIT / SPEC, KIT / "studio-effects.json", KIT / "examples/timewarp.json", KIT / "examples/scene-batches.json",
                 KIT / "examples/clip-batches.json", KIT / "examples/north-atlantic.srt", KIT / "motion.json", KIT / "examples/motion.json"]
    for source in reference:
        shutil.copyfile(source, OUT / "spec" / source.relative_to(KIT))
    inherited = Path("OVP-Developer-Kit-v4/docs/normative.md")
    (OUT / inherited.parent).mkdir(parents=True)
    shutil.copyfile(ROOT / inherited, OUT / inherited)
    kit_archive = ROOT / (KIT.name + ".zip")
    guide = KIT / "MCP-GUIDE.md"
    manual = KIT / "Studio-Help.html"
    study = KIT / "examples/motion/Afterglow.ovp/project.json"
    sdk_crates = ["crates/ovp-time", "crates/ovp-format", "crates/ovp-domain"]
    shaders = ROOT / "OVP-Shader-SDK"
    if not all((shaders / f).is_file() for f in ["README.md", "package.schema.json", "LICENSE"]):
        raise ValueError("Missing OVP-Shader-SDK. Include the shader SDK in the website checkout.")
    shader_files = sorted(p for p in shaders.rglob("*") if p.is_file()
                          and (p.name == "LICENSE" or p.suffix in {".md", ".json", ".glsl", ".wgsl"}))
    sdk_sources = sorted((KIT / "src").rglob("*.rs"))
    sdk_sources.extend(shader_files)
    sdk_sources.extend(ROOT / "scripts" / name for name in ("setup_vision.py", "vision.lock", "vision-tracking.lock"))
    for crate in sdk_crates:
        sdk_sources.extend(sorted((ROOT / crate / "src").rglob("*.rs")))
    with ZipFile(kit_archive) as sdk:
        manifest = tomllib.loads(sdk.read("OVP-SDK-5/Cargo.toml").decode())
        if manifest["workspace"]["package"]["version"] != STUDIO_VERSION:
            raise ValueError("Refresh the SDK version with python3 scripts/package_sdk.py")
        for source in [*reference, KIT / "README.md", guide, manual, study, *SCHEMA.glob("*.json"), *sdk_sources]:
            if source.read_bytes() != sdk.read("OVP-SDK-5/" + source.relative_to(ROOT).as_posix()):
                raise ValueError(f"Rebuild the SDK with python3 scripts/package_sdk.py after changing {source.relative_to(ROOT)}")
        study_prefix = "OVP-SDK-5/" + study.parent.relative_to(ROOT).as_posix() + "/"
        if study_prefix + "segments/index.json" not in sdk.namelist():
            raise ValueError("Refresh the Afterglow package with python3 scripts/package_sdk.py")
        with ZipFile(OUT / "assets/Afterglow.zip", "w") as sample:
            for member in sdk.namelist():
                rel = member.removeprefix(study_prefix)
                if rel != member and re.fullmatch(r"(?:project|segments/(?:index|[0-9a-f]{64}))[.]json", rel):
                    sample.writestr(ZipInfo("Afterglow.ovp/" + rel), sdk.read(member), compress_type=ZIP_DEFLATED)
    shutil.copyfile(guide, OUT / "assets" / guide.name)
    shutil.copyfile(guide, OUT / "llms.txt")
    with ZipFile(files / "Studio-Help.zip", "w") as docs:
        for path in [manual, guide, KIT / "examples/north-atlantic.srt"]:
            docs.writestr(ZipInfo(path.name), path.read_bytes(), compress_type=ZIP_DEFLATED)
    with ZipFile(files / "OVP-Shader-SDK.zip", "w") as kit:
        for path in shader_files:
            kit.writestr(ZipInfo(path.relative_to(ROOT).as_posix()), path.read_bytes(), compress_type=ZIP_DEFLATED)
    shutil.copyfile(kit_archive, files / kit_archive.name)
    with ZipFile(HERE / "assets/north-atlantic.zip") as sample:
        raw = sample.read("North Atlantic.ovp/project.json")
        (files / "north-atlantic.json").write_bytes(raw)
        project = json.loads(raw)
    version = json.loads(READ(SCHEMA / "project.schema.json"))["properties"]["schemaVersion"]["const"]
    if version != project["schemaVersion"]:
        raise ValueError("Refresh the sample project against the current schema")
    clip = project["sequences"]["main"]["clips"]["c1"]
    trim = dict(apiVersion=version, projectId=project["projectId"], branchId="main",
                baseRevision=project["revision"], transactionId="trim_72", description="Shorten the opening shot",
                operations=[dict(op="clip.trim", sequenceId="main", clipId="c1", edge="tail", to=72, mode="ripple")])
    (files / "trim.json").write_text(json.dumps(trim, indent=2) + "\n")
    route = {"buses": {"dialogue": {"layout": "mono", "gainDb": -3}}, "tracks": {"a1": {"output": "dialogue"}}}
    schemas = []
    for f in sorted(SCHEMA.glob("*.json")):
        label = f.name.split(".")[0].replace("-", " ").capitalize().replace("Mcp", "MCP")
        if f.name == "index.schema.json":
            label = "VFR presentation index"
        schemas.append(f'<a href="../spec/schemas/{f.name}">{{{{file-code}}}} {label} {{{{arrow-up-right}}}}</a>')
    toc, spec = spec_html(READ(KIT / SPEC))
    variables = dict(icons=READ(TPL / "icons.svg"), schemas="".join(schemas),
                     spec_index=toc, spec_body=spec, chapters=READ(TPL / "chapters.html"), version=version)
    for name, obj in [("clip", clip), ("trim", trim), ("route", route)]:
        text = json.dumps(obj, indent=2)
        text = re.sub(r'\{\s+"n": (\d+),\s+"d": (\d+)\s+\}', r'{"n": \1, "d": \2}', text)
        variables[name] = highlight(text)
    mac_url = mac_arg
    if args.local_mac:
        dmg = args.local_mac.resolve(strict=True)
        if dmg.suffix != ".dmg":
            raise ValueError("Expected a Mac disk image")
        shutil.copyfile(dmg, files / dmg.name)
        mac_url = "files/" + dmg.name
    deb = unquote(urlsplit(linux_url).path.rsplit("/", 1)[-1]) or DEFAULT_DEB
    if not re.fullmatch(r"[A-Za-z0-9_.+-]+[.]deb", deb):
        raise ValueError("Use a .deb filename for the Ubuntu installation instructions")
    variables["studio_version"] = STUDIO_VERSION
    variables["chapters"] = (variables["chapters"].replace("@linux_deb@", ESC(deb))
                             .replace("@studio_version@", STUDIO_VERSION))
    variables["chapters"] += "\n" + glossary(variables["chapters"])
    chapters = re.findall(r'<section id="([\w-]+)">\s*<h2>([^<]+)</h2>', variables["chapters"])
    if not chapters or len(chapters) != variables["chapters"].count("<section"):
        raise ValueError("Check manual chapter titles")
    variables["manual_index"] = "\n".join(f'<a href="#{key}">{label}</a>' for key, label in chapters)
    platforms = [
        (mac_url, "Mac", "Apple silicon · macOS 14+", "DMG · " + ("Local build" if args.local_mac else "Signed and notarized")),
        (windows_url, "Windows", "x64 · WebView2 required", "Portable ZIP · Unsigned"),
        (linux_url, "Linux", "Ubuntu 24.04 · x86-64", "Debian package · .deb"),
    ]
    downloads = [
        f'<div><a class="button secondary" href="{ESC(url)}" download>{{{{download}}}} Download for {name}</a>'
        f'<strong>{requirements}</strong><span>{package}{package_version(url)}</span></div>'
        for url, name, requirements, package in platforms if url
    ]
    variables["availability"] = (f'<a class="link" href="{repo}/releases">Release notes {{{{arrow-up-right}}}}</a>'
                                 if repo and not args.local_mac else "")
    if downloads:
        variables["download"] = "".join(downloads)
        variables["platforms"] = "Local preview" if args.local_mac else "Desktop previews · Free and open source"
    else:
        location = repo or "#source"
        label = "Get source on GitHub" if repo else "Build from source"
        variables["download"] = f'<a class="button primary" href="{location}">{{{{code}}}} {label}</a>'
        variables["platforms"] = "Source preview"
    variables["repo_more"] = f'<a href="{repo}#readme">Build requirements</a>' if repo else "See the project README for build requirements."
    for kind, (title, description) in PAGES.items():
        root = "" if kind == "home" else "../"
        here = OUT if kind == "home" else OUT / kind
        here.mkdir(exist_ok=True)
        variables.update(kind=kind, root=root, home=root+"index.html" if root else "index.html",
                         social=(f'<meta property="og:image" content="{ESC(args.base.rstrip("/"))}/assets/social.jpg">'
                                 '<meta property="og:image:alt" content="OVP Studio. One timeline. Two editors. The free video editor for Mac, Windows and Linux.">'
                                 if args.base else ""),
                         title=ESC(title), description=ESC(description),
                         format_active='aria-current="page"' if kind in ("format", "spec") else "",
                         manual_active='aria-current="page"' if kind == "manual" else "",
                         source_link=(f'<a class="source-link" href="{repo}">{{{{brand-github}}}} GitHub</a>' if repo
                                      else f'<a class="source-link" href="{root}index.html#source">{{{{code}}}} Source</a>'))
        body = READ(TPL / (kind + ".html"))
        page = READ(TPL / "shell.html").replace("@content@", body)
        page = re.sub(r"@([a-z_]+)@", lambda m: variables[m[1]], page)
        page = re.sub(r"\{\{([a-z0-9-]+)\}\}", r'<svg class="glyph" aria-hidden="true"><use href="#i-\1"/></svg>', page)
        (here / "index.html").write_text(page, encoding="utf-8")
    print(f"Built {len(PAGES)} pages, {len(schemas)} schema files and the sample in {OUT}")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--repository", default="", help="GitHub OWNER/REPO")
    p.add_argument("--base", default="", help="Published site URL for social previews")
    mac = p.add_mutually_exclusive_group()
    mac.add_argument("--local-mac", type=Path, help="Copy a local test disk image into this preview")
    mac.add_argument("--mac-url", default="", help="Published Mac release asset URL")
    p.add_argument("--windows-url", default="", help="Published Windows release asset URL")
    p.add_argument("--linux-url", default="", help="Published Ubuntu release asset URL")
    build(p.parse_args())
