"""Reimport a real cut offline, relink it, then compare decoded frame renders."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

import jsonschema

ROOT = Path(__file__).resolve().parents[1]
KIT = ROOT / "OVP-Developer-Kit-v4"
APP = os.getenv("OVP_TEST_APP")
CLI = Path(APP) / "Contents/MacOS/ovp" if APP else ROOT / "target/release" / ("ovp.exe" if os.name == "nt" else "ovp")


def cli(*args):
    p = subprocess.run([CLI, *map(str, args)], capture_output=True, text=True)
    if p.returncode:
        raise RuntimeError(f"{args}: {p.stdout}{p.stderr}")
    return json.loads(p.stdout)


def render(project):
    frames = {}
    for frame in (0, 73, 143):
        out = project / f"{frame}.png"
        cli("preview", "frame", project, "--frame", frame, "--out", out)
        frames[frame] = hashlib.sha256(out.read_bytes()).hexdigest()
    return frames


def verify(path):
    schema = json.loads((ROOT / "OVP-Developer-Kit-v5/schemas/project.schema.json").read_text())
    reference = path / "source"
    shutil.copytree(KIT / "fixture", reference)
    frames = render(reference)
    assert len(set(frames.values())) == 3
    results = {}
    for fmt in ("otio", "fcpxml", "aaf"):
        target = path / fmt
        file = path / f"test.{fmt}"
        cli("interchange", "export", reference, "--format", fmt, "--out", file)
        response = cli("interchange", "import", file, "--out", target)
        project = json.loads((target / "project.json").read_text())
        jsonschema.validate(project, schema)
        clips = project["sequences"]["main"]["clips"]
        assert len(clips) == 1
        clip_id = next(iter(clips))
        if fmt != "aaf":
            assert clips[clip_id]["source"]["kind"] == "placeholder"
        media = reference / "media/numbered.mov"
        cli("project", "relink", target, media, "--clip", clip_id)
        linked = json.loads((target / "project.json").read_text())
        jsonschema.validate(linked, schema)
        clip = linked["sequences"]["main"]["clips"][clip_id]
        assert clip["source"]["kind"] == "asset"
        assert clip["sourceIn"] == {"n": 1, "d": 1} and clip["length"] == 144
        assert render(target) == frames, f"{fmt}: relinked frames differ"
        results[fmt] = dict(validBeforeAndAfter=True, trimRestored=True,
                            lossCount=len(response["lossReport"]["losses"]), matchedFrames=list(frames))
    return dict(scope="OVP export, import and explicit relink of the numbered fixture", schemaVersion=project["schemaVersion"], formats=results)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        result = json.dumps(verify(Path(tmp)), indent=2) + "\n"
        (ROOT / "reports/interchange.json").write_text(result)
        print(result)
