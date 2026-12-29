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
from xml.etree import ElementTree

import jsonschema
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


def verify_large_merge(tmp, lib, call):
    """Round-trip a branch through the editor ABI, including its transition and beat maps."""
    source = ROOT / "OVP-Developer-Kit-v5/examples"
    doc = tmp / "Long edit.ovp"
    doc.mkdir()
    shutil.copytree(source / "media", doc / "media")
    base = json.loads((source / "project.json").read_text())
    seq = base["sequences"]["main"]
    shot = seq["clips"].pop("opening")
    for i in range(1000):
        seq["clips"][f"v{i}"] = dict(shot, start=24 * (i + 1), length=24)
        if i:
            seq["transitions"][f"t{i}"] = dict(kind="dissolve", left=f"v{i-1}",
                                                 right=f"v{i}", before=0, after=3)
    for i in range(2100):
        seq["markers"][f"music_beat_{i}"] = dict(kind="note", label="Beat", frame=10*i, length=0)
    save(doc / "project.json", base)
    call(lib.ovp_open_project_json, bytes(doc))
    call(lib.ovp_branch_create_json, b"draft", b"main")

    def edit(action, **fields):
        body = json.dumps(dict(action=action, **fields)).encode()
        compiled = call(lib.ovp_studio_request_json, body, b"draft")
        return call(lib.ovp_commit_tx_json, json.dumps(compiled["transaction"]).encode())

    edit("duplicate", clipIds=[f"v{i}" for i in range(500)])
    edit("extractRange", start=0, end=24)
    desired = call(lib.ovp_snapshot_json, b"draft")["sequences"]
    assert len(desired["main"]["clips"]) == 1500
    assert len(desired["main"]["transitions"]) == 1498
    assert desired["main"]["markers"]["music_beat_4"]["frame"] == 16
    unwanted = edit("marker", label="Discard", at=3, kind="note")
    call(lib.ovp_history_step_on_branch_json, b"draft", c.c_bool(False), c.c_int64(unwanted["revision"]))
    proposal = call(lib.ovp_branch_stage_merge_json, b"draft", b"main", b"long_review", b"test_run")
    assert 0 < proposal["operationCount"] <= 1000
    review = call(lib.ovp_proposal_review_json, b"long_review")
    assert call(lib.ovp_snapshot_json, b"main")["sequences"] == base["sequences"]
    call(lib.ovp_proposal_decide_json, b"long_review", c.c_int64(review["expectedRevision"]),
         review["reviewDigest"].encode(), b"accept", b"Reviewed")
    merged = call(lib.ovp_snapshot_json, b"main")
    assert merged["sequences"] == desired
    call(lib.ovp_history_step_on_branch_json, b"main", c.c_bool(False), c.c_int64(merged["revision"]))
    assert call(lib.ovp_snapshot_json, b"main")["sequences"] == base["sequences"]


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
        title = dict(action="layer",name="Animated lyric",text="Hold it",length=24,
                     effects=[dict(type="motion.type",params=dict(mode="karaoke",words=[[0,12],[12,24]]))])
        compiled = call(lib.ovp_studio_request_json,json.dumps(title).encode(),b"main")
        call(lib.ovp_commit_tx_json,json.dumps(compiled["transaction"]).encode())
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
        assert "studio.motion" in reopened["requiredFeatures"]
        clip = reopened["sequences"][reopened["mainSequenceId"]]["clips"][compiled["report"]["clipId"]]
        assert clip["effects"]["fx_1"]["params"]["words"] == [[0,12],[12,24]]
        collected = tmp / "Native collected.ovp"
        assert call(lib.ovp_collect_project_json, bytes(collected), c.c_bool(True))
    finally:
        lib.ovp_engine_destroy(engine)
    engine = lib.ovp_engine_create()
    try:
        verify_large_merge(tmp, lib, call)
    finally:
        lib.ovp_engine_destroy(engine)
    run("ovp-check", "validate", doc)
    # This native save has a real media import in its history, so the archive
    # exercises change records and patch triples as well as the root snapshot.
    archive = json.loads((collected / "history.json").read_text())
    assert archive["changes"][0]["patches"]
    assert run("ovp-check", "validate", "--package", collected)["package"]
    asset = next(iter(json.loads((collected / "project.json").read_text())["assets"].values()))
    (collected / asset["uri"]).write_bytes(b"incomplete")
    assert run("ovp-check", "validate", "--package", collected, expect=1)["error"]["code"] == "HASH_MISMATCH"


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
    stats = run("ovp-check", "index", moved)
    assert stats["newChunks"] == 0 and stats["reusedChunks"] > 0
    assert run("ovp-check", "validate", "--package", moved)["package"]
    kit = ROOT / "OVP-Developer-Kit-v5"
    for name, filename in [("segment-index", "segments/index.json"), ("collection", "collection.json"), ("history", "history.json")]:
        schema = json.loads((kit / "schemas" / f"{name}.schema.json").read_text())
        jsonschema.validate(json.loads((moved / filename).read_text()), schema)
    history = moved / "history.json"
    good = history.read_bytes()
    malformed = json.loads(good)
    malformed["branches"][0]["status"] = "unknown"
    save(history, malformed)
    assert run("ovp-check", "validate", "--package", moved, expect=1)["error"]["code"] == "SCHEMA_INVALID"
    history.write_bytes(good)
    index = json.loads((moved / "segments/index.json").read_text())
    chunk = moved / "segments" / (index["meta"] + ".json")
    original_chunk = chunk.read_bytes()
    chunk.write_bytes(original_chunk + b" ")
    run("ovp-check", "validate", moved)
    assert run("ovp-check", "validate", "--package", moved, expect=1)["error"]["code"] == "HASH_MISMATCH"
    chunk.write_bytes(original_chunk)
    swapped = tmp / "swapped.json"
    batch = kit / "examples/clip-batches.json"
    jsonschema.validate(json.loads(batch.read_text()), json.loads((kit / "schemas/transaction.schema.json").read_text()))
    run("ovp-check", "apply", moved, batch, swapped)
    clips = json.loads(swapped.read_text())["sequences"]["main"]["clips"]
    assert set(clips) == {"earlier", "later"}
    assert clips["later"]["start"] == 0 and clips["later"]["sourceIn"] == {"n":4003, "d":1000}
    assert clips["earlier"]["start"] == 72 and clips["earlier"]["sourceIn"] == {"n":1, "d":1}
    ramped = tmp / "ramped.json"
    run("ovp-check", "apply", moved, kit / "examples/timewarp.json", ramped)
    assert "core.timewarp" in json.loads(ramped.read_text())["requiredFeatures"]
    refused = run("ovp-check", "apply", moved, kit / "examples/timewarp.json", ramped, expect=1)["error"]
    assert not refused["retryable"] and refused["path"] == str(ramped)
    bad = json.loads((kit / "examples/reverse.json").read_text())
    bad["operations"][0]["speed"]["d"] = 0
    invalid = save(tmp / "invalid.json", bad)
    reason = run("ovp-check", "apply", moved, invalid, tmp / "no.json", expect=1)["error"]
    assert reason["operationIndex"] == 0 and reason["path"] == "/operations/0/speed/d"
    assert "minimum" in reason["message"] and not (tmp / "no.json").exists()
    bad = json.loads((kit / "examples/timewarp.json").read_text())
    bad["operations"][0]["effect"]["params"]["rate"]["keys"][1]["value"] = 17
    save(invalid, bad)
    reason = run("ovp-check", "apply", moved, invalid, tmp / "no.json", expect=1)["error"]
    assert reason["path"] == "/operations/0/effect/params/rate/keys/1/value"
    assert "maximum" in reason["message"] and not (tmp / "no.json").exists()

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
    ramp = variant("Ramp", lambda p,s,c: p.update(json.loads(ramped.read_text())))
    frame_time = Fraction(1001, 24000)
    for doc, expected in [
        (backwards, {0: 1 + 143 * frame_time, 143: 1, 144: 1}),
        (frozen, {0: 1, 144: 1}),
        (ramp, {0: 1, 24: 1 + Fraction(169, 8) * frame_time}),
    ]:
        xml = tmp / (doc.name + ".fcpxml")
        losses = run("ovp", "interchange", "export", doc, "--format", "fcpxml", "--out", xml)["lossReport"]["losses"]
        assert any(loss["feature"] == "clip.retiming" for loss in losses)
        points = ElementTree.parse(xml).findall(".//asset-clip/timeMap/timept")
        times = {Fraction(pt.attrib["time"][:-1]):Fraction(pt.attrib["value"][:-1]) for pt in points}
        assert points and all(pt.attrib["interp"] == "linear" for pt in points)
        for k, seconds in expected.items():
            assert times[k * frame_time] == seconds, (doc, k, times)
    for doc, expected in [(backwards, "00:00:00:23 00:00:06:23"), (frozen, "00:00:00:23 00:00:01:00")]:
        edl = tmp / (doc.name + ".edl")
        losses = run("ovp", "interchange", "export", doc, "--format", "edl", "--out", edl)["lossReport"]["losses"]
        assert expected in edl.read_text(), edl.read_text()
        assert any(loss["feature"] == "clip.speed" for loss in losses)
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
            "packageSchemas":["collection", "history", "segment-index"],
            "refusedInvalidBranchStatus":True, "refusedCorruptChunk":True,
            "appliedPublishedRamp":True, "checkedTransactionErrorsAndNoClobber":True,
            "retimedFCPXML":["reverse","freeze","linear ramp midpoint"],
            "edlSpans":["reverse","freeze"],
            "nativeHistoryPatchesAndMediaTamper":True if APP else None,
            "nativeCreateSaveReopenAndNoOverwrite": True if APP else None,
            "upgradePreservedOriginal": True, "movedPackageWithHistory":True,
            "reverseFrames":[0,143],"frozenFrame":100,"nestedParentFrame":50,"nestedChildFrame":40,
            "mergedDisjointEdits":True,"refusedConflictingMerge":True,"refusedStaleIndex":True}


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="ovp-v5-") as work:
        report = verify(Path(work))
    save(ROOT / "reports/v5.json", report)
    print(json.dumps(report))
