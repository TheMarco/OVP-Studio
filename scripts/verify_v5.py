"""V5 package, upgrade, verified selective reads, merge and real frame checks."""
import copy
import ctypes as c
from fractions import Fraction
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
APP = os.environ.get("OVP_TEST_APP")
BIN = Path(APP) / "Contents/MacOS" if APP else ROOT / "target/release"
V5 = "5.0.0-draft.1"


def run(*args, expect=0):
    result = subprocess.run([BIN / args[0], *map(str, args[1:])], capture_output=True, text=True)
    if result.returncode != expect:
        raise RuntimeError(f"{args!r}: {result.stderr[:500]} {result.stdout[:500]}")
    return json.loads(result.stdout if expect != 1 else result.stderr)


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")
    return path


def frame(project, n):
    output = project.parent / f"{project.stem}-{n}.png"
    run("ovp", "preview", "frame", project, "--frame", n, "--out", output)
    return output.read_bytes()


def verify_native_document(tmp):
    """Use the same create, save and reopen calls as the Mac editor."""
    lib = c.CDLL(str(Path(APP) / "Contents/Frameworks/libovp_engine.dylib"))
    lib.ovp_engine_create.restype = c.c_void_p
    lib.ovp_engine_destroy.argtypes = [c.c_void_p]
    lib.ovp_string_free.argtypes = [c.c_void_p]
    doc = tmp / "Opening Cut.ovp"
    path = bytes(doc)
    source = ROOT / "OVP-Developer-Kit-v5/examples/media/numbered.mov"

    def call(fn, *args, expect=True):
        fn.restype = c.c_void_p
        fn.argtypes = [c.c_void_p] + [c.c_char_p if isinstance(a, bytes) else type(a) for a in args]
        ptr = fn(engine, *args)
        assert ptr
        try:
            result = json.loads(c.string_at(ptr))
        finally:
            lib.ovp_string_free(ptr)
        assert result["ok"] is expect, result.get("error")
        return result.get("data")

    engine = lib.ovp_engine_create()
    try:
        params = (path, b"Opening Cut", *map(c.c_int64, (24000, 1001, 1920, 1080)))
        project = call(lib.ovp_create_project_json, *params)["project"]
        assert project["schemaVersion"] == V5 and project["name"] == "Opening Cut"
        call(lib.ovp_media_import_json, bytes(source), b"roll", c.c_bool(True))
        call(lib.ovp_save_project_json)
        saved = (doc / "project.json").read_bytes()
        assert "roll" in json.loads(saved)["assets"]
        call(lib.ovp_create_project_json, *params, expect=False)
        assert (doc / "project.json").read_bytes() == saved
    finally:
        lib.ovp_engine_destroy(engine)
    engine = lib.ovp_engine_create()
    try:
        reopened = call(lib.ovp_open_project_json, path)["project"]
        assert reopened == json.loads(saved)
    finally:
        lib.ovp_engine_destroy(engine)
    run("ovp-check", "validate", doc)


def verify(tmp):
    if APP:
        # The library resolves helpers beside the host executable. In this
        # test the host is Python, so give it the app's own ffprobe and ffmpeg.
        with patch.dict(os.environ, PATH=str(BIN.resolve()) + os.pathsep + os.defpath):
            verify_native_document(tmp)
    source = tmp / "Source"
    shutil.copytree(ROOT / "OVP-Developer-Kit-v4/fixture", source)
    original = (source / "project.json").read_bytes()
    pkg = tmp / "Collected.ovp"
    run("ovp", "project", "package", source, "--out", pkg, "--history")
    assert (source / "project.json").read_bytes() == original
    assert run("ovp-check", "upgrade", source, tmp / "upgrade.json")["schemaVersion"] == V5
    shutil.rmtree(source)
    moved = tmp / "Moved.ovp"
    pkg.rename(moved)
    assert run("ovp", "project", "verify-package", moved)["verified"]
    run("ovp", "project", "restore-package-history", moved)
    run("ovp-check", "validate", moved)
    main = run("ovp-check", "sequence", moved, "main")
    baseline = json.loads((moved / "project.json").read_text())
    assert main == baseline["sequences"]["main"]
    assert run("ovp-check", "index", moved)["new_chunks"] == 0

    def variant(name, mutate):
        p = copy.deepcopy(baseline)
        seq = p["sequences"]["main"]
        mutate(p, seq, seq["clips"]["opening"])
        path = tmp / name
        path.mkdir()
        shutil.copytree(moved / "media", path / "media")
        save(path / "project.json", p)
        run("ovp-check", "validate", path)
        return path

    def reverse(p, seq, clip):
        origin = Fraction(1, 1) + 143 * Fraction(1001, 24000)
        clip.update(sourceIn=dict(n=origin.numerator, d=origin.denominator), speed=dict(n=-1, d=1))

    def nested(p, seq, clip):
        p["sequences"]["child"] = copy.deepcopy(seq)
        seq["fps"] = dict(n=30000, d=1001)
        clip.update(source={"kind":"sequence","sequenceId":"child"}, sourceIn={"n":0,"d":1})

    backwards = variant("Reverse", reverse)
    frozen = variant("Freeze", lambda p,s,c: c.update(speed=dict(n=0,d=1)))
    child = variant("Nested", nested)
    first, last = frame(moved,0), frame(moved,143)
    assert first != last
    assert frame(backwards,0) == last and frame(backwards,143) == first
    assert frame(frozen,100) == first
    assert frame(child,50) == frame(moved,40)

    edit = tmp / "trimmed.json"
    run("ovp-check", "apply", moved, ROOT / "OVP-Developer-Kit-v5/examples/trim.json", edit)
    renamed = variant("Renamed", lambda p,s,c: c.update(name="New name"))
    out = tmp / "combined.json"
    run("ovp-check", "merge", moved, edit, renamed, out)
    merged = json.loads(out.read_text())["sequences"]["main"]["clips"]["opening"]
    assert merged["name"] == "New name" and merged["length"] == 96
    conflict = tmp / "conflict.json"
    other = variant("Other", lambda p,s,c: c.update(name="Other name"))
    assert run("ovp-check", "merge", moved, renamed, other, conflict, expect=2)["conflicts"]
    assert not conflict.exists()
    path = moved / "project.json"
    path.write_bytes(path.read_bytes() + b" ")
    assert run("ovp-check", "sequence", moved, "main", expect=1)["error"]["code"] == "REVISION_CONFLICT"
    return {"passed":True,"schemaVersion":V5,"build":"bundle" if APP else "release",
            "nativeCreateSaveReopenAndNoOverwrite": True if APP else None,
            "upgradePreservedOriginal": True, "movedPackageWithHistory":True,
            "reverseFrames":[0,143],"frozenFrame":100,"nestedParentFrame":50,"nestedChildFrame":40,
            "mergedDisjointEdits":True,"refusedConflictingMerge":True,"refusedStaleIndex":True}


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="ovp-v5-") as work:
        report = verify(Path(work))
    save(ROOT / "reports/v5.json", report)
    print(json.dumps(report))
