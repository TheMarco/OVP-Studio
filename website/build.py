"""Build the standalone, subpath-safe Studio site using Python 3.11+."""
import argparse
import html
import json
import re
import shutil
from pathlib import Path
from urllib.parse import unquote, urlsplit
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
KIT = ROOT / "OVP-Developer-Kit-v5"
OUT = HERE / "dist"
TPL = HERE / "templates"
SPEC = "OVP-Architecture-v5.md"
SCHEMA = KIT / "schemas"
ESC = html.escape
READ = lambda path: path.read_text(encoding="utf-8")
PAGES = {
    "home": ("OVP Studio — Open-source video editing for Mac, Windows and Ubuntu",
             "Edit video on your computer, review agent proposals and take your timeline anywhere in an open JSON format."),
    "format": ("Open Video Project — The OVP format",
               "Look inside an .ovp document, follow a ripple trim, explore exact timing and download the SDK and JSON schemas."),
    "spec": ("Open Video Project — Format specification",
             "Technical reference for implementing OVP readers, writers, editing operations and validators."),
    "manual": ("OVP Studio — Editor manual",
               "Create a project, trim and grade a cut, pair an agent, and export a checked master in Studio."),
}


def release_url(value, name):
    if value and not re.fullmatch(r"https://[A-Za-z0-9./_%+-]+", value):
        raise ValueError(f"Use an HTTPS release asset URL for {name}")
    return value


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
    for f in ["styles.css", "app.js"]:
        shutil.copyfile(HERE / f, OUT / f)
    shutil.copytree(HERE / "assets", OUT / "assets", ignore=shutil.ignore_patterns(".DS_Store"))
    shutil.copytree(SCHEMA, OUT / "spec/schemas")
    (OUT / "spec/examples").mkdir()
    reference = [KIT / SPEC, KIT / "studio-effects.json", KIT / "examples/timewarp.json"]
    for source in reference:
        shutil.copyfile(source, OUT / "spec" / source.relative_to(KIT))
    inherited = Path("OVP-Developer-Kit-v4/docs/normative.md")
    (OUT / inherited.parent).mkdir(parents=True)
    shutil.copyfile(ROOT / inherited, OUT / inherited)
    kit_archive = ROOT / (KIT.name + ".zip")
    with ZipFile(kit_archive) as sdk:
        for source in [*reference, *SCHEMA.glob("*.json")]:
            if source.read_bytes() != sdk.read("OVP-SDK-5/" + source.relative_to(ROOT).as_posix()):
                raise ValueError("Update the kit archive with python3 scripts/package_sdk.py")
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
    buttons, notes = [], []
    if mac_url:
        buttons.append(f'<a class="button primary" href="{ESC(mac_url)}" download>{{{{brand-apple}}}} Download for Mac</a>')
        notes.append("<strong>Mac</strong> · Apple silicon · macOS 14 or later · signed and notarized DMG. Open the disk image and drag Studio to Applications.")
    if windows_url:
        buttons.append(f'<a class="button secondary" href="{ESC(windows_url)}" download>{{{{download}}}} Download for Windows</a>')
        notes.append("<strong>Windows</strong> · x64 portable ZIP (unsigned preview). Extract the folder, then launch <code>ovp-desktop.exe</code>. Requires WebView2.")
    if linux_url:
        deb = unquote(urlsplit(linux_url).path.rsplit("/", 1)[-1]) or "ovp-studio_0.1.2-1_amd64.deb"
        variables["linux_deb"] = deb
        buttons.append(f'<a class="button secondary" href="{ESC(linux_url)}" download>{{{{download}}}} Download for Ubuntu</a>')
        notes.append(f"<strong>Ubuntu</strong> · 24.04 x86_64 <code>.deb</code>. Install with <code>sudo apt install ./{ESC(deb)}</code>.")
    if "linux_deb" not in variables:
        variables["linux_deb"] = "ovp-studio_0.1.2-1_amd64.deb"
    # re.sub does not rescan @chapters@ replacement text, so resolve this nested placeholder up front.
    variables["chapters"] = variables["chapters"].replace("@linux_deb@", variables["linux_deb"])
    if buttons:
        variables["download"] = "".join(buttons)
        variables["platforms"] = "v0.1.2 multiplatform preview · Mac · Windows · Ubuntu"
        shared = ("All three share the V5 editor core and Connect Agent — Install buttons for Claude Desktop "
                  "(where supported), Claude Code, Cursor and Codex, in-app approval, batch media import and "
                  "Agent Review. The Mac app uses SwiftUI and Metal. The Windows and Linux apps use Tauri with a software preview and an optional native monitor.")
        releases = f' <a href="{repo}/releases">Release notes</a>' if repo and not args.local_mac else ""
        if args.local_mac:
            variables["availability"] = "Local preview · Check the signature of your own build." + releases
        else:
            variables["availability"] = "Signed and notarized on Mac · Unsigned preview on Windows" + releases
        variables["platform_notes"] = "".join(f'<p class="fine">{note}</p>' for note in notes) + f'<p class="fine">{shared}</p>'
    else:
        location = repo or "#source"
        label = "Get source on GitHub" if repo else "Build from source"
        variables["download"] = f'<a class="button primary" href="{location}">{{{{code}}}} {label}</a>'
        variables["platforms"] = "Source preview"
        variables["availability"] = "Source preview. Public installers are not available yet."
        variables["platform_notes"] = ""
    variables["repo_more"] = f'<a href="{repo}#readme">Build requirements</a>' if repo else "See the project README for build requirements."
    for kind, (title, description) in PAGES.items():
        root = "" if kind == "home" else "../"
        here = OUT if kind == "home" else OUT / kind
        here.mkdir(exist_ok=True)
        variables.update(kind=kind, root=root, home=root+"index.html" if root else "index.html",
                         social=(f'<meta property="og:image" content="{ESC(args.base.rstrip("/"))}/assets/social.jpg">'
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
