"""Catch missing page assets, broken anchors and inconsistencies in the sample."""
from hashlib import sha256
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit
from zipfile import ZipFile
import json
import re

SITE = Path(__file__).resolve().parent / "dist"


class Document(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.ids = set()
        self.urls = []
        self.path = path
        source = path.read_text()
        assert not re.search(r"@[a-z_]+@|\{\{[a-z0-9-]+\}\}", source), path
        self.feed(source)

    def handle_starttag(self, tag, attrs):
        data = dict(attrs)
        if "id" in data:
            assert data["id"] not in self.ids, (self.path, data["id"])
            self.ids.add(data["id"])
        for attr in ("src", "href", "srcset", "poster"):
            if attr in data:
                self.urls.append(data[attr])
        if tag == "img":
            assert "alt" in data, data
        if tag == "meta" and data.get("property") == "og:image":
            assert data["content"].startswith("https://"), data
            self.urls.append(data["content"])


def check_segments(archive, prefix):
    index = json.loads(archive.read(prefix + "segments/index.json"))
    assert index["snapshot"] == sha256(archive.read(prefix + "project.json")).hexdigest()
    digests = {index["meta"]}
    for sequence in index["sequences"].values():
        digests.add(sequence["meta"])
        digests.update(d for d in sequence["clips"] if d is not None)
    for digest in digests:
        assert sha256(archive.read(prefix + "segments/" + digest + ".json")).hexdigest() == digest
    assert not any(n.endswith(".segments.lock") for n in archive.namelist())


def check():
    docs = {p: Document(p) for p in SITE.rglob("*.html")}
    assert len(docs) == 4
    for path, doc in docs.items():
        for url in doc.urls:
            parts = urlsplit(url)
            if parts.scheme == "https":
                continue
            assert not (parts.scheme or parts.netloc or parts.path.startswith("/")), url
            target = (path.parent / unquote(parts.path)).resolve() if parts.path else path
            assert target.is_relative_to(SITE) and target.is_file() and target.stat().st_size, (path, url)
            if parts.fragment:
                assert parts.fragment in docs[target].ids, (path, url)
    for name in re.findall(r"url\(([^)]+)\)", (SITE / "styles.css").read_text()):
        assert (SITE / name).is_file(), name
    for name in ["social.jpg", "detail.webp", "grade.webp", "color.webp", "review.webp"]:
        assert (SITE / "assets" / name).is_file(), name
    guide = (SITE / "assets/MCP-GUIDE.md").read_bytes()
    assert guide == (SITE / "llms.txt").read_bytes() and b"motion_compile" in guide
    with ZipFile(SITE / "files/OVP-Shader-SDK.zip") as z:
        assert b"shader_submit" in z.read("OVP-Shader-SDK/README.md")
        schema = json.loads(z.read("OVP-Shader-SDK/package.schema.json"))
        assert set(schema["required"]) == {"manifest", "source"}
        manifests = [p for p in z.namelist() if p.endswith("/manifest.json")]
        assert len(manifests) == 10
        for path in manifests:
            language = json.loads(z.read(path)).get("language", "glsl")
            assert b"effect(" in z.read(path.replace("manifest.json", f"shader.{language}"))
    with ZipFile(SITE / "files/Studio-Help.zip") as z:
        assert guide == z.read("MCP-GUIDE.md")
        assert b'id="motion"' in z.read("Studio-Help.html")
    with ZipFile(SITE / "assets/Afterglow.zip") as z:
        check_segments(z, "Afterglow.ovp/")
        study = json.loads(z.read("Afterglow.ovp/project.json"))
        assert "studio.motion" in study["requiredFeatures"] and not study["assets"]
        assert len(study["sequences"]["main"]["clips"]) == 7
    with ZipFile(SITE / "assets/north-atlantic.zip") as z:
        prefix = "North Atlantic.ovp/"
        raw = z.read(prefix + "project.json")
        assert raw == (SITE / "files/north-atlantic.json").read_bytes()
        p = json.loads(raw)
        for record in p["assets"].values():
            assert sha256(z.read(prefix + record["uri"])).hexdigest() == record["sha256"]
        check_segments(z, prefix)
        seq = p["sequences"]["main"]
        assert seq["fps"] == {"n": 24, "d": 1}
        assert [(seq["clips"][key]["start"], seq["clips"][key]["length"])
                for key in ("c1", "c2", "c3")] == [(0, 96), (96, 72), (168, 120)]
        edit = json.loads((SITE / "files/trim.json").read_text())
        assert edit["projectId"] == p["projectId"] and edit["baseRevision"] == p["revision"]
    print(f"Checked {len(docs)} pages, local links, fragments, assets and sample media.")


if __name__ == "__main__":
    check()
