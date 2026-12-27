#!/usr/bin/env python3
"""Cut real footage through MCP, review locally and verify the exported pixels and audio.

Use OVP_TEST_APP for a macOS bundle or OVP_TEST_BIN_DIR for a macOS/Linux
directory containing ovp, ovp-mcp and the engine library. No client setup,
persistent grants or changes to the user's shader library are required.
Windows uses a disposable GitHub-hosted runner because its known folders
are independent of HOME. Test the extracted executables with the matching
engine DLL built for local approval calls.
"""
from array import array
import base64
import ctypes as c
import json
import os
from pathlib import Path
from queue import Empty, SimpleQueue
from threading import Thread
import subprocess
import sys
import tempfile
from contextlib import contextmanager
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
WINDOWS = sys.platform == "win32"
EXE = ".exe" if WINDOWS else ""
APP = os.getenv("OVP_TEST_APP")
BIN = (Path(APP) / "Contents/MacOS" if APP else
       Path(os.getenv("OVP_TEST_BIN_DIR", ROOT / "target/release"))).resolve()
if WINDOWS:
    LIB = ROOT / "target/release/ovp_engine.dll"
else:
    LIB = (Path(APP) / "Contents/Frameworks/libovp_engine.dylib" if APP else
           BIN / ("libovp_engine.so" if sys.platform == "linux" else "libovp_engine.dylib"))


def run(tool, *args, stdin=None):
    binary = BIN / (tool + EXE)
    cmd = [binary if binary.is_file() else tool, *args]
    result = subprocess.run(cmd, capture_output=True, input=stdin, timeout=240)
    if result.returncode:
        raise RuntimeError(f"{tool} {args[:3]}: {result.stderr[:500]!r} {result.stdout[:300]!r}")
    return result.stdout


def cli(*args, **kwargs):
    return json.loads(run("ovp", *args, **kwargs))


@contextmanager
def editor(project):
    """Use the packaged engine to perform the local editor's side of review."""
    lib = c.CDLL(str(LIB))
    lib.ovp_engine_create.restype = c.c_void_p
    for release in [lib.ovp_string_free, lib.ovp_engine_destroy]:
        release.argtypes = [c.c_void_p]
        release.restype = None
    engine = lib.ovp_engine_create()
    assert engine

    def invoke(fn, *params, reject=None):
        types = {bytes: c.c_char_p, int: c.c_int64, bool: c.c_bool}
        fn.argtypes = [c.c_void_p] + [types[type(p)] for p in params]
        fn.restype = c.c_void_p
        ptr = fn(engine, *params)
        assert ptr
        try:
            result = json.loads(c.string_at(ptr))
        finally:
            lib.ovp_string_free(ptr)
        if reject:
            assert not result["ok"] and result["error"]["code"] == reject, str(result)[:500]
            return
        assert result["ok"], str(result)[:500]
        return result["data"]

    try:
        invoke(lib.ovp_open_project_json, os.fsencode(project))
        yield lib, invoke
    finally:
        lib.ovp_engine_destroy(engine)


def studio(project, action, **args):
    """Exercise the local editor's real install path. Agents cannot install packages."""
    with editor(project) as (lib, invoke):
        body = json.dumps({"action": action, **args}).encode()
        return invoke(lib.ovp_studio_request_json, body, b"main")["report"]


@contextmanager
def agent(project):
    """Reconnect at each revision, as independent clients do after local review."""
    proc = subprocess.Popen([BIN / ("ovp-mcp" + EXE), "--project", project, "--ephemeral-agent", "shadercheck"],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")
    serial = 0
    # Windows select() cannot poll a subprocess pipe. Consume replies on
    # one reader thread and keep the same bounded RPC timeout everywhere.
    replies = SimpleQueue()

    def read_replies():
        try:
            for line in proc.stdout:
                replies.put(line)
        finally:
            replies.put(None)

    reader = Thread(target=read_replies, daemon=True)
    reader.start()

    def rpc(method, params):
        nonlocal serial
        serial += 1
        message = dict(jsonrpc="2.0", id=serial, method=method, params=params)
        print(json.dumps(message), file=proc.stdin, flush=True)
        try:
            line = replies.get(timeout=60)
        except Empty as exc:
            raise TimeoutError(f"{method} timed out") from exc
        assert line, f"Unexpected EOF during {method}, status {proc.poll()}"
        data = json.loads(line)
        assert data["id"] == serial and "result" in data, str(data)[:400]
        return data["result"]

    def call(name, /, fail=False, **args):
        if name not in ("proposal_stage", "project_validate"):
            args.update(projectId="film", branchId="main")
        result = rpc("tools/call", dict(name=name, arguments=args))
        assert result.get("isError", False) == fail, (name, str(result)[:400])
        if fail:
            return json.loads(result["content"][0]["text"])
        if name == "shader_preview":
            image = result["content"][0]
            assert image["type"] == "image" and image["mimeType"] == "image/png"
            assert image["data"] == result["structuredContent"]["report"]["png"]
            assert base64.b64decode(image["data"]).startswith(b"\x89PNG\r\n\x1a\n")
        return result["structuredContent"]

    try:
        rpc("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                              clientInfo=dict(name="OVP QA", version="1")))
        tools = {t["name"] for t in rpc("tools/list", {})["tools"]}
        assert {"shader_validate", "shader_submit", "shader_remove", "shader_apply",
                "shader_list", "shader_preview"} <= tools
        assert tools.isdisjoint({"proposal_decide", "shader_install", "shader_import", "shader_export"})
        yield call
    finally:
        proc.stdin.close()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        reader.join(timeout=5)
        proc.stdout.close()


def stage(call, name, result):
    tx = result["transaction"]
    call("project_validate", transaction=tx)
    proposal = call("proposal_stage", runId="qa_" + name, proposalId=name, transaction=tx)
    assert proposal["status"] == "pending"
    return result["report"]


def approve(project, name):
    def review(op, **args):
        body = dict(projectId="film", branchId="main", proposalId=name, **args)
        return cli("project", "review", project, op, stdin=json.dumps(body).encode())

    proof = review("proposal_review")
    receipt = review("proposal_decide", expectedRevision=proof["expectedRevision"],
                     reviewDigest=proof["reviewDigest"], decision="accept", reason="QA sample")
    assert receipt["status"] == "accepted", str(receipt)[:300]
    print("Approved", name, "at revision", receipt["receipt"]["revision"], flush=True)


def assemble(project):
    cli("project", "init", project, "--id", "film", "--name", "Coast ☀",
        "--size", "640x360", "--fps", "24000/1001")
    with ZipFile(ROOT / "website/assets/north-atlantic.zip") as archive:
        for filename in ("coast.mp4", "portrait.mp4", "surf.wav"):
            path = project.parent / filename
            path.write_bytes(archive.read("North Atlantic.ovp/media/" + filename))
            cli("project", "import", project, path, "--asset-id", path.stem, "--copy")
    shots = [
        {"src": "coast", "start": 0, "dur": 1.5},
        {"src": "coast", "start": 1.5, "dur": 0.5, "in": 1.5},
        {"src": "portrait", "start": 2, "dur": 2, "in": 0.5},
    ]
    with agent(project) as call:
        result = call("music_video_import", edl={"main": shots}, width=640, height=360,
                      song=dict(fps=24, duration=4, song="surf.wav", bpm=120))
        stage(call, "assemble", result)
    approve(project, "assemble")


def install(project, home):
    package = {
        "manifest": {"name": "Tidal light", "type": "effect", "version": "1.0.0", "controls": {
            "amount": {"type": "slider", "min": 0, "max": 1, "default": 0.2},
            "tint": {"type": "color", "default": "#10E0B0"},
        }},
        "source": ("vec4 effect(vec2 uv) { vec4 c = source(uv);"
                   " return vec4(mix(c.rgb,tint.rgb,amount) + vec3(0.02 * audio.rms),c.a); }"),
    }
    with agent(project) as call:
        digest = call("shader_validate", package=package)["report"]["hash"]
        preview = call("shader_preview", package=package, frame=20, clipId="mv_main_0")
        submitted = call("shader_submit", package=package)["report"]
        assert not submitted["installed"] and submitted["hash"] == digest
        error = call("shader_apply", hash=digest, clipId="mv_main_0", fail=True)
        assert error["code"] == "EFFECT_UNAVAILABLE", error
        assert all(p["hash"] != digest for p in call("shader_list")["report"]["plugins"])

    # Approve the global package from a different editor-owned project. The
    # headless montage must remain independent of that editor's session.
    assert len(list(home.rglob(digest + ".ovpshader"))) == 1
    library = project.parent / "Library.ovp"
    cli("project", "init", library, "--id", "library", "--name", "Local Shader Studio")
    pending = studio(library, "shader_list")["pending"]
    assert len(pending) == 1 and pending[0]["hash"] == digest
    package = {k: pending[0][k] for k in ("source", "manifest")}
    controls = package["manifest"]["controls"]
    package["manifest"]["controls"] = dict(reversed(list(controls.items())))
    assert studio(library, "shader_install", package=package)["hash"] == digest
    assert not studio(library, "shader_list")["pending"]
    return digest, preview["report"]["png"]


def apply_effects(project, digest, draft):
    first = dict(clipId="mv_main_0", hash=digest)
    with agent(project) as call:
        plugins = call("shader_list")["report"]["plugins"]
        assert "source" not in next(p for p in plugins if p["hash"] == digest)
        assert call("shader_preview", frame=20, **first)["report"]["png"] == draft
        keys = [{"at": 0, "value": 0, "toNext": "linear"},
                {"at": 35, "value": 1, "toNext": "linear"}]
        result = call("shader_apply", params={"amount": {"keys": keys}}, **first)
        effect = stage(call, "keyframes", result)
    approve(project, "keyframes")

    builtin = {p["manifest"]["name"]: p["hash"] for p in plugins if p["builtin"]}
    with agent(project) as call:
        target = dict(**first, effectId=effect["effectId"], frame=35)
        before = call("shader_preview", **target, before=True)["report"]["png"]
        assert call("shader_preview", **target)["report"]["png"] != before
        assert call("shader_preview", **target, mix=0)["report"]["png"] == before
        wipe = call("shader_apply", clipId="mv_main_1", auxClipId="mv_main_2", hash=builtin["Ink Wipe"])
        stage(call, "wipe", wipe)
    approve(project, "wipe")
    with agent(project) as call:
        echo = call("shader_apply", clipId="mv_main_2", hash=builtin["Prism Echo"])
        stage(call, "echo", echo)
    approve(project, "echo")
    return effect["effectId"]


def verify_preview_refresh(project, home, digest):
    """Use the same client and revision through a package removal and restore."""
    package, = home.rglob(digest + ".ovpshader")
    saved = package.with_suffix(".disabled")
    revision = json.loads((project / "project.json").read_bytes())["revision"]
    with agent(project) as call:
        def preview():
            frames = []
            for name, args in (("preview_get_frame", dict(frame=20, maxWidth=320)),
                               ("preview_contact_sheet", dict(frames=[20, 49, 73]))):
                report = call(name, sequenceId="main", revision=revision, **args)
                pixels = (project / report["uri"]).read_bytes()
                assert b"\x00\x00\x00\x01sRGB" in pixels, "Missing agent preview transfer tag"
                frames.append((pixels, report["warnings"]))
            return frames

        original = preview()
        package.rename(saved)
        try:
            missing = preview()
        finally:
            saved.rename(package)
        for (pixels, _), (bypassed, warnings) in zip(original, missing):
            assert pixels != bypassed and any("unavailable" in w.lower() for w in warnings)
        assert preview() == original, "Restoring a shader must restore the original preview"
    print("Live frame and contact sheet followed shader removal and restoration.", flush=True)


def verify_exports(project):
    def export(name):
        out = project.parent / name
        report = cli("render", "export", project, "--preset", "lossless-png-mov", "--out", out)
        assert report["frames"] == 96, report
        return out

    movie = export("Coast rendered.mov")
    probe = json.loads(run("ffprobe", "-v", "error", "-of", "json", "-show_streams", "-count_frames", movie))
    video = next(s for s in probe["streams"] if s["codec_type"] == "video")
    assert (video["width"], video["height"], int(video["nb_read_frames"])) == (640, 360, 96)
    assert video["avg_frame_rate"] == "24/1"
    assert (video.get("color_primaries"), video.get("color_transfer"), video.get("color_space")) == (
        "bt709", "bt709", "gbr"
    ), video
    audio = run("ffmpeg", "-v", "error", "-i", movie, "-map", "0:a:0",
                "-ac", "2", "-ar", "48000", "-f", "f32le", "-")
    assert len(audio) == 4 * 48000 * 2 * 4 and any(audio)
    rgb = run("ffmpeg", "-v", "error", "-i", movie, "-map", "0:v:0",
              "-vf", "scale=32:18", "-pix_fmt", "rgb24", "-f", "rawvideo", "-")

    def color(frame):
        pixels = rgb[frame * 32 * 18 * 3:(frame + 1) * 32 * 18 * 3]
        return [sum(pixels[j::3]) // (32 * 18) for j in range(3)]

    # The tint peaks on the last frame of shot one and ends exactly on the cut.
    red, green, blue = color(35)
    assert red < 52 and green > 185 and blue > 125, color(35)
    assert color(0)[1] < color(17)[1] < green and color(36)[1] < color(17)[1]
    assert color(47)[0] > color(47)[1] + 10, color(47)  # portrait at the wipe endpoint

    def checksums(path):
        return run("ffmpeg", "-v", "error", "-i", path, "-map", "0", "-f", "framemd5", "-")

    assert checksums(movie) == checksums(export("Repeat.mov"))
    print("Independent exports matched all 96 frames and four seconds of stereo audio.", flush=True)


def verify_shader_copies(project, digest, first):
    """The input to copy two should be the output of copy one."""
    clip = "mv_main_0"
    target = dict(clipId=clip, hash=digest)
    with agent(project) as call:
        duplicate = call("shader_apply", **target, params={"amount": 0.95, "tint": "#FF0000"},
                         enabled=False)
        second = stage(call, "duplicate", duplicate)["effectId"]
    assert second != first
    approve(project, "duplicate")
    with agent(project) as call:
        def preview(effect, before):
            return call("shader_preview", **target, effectId=effect, frame=20,
                        before=before)["report"]["png"]

        assert preview(first, True) != preview(first, False) == preview(second, True)
        assert preview(second, True) != preview(second, False)
        update = call("shader_apply", **target, effectId=second, params={"amount": 0.75})
        stage(call, "adjust_second", update)
    approve(project, "adjust_second")
    with agent(project) as call:
        remove = call("shader_remove", clipId=clip, effectId=first)
        stage(call, "remove", remove)
    approve(project, "remove")
    saved = json.loads((project / "project.json").read_bytes())
    shot = saved["sequences"]["main"]["clips"][clip]
    assert first not in shot["effects"] and first not in shot["effectOrder"]
    remaining = shot["effects"][second]
    assert remaining["params"]["amount"] == 0.75 and remaining["enabled"] is False
    print("Independent preview, update and removal of two copies verified.", flush=True)


def verify_delayed_streams(tmp):
    """Cut by stream-local time even when picture and sound start on different clocks."""
    project = tmp / "Two cameras.ovp"
    cli("project", "init", project, "--id", "film", "--name", "Sync", "--size", "320x180", "--fps", "24")
    for i, (picture, sound) in enumerate([("0.25", "0"), ("0", "0.375")]):
        capture = tmp / f"Tape {i}.mov"
        run("ffmpeg", "-v", "error", "-itsoffset", picture, "-f", "lavfi", "-i",
            "testsrc2=size=320x180:rate=24:duration=3", "-itsoffset", sound, "-f", "lavfi",
            "-i", "sine=f=901:r=48000:d=3", "-c:v", "png", "-threads:v", "1", "-fps_mode", "passthrough",
            "-c:a", "pcm_s16le", "-ac", "2", capture)
        cli("project", "import", project, capture, "--asset-id", f"camera{i}", "--copy")

    with agent(project) as call:
        result = call("music_video_import", width=320, height=180,
                      edl={"main": [{"src": "camera0", "dur": 1},
                                    {"src": "camera0", "start": 1, "dur": 1, "in": 0.5, "rev": True}]},
                      song={"duration": 2, "fps": 24, "song": "camera1"})
        stage(call, "sync", result)
    approve(project, "sync")
    clips = json.loads((project / "project.json").read_bytes())["sequences"]["main"]["clips"]
    assert clips["mv_main_0"]["sourceIn"] == {"n": 1, "d": 4}
    assert clips["mv_main_1"]["sourceIn"] == {"n": 41, "d": 24}
    assert clips["mv_song"]["sourceIn"] == {"n": 3, "d": 8}

    movie = tmp / "Sync.mov"
    cli("render", "export", project, "--preset", "lossless-png-mov", "--out", movie)
    audio = array("h", run("ffmpeg", "-v", "error", "-i", movie, "-map", "0:a:0", "-f", "s16le", "-"))
    assert len(audio) == 2 * 96000 and min(max(audio[:4800]), max(audio[-4800:])) > 1000
    frames = video_hashes(movie)
    assert len(frames) == 48 and len(set(frames[:24])) == 24 and frames[12:24] == frames[36:][::-1]
    print("Delayed streams matched 12 mirrored frames and 96000 stereo samples.", flush=True)


def video_hashes(movie):
    hashes = run("ffmpeg", "-v", "error", "-i", movie, "-map", "0:v:0",
                 "-fps_mode", "passthrough", "-f", "framemd5", "-")
    return [line.split(b",")[-1].strip() for line in hashes.splitlines() if line and not line.startswith(b"#")]


def verify_numbered_cuts(tmp):
    """Use 24 continuous frames as the pixel oracle for a shuffled edit of the same roll."""
    project = tmp / "Numbered.ovp"
    clip = ROOT / "OVP-Developer-Kit-v4/fixture/media/numbered.mov"
    cli("project", "init", project, "--id", "film", "--name", "Numbered cuts",
        "--size", "320x180", "--fps", "24")
    cli("project", "import", project, clip, "--asset-id", "roll", "--copy")
    fps = 24000 / 1001
    order = [i * 7 % 24 for i in range(24)]
    shots = [{"src": "roll", "start": 0, "dur": 24 / fps}]
    shots.extend({"src": "roll", "start": (24 + i) / fps, "dur": 1 / fps, "in": v / fps}
                 for i, v in enumerate(order))
    shots.extend([
        {"src": "roll", "start": 48 / fps, "dur": 8 / fps, "in": 5 / fps, "rev": True},
        {"src": "roll", "start": 56 / fps, "dur": 8 / fps, "in": 2 / fps, "speed": 1.5},
    ])
    with agent(project) as call:
        result = call("music_video_import", edl={"main": shots}, width=320, height=180,
                      song=dict(fps=fps, duration=64 / fps))
        stage(call, "cuts", result)
    approve(project, "cuts")
    seq = json.loads((project / "project.json").read_bytes())["sequences"]["main"]
    assert seq["fps"] == {"n": 24000, "d": 1001}, seq["fps"]
    # A Rec.709 timeline still should open with the same brightness as the
    # contact sheet. At the original resolution the PNGs should match exactly.
    still, sheet = tmp / "Frame.png", tmp / "Sheet.png"
    cli("preview", "frame", project, "--frame", "14", "--out", still)
    cli("preview", "sheet", project, "--frames", "14", "--out", sheet)
    assert still.read_bytes() == sheet.read_bytes(), "Preview and one-tile sheet disagree"
    assert b"\x00\x00\x00\x01sRGB" in still.read_bytes(), "Missing PNG transfer tag"
    movie = tmp / "Cuts.mov"
    cli("render", "export", project, "--preset", "lossless-png-mov", "--out", movie)
    frames = video_hashes(movie)
    reference = frames[:24]
    assert len(frames) == 64 and len(set(reference)) == 24, (len(frames), len(set(reference)))
    expected = order + list(range(12, 4, -1)) + [2 + i * 3 // 2 for i in range(8)]
    for frame, source in enumerate(expected, 24):
        assert frames[frame] == reference[source], f"Frame {frame} should show source frame {source}"
    print("Numbered cuts matched at 24000/1001 including reverse and 1.5x playback.", flush=True)
    verify_protected_sources(tmp, project, clip.read_bytes())


def verify_protected_sources(tmp, project, original):
    # Every potential overwrite target here is a disposable copy. This also
    # exercises the same history after closing the editor and reopening via CLI.
    source, previous = tmp / "Alt take.mov", tmp / "Undo take.mov"
    source.write_bytes(original)
    previous.write_bytes(original)
    copied = project / "media" / source.name
    with editor(project) as (lib, invoke):
        invoke(lib.ovp_branch_create_json, b"alt", b"main")
        invoke(lib.ovp_media_import_on_branch_json, b"alt", os.fsencode(source), b"private", True)
        result = invoke(lib.ovp_media_import_json, os.fsencode(previous), b"earlier", False)
        invoke(lib.ovp_history_step_on_branch_json, b"main", False, result["receipt"]["revision"])
        current = invoke(lib.ovp_snapshot_json, b"main")
        assert "earlier" not in current["assets"] and "private" not in current["assets"]
        for path in (copied, previous):
            assert path.read_bytes() == original
            dest = os.fsencode(path)
            invoke(lib.ovp_render_export_json, b"main", b"lossless-png-mov", dest, b"main",
                   reject="INVALID_INPUT")
            invoke(lib.ovp_interchange_export_json, b"main", b"otio", dest, b"main",
                   reject="INVALID_INPUT")
            invoke(lib.ovp_bounce_audio_wav_json, b"main", 0, 12, dest, b"main",
                   reject="INVALID_INPUT")
            assert path.read_bytes() == original
    for path in (copied, previous):
        try:
            cli("preview", "frame", project, "--frame", "0", "--out", path)
        except RuntimeError as exc:
            assert "INVALID_INPUT" in str(exc), str(exc)
        else:
            raise AssertionError("A preview replaced a source in the journal")
        assert path.read_bytes() == original
    # A previous delivery with identical content is still safe to replace.
    cli("preview", "frame", project, "--frame", "1", "--out", source)
    assert source.read_bytes().startswith(b"\x89PNG")
    print("Export preserved private and undo-only sources after a restart.", flush=True)
    verify_transferred_branch(tmp, project, original)


def verify_transferred_branch(tmp, project, original):
    """Reopen a collected edit with nested private takes, then merge and save."""
    package = tmp / "Review cut Δ.ovp"
    with editor(project) as (lib, invoke):
        invoke(lib.ovp_branch_create_json, b"nested", b"alt")
        base = invoke(lib.ovp_snapshot_json, b"nested")
        invoke(lib.ovp_append_asset_json, b"nested", base["revision"], b"private")
        assert invoke(lib.ovp_collect_project_json, os.fsencode(package), True)
    media, = (package / "media").iterdir()
    assert media.read_bytes() == original, "Identical rolls should be collected once"
    assert cli("project", "restore-package-history", package)["restored"]
    with editor(package) as (lib, invoke):
        main = invoke(lib.ovp_snapshot_json, b"main")
        draft = invoke(lib.ovp_snapshot_json, b"nested")
        assert "private" not in main["assets"] and "private" in draft["assets"]
        assert (package / draft["assets"]["private"]["uri"]) == media
        assert not invoke(lib.ovp_proposal_list_json, b"main"), "Approvals must not transfer"
        pid = b"merge_restored"
        invoke(lib.ovp_branch_stage_merge_json, b"nested", b"main", pid, b"restored_run")
        review = invoke(lib.ovp_proposal_review_json, pid)
        assert invoke(lib.ovp_snapshot_json, b"main") == main
        invoke(lib.ovp_proposal_decide_json, pid, review["expectedRevision"],
               review["reviewDigest"].encode(), b"accept", b"Reviewed here")
        merged = invoke(lib.ovp_snapshot_json, b"main")
        assert merged["sequences"] == draft["sequences"] and merged["assets"] == draft["assets"]
        for redo, expected in [(False, main), (True, merged)]:
            current = invoke(lib.ovp_snapshot_json, b"main")
            invoke(lib.ovp_history_step_on_branch_json, b"main", redo, current["revision"])
            saved = invoke(lib.ovp_snapshot_json, b"main")
            assert saved["assets"] == expected["assets"] and saved["sequences"] == expected["sequences"]
    assert json.loads((package / "project.json").read_bytes()) == saved
    assert cli("project", "verify-package", package)["revision"] == saved["revision"]
    print("Restored a nested draft, approved it locally, saved, undid and redid the merged cut.", flush=True)


def verify(tmp):
    home = tmp / "profile"
    home.mkdir()
    os.environ.update(HOME=str(home), XDG_DATA_HOME=str(home / "data"), XDG_CACHE_HOME=str(home / "cache"))
    os.environ.pop("OVP_PAIRING_ID", None)
    library_root = home
    if WINDOWS:
        if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
            raise SystemExit("Only run the Windows install check on a disposable GitHub-hosted runner.")
        library_root = Path(os.environ["LOCALAPPDATA"]) / "OVP Studio" / "plugins"
        if any(library_root.rglob("*.ovpshader")):
            raise SystemExit("Expected an empty shader library on the test runner.")
        os.environ["PATH"] = str(BIN) + os.pathsep + os.environ["PATH"]
    verify_numbered_cuts(tmp)
    verify_delayed_streams(tmp)
    project = tmp / "Montage – QA.ovp"
    assemble(project)
    digest, draft = install(project, library_root)
    effect = apply_effects(project, digest, draft)
    verify_preview_refresh(project, library_root, digest)
    verify_exports(project)
    verify_shader_copies(project, digest, effect)


if __name__ == "__main__":
    if sys.platform not in ("darwin", "linux", "win32"):
        raise SystemExit("Expected a Mac, Linux or hosted Windows test runner.")
    with tempfile.TemporaryDirectory(prefix="ovp-shaders-") as directory:
        if WINDOWS:
            with os.add_dll_directory(str(BIN)):
                verify(Path(directory).resolve())
        else:
            verify(Path(directory).resolve())
