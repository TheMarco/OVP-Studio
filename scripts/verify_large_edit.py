"""Measure the same commit and snapshot ABI used by Studio. Excludes Swift view work."""
import ctypes as c
import json
import math
import os
from pathlib import Path
import shutil
import tempfile
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
APP = Path(os.environ.get("OVP_TEST_APP", ROOT / "apps/macos/dist/OVP Studio.app"))
FIXTURE = ROOT / "OVP-Developer-Kit-v5/examples"


def measure(directory):
    lib = c.CDLL(str(APP / "Contents/Frameworks/libovp_engine.dylib"))
    lib.ovp_engine_create.restype = c.c_void_p
    lib.ovp_engine_destroy.argtypes = [c.c_void_p]
    lib.ovp_string_free.argtypes = [c.c_void_p]
    engine = lib.ovp_engine_create()
    if not engine:
        raise RuntimeError("Studio engine failed to initialize")

    def call(fn, arg):
        fn.argtypes = [c.c_void_p, c.c_char_p]
        fn.restype = c.c_void_p
        start = perf_counter()
        ptr = fn(engine, arg.encode())
        if not ptr:
            raise RuntimeError("No result from engine")
        try:
            reply = c.string_at(ptr)
        finally:
            lib.ovp_string_free(ptr)
        elapsed = (perf_counter() - start) * 1e3
        envelope = json.loads(reply)
        if not envelope["ok"]:
            raise RuntimeError(envelope["error"])
        return elapsed, envelope["data"]

    try:
        cold, _ = call(lib.ovp_open_project_json, str(directory))
        commit, snapshot = [], []
        tx = json.loads((FIXTURE / "trim.json").read_text())
        for i in range(21):
            key = f"c{(i * 7919) % 10000}"
            title = f"Renamed shot {i}"
            tx.update(baseRevision=i, transactionId=f"edit{i}", description=title,
                      operations=[dict(op="clip.rename", sequenceId="main", clipId=key, name=title)])
            ms, receipt = call(lib.ovp_commit_tx_json, json.dumps(tx))
            commit.append(ms)
            ms, project = call(lib.ovp_snapshot_json, "main")
            snapshot.append(ms)
            assert receipt["revision"] == project["revision"] == i + 1
            clips = project["sequences"]["main"]["clips"]
            assert len(clips) == 10000 and clips[key]["name"] == title

        def warm_p95(data):
            return sorted(data[1:])[math.ceil((len(data) - 1) * .95) - 1]

        return dict(schemaVersion="5.0.0-draft.1", clips=10000, frames=86314, fps="24000/1001", coldOpenMs=cold,
                    firstCommitMs=commit[0], firstSnapshotMs=snapshot[0], warmIterations=len(commit)-1,
                    warmCommitP95Ms=warm_p95(commit), warmSnapshotP95Ms=warm_p95(snapshot),
                    scope="Packaged ABI through response bytes. Excludes UI scheduling, JSON decoding and drawing.")
    finally:
        lib.ovp_engine_destroy(engine)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        shutil.copytree(FIXTURE / "media", root / "media")
        project = json.loads((FIXTURE / "project.json").read_text())
        seq = project["sequences"]["main"]
        clip = seq["clips"].pop("opening")
        for i in range(10000):
            first = i * 86314 // 10000
            seq["clips"][f"c{i}"] = dict(clip, start=first, length=(i+1)*86314//10000 - first)
        (root / "project.json").write_text(json.dumps(project))
        report = json.dumps(measure(root), indent=2) + "\n"
        (ROOT / "reports/large-edit-v5.json").write_text(report)
        print(report)
