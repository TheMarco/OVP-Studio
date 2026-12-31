"""Build the offline editor manual from the same chapters as GitHub Pages."""
import argparse
from base64 import b64encode
import re
from pathlib import Path
from check_versions import workspace_version
from help_index import index
from guide_content import glossary

ROOT = Path(__file__).resolve().parents[1]
GUIDE = ROOT / "OVP-Developer-Kit-v5/Studio-Help.html"


def manual():
    source = (ROOT / "website/templates/chapters.html").read_text(encoding="utf-8")
    version = workspace_version()
    source = source.replace("@studio_version@", version)
    source = source.replace("@linux_deb@", f"ovp-studio_{version}-1_amd64.deb")
    # Keep the bundled document self-contained. Only explicit download links go online.
    source = re.sub(r'<img [^>]+>', '', source)
    source = source.replace('../assets/MCP-GUIDE.md', 'MCP-GUIDE.md')
    practice = (GUIDE.parent / "examples/north-atlantic.srt").read_bytes()
    source = source.replace('../spec/examples/north-atlantic.srt',
                            'data:application/x-subrip;base64,' + b64encode(practice).decode('ascii'))
    search = (ROOT / "website/manual-search.js").read_text(encoding="utf-8")
    source = source.replace('../assets/', 'https://themarco.github.io/OVP-Studio/assets/')
    source = source.replace('../files/', 'https://themarco.github.io/OVP-Studio/files/')
    source += "\n" + glossary(source)
    chapters = re.findall(r'<section id="([\w-]+)">\s*<h2>([^<]+)</h2>', source)
    if len(chapters) != source.count("<section") or not any(k == "motion" for k, _ in chapters):
        raise ValueError("Check offline help chapter titles")
    nav = "\n".join(f'<a href="#{key}">{label}</a>' for key, label in chapters)
    return f"""<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>OVP Studio {version} · Editor manual</title>
<style>
*{{box-sizing:border-box}}html{{color-scheme:dark;background:#13171e;color:#edf2ff}}
body{{font:17px/1.6 system-ui,sans-serif;margin:3em auto;padding:0 5%;max-width:940px}}
a,h2{{color:#56e9ca}}a{{text-underline-offset:3px}}h1,h2,h3{{line-height:1.15}}
nav{{display:flex;flex-wrap:wrap;gap:.5em 1.25em}}section{{border-top:1px solid #435062;padding:1em 0;margin-top:2em}}
code,kbd{{background:#283040;padding:.1em .3em;overflow-wrap:anywhere}}li{{margin:.45em 0}}
[hidden]{{display:none!important}}
p,li{{overflow-wrap:anywhere}}
#manual-search{{margin:1.5em 0}}
#manual-search label{{font-weight:bold;display:block;margin-bottom:.45em}}
#manual-query{{font:inherit;background:#202832;color:inherit;width:min(100%,30em);padding:.45em .8em;border:1px solid #65919a;border-radius:8px}}
#manual-search [role=status]:not(:empty){{margin:.6em 0}}
@media print{{html,body,h2,a{{background:white;color:black}}#manual-search{{display:none}}}}
</style>
<h1>OVP Studio {version}</h1><p>Editor manual · Available offline</p>
<div id="manual-search" hidden></div>
<nav id="manual-topics" aria-label="Manual chapters">{nav}</nav>
<p>The practice SRT is included. Sample movies and tool downloads require a connection.
<a href="MCP-GUIDE.md">Open the local MCP guide</a>.</p>
<main>{source}</main>
<script>{search}</script></html>
"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    check = parser.parse_args().check
    html = manual()
    passages = ROOT / "crates/ovp-help/guide/manual.json"
    for path, content in [(GUIDE, html), (passages, index(html))]:
        if check:
            if not path.exists() or path.read_text(encoding="utf-8") != content:
                raise SystemExit(f"Refresh {path.name} with python3 scripts/studio_help.py")
        else:
            path.write_text(content, encoding="utf-8", newline="\n")
