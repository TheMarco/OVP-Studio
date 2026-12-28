"""Exercise the native Linux editor in a private X11 session and a disposable profile."""
import json
import os
import select
import struct
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import wave

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def wait_for(what, func, seconds=20):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            value = func()
            if value:
                return value
        except (GLib.Error, FileNotFoundError, json.JSONDecodeError):
            pass
        time.sleep(0.2)
    raise RuntimeError("Timed out waiting for " + what)


def nodes(root):
    yield root
    for i in range(root.get_child_count()):
        child = root.get_child_at_index(i)
        if child:
            yield from nodes(child)

def has_text(root, part):
    for item in nodes(root):
        if part in (item.get_name() or ""):
            return True
        if "Text" in item.get_interfaces() and part in Atspi.Text.get_text(item, 0, -1):
            return True
    return False


class Editor:
    def __init__(self, folder, tmp):
        self.folder, self.tmp = folder, tmp
        self.project = tmp / "data/org.ovp.studio/ovp-studio-demo-5/project.json"
        runtime = tmp / "run"
        runtime.mkdir(mode=0o700)
        self.env = dict(os.environ, OVP_COMPOSITOR="cpu", HOME=str(tmp), TMPDIR=str(tmp),
                        XDG_RUNTIME_DIR=str(runtime),
                        XDG_DATA_HOME=str(tmp / "data"), XDG_CACHE_HOME=str(tmp / "cache"),
                        XDG_CONFIG_HOME=str(tmp / "config"))
        self.app = subprocess.Popen([folder / "ovp-desktop"], env=self.env, cwd=tmp)

    def ready(self):
        def application():
            assert self.app.poll() is None, "editor exited before its window opened"
            desktop = Atspi.get_desktop(0)
            for i in range(desktop.get_child_count()):
                obj = desktop.get_child_at_index(i)
                if obj and obj.get_process_id() == self.app.pid:
                    return obj
        self.window = wait_for("test editor", application, 25)
        self.click("Open Demo")
        self.named("Import Media", "push button")
        wait_for("demo project", self.snapshot, 35)
        self.wid = subprocess.check_output(["xdotool", "search", "--onlyvisible", "--pid",
                                            str(self.app.pid), "--name", "OVP Studio"], text=True).splitlines()[0]

    def snapshot(self):
        return json.loads(self.project.read_text(encoding="utf8"))

    def find(self, name, role, root=None):
        return next((n for n in nodes(root or self.window)
                     if n.get_role_name() == role and n.get_name() == name), None)

    def named(self, name, role, root=None):
        try:
            return wait_for(role + " " + name, lambda: self.find(name, role, root))
        except RuntimeError:
            self.describe_controls(root)
            raise

    def describe_controls(self, root=None):
        # Only called in the disposable test session. Keep CI failures actionable
        # when WebKit changes the AT-SPI role for a control.
        controls = [(n.get_role_name(), n.get_name()) for n in nodes(root or self.window)
                    if n.get_name() and "Action" in n.get_interfaces()]
        print("Editor controls:", controls[:80], flush=True)

    def activate(self, name):
        # WebKit can expose a button with aria-haspopup as a menu button.
        # Require the exact accessible name and an invokable AT-SPI action.
        def match():
            return next((n for n in nodes(self.window) if n.get_name() == name
                         and "Action" in n.get_interfaces() and n.get_n_actions() > 0), None)
        try:
            control = wait_for("action " + name, match)
        except RuntimeError:
            self.describe_controls()
            raise
        print("Activating", name, "as", control.get_role_name(), flush=True)
        assert control.do_action(0), name

    def click(self, name, root=None, role="push button"):
        button = self.named(name, role, root)
        assert button.do_action(0), name

    def keys(self, *keys):
        subprocess.run(["xdotool", "windowfocus", "--sync", self.wid], check=True)
        focused = subprocess.check_output(["xdotool", "getwindowfocus", "getwindowpid"], text=True)
        assert int(focused) == self.app.pid, "Editor lost focus"
        subprocess.run(["xdotool", "key", "--delay", "150", *keys], check=True)

    def fill(self, name, value):
        field = self.named(name, "entry")
        subprocess.run(["xdotool", "windowfocus", "--sync", self.wid], check=True)
        assert field.grab_focus()
        time.sleep(.15)
        focused = subprocess.check_output(["xdotool", "getwindowfocus", "getwindowpid"], text=True)
        assert int(focused) == self.app.pid, "Editor lost focus"
        subprocess.run(["xdotool", "key", "ctrl+a", "type", "--delay", "3", value], check=True)
        wait_for("entered " + name, lambda: Atspi.Text.get_text(field, 0, -1) == value, 4)

    def close(self):
        self.app.terminate()
        self.app.wait(timeout=10)


def write_sound(path, frames=48000):
    with wave.open(str(path), "wb") as file:
        file.setparams((2, 2, 48000, 0, "NONE", ""))
        file.writeframes(b"\0" * frames * 4)


def about_navigation(ui):
    before = ui.snapshot()["revision"]
    ui.activate("About OVP Studio")
    panel = ui.named("About OVP Studio", "dialog")
    # Repeated Escape can produce a non-cancelable native dialog close.
    # It should still go back one page until the overview is visible.
    for page in ("Credits", "License", "Credits"):
        ui.click(page, panel)
        ui.named("Back", "push button", panel)
        ui.keys("Escape")
        ui.named("Credits", "push button", panel)
    ui.keys("Escape")
    wait_for("About panel to close", lambda: not ui.find("About OVP Studio", "dialog"))
    assert ui.snapshot()["revision"] == before


def linked_edit(ui):
    before = ui.snapshot()
    original = before["sequences"]["main"]["clips"]

    def at_revision(delta):
        expected = before["revision"] + delta
        wait_for(f"revision {expected}", lambda: ui.snapshot()["revision"] == expected)
        wait_for("editor refresh", lambda: has_text(ui.window, f"rev r{expected}"))
        return ui.snapshot()["sequences"]["main"]["clips"]

    def select(frames):
        clip = ui.named(f"Opening shot on Picture, {frames} frames", "toggle button")
        assert clip.do_action(0)
        wait_for("selection", lambda: clip.get_state_set().contains(Atspi.StateType.PRESSED))

    def timecode():
        counter = ui.find("Current timecode", "panel")
        return counter and Atspi.Text.get_text(counter, 0, -1)

    select(144)
    ui.keys("shift+Left", "shift+Left", "shift+Left")
    wait_for("start", lambda: timecode() == "00:00:00:00")
    ui.keys("shift+Right", "shift+Right", "shift+Right", "shift+Right")
    wait_for("f40", lambda: timecode() == "00:00:01:16")
    ui.click("Split at Playhead (B)")
    split = at_revision(1)
    added = split.keys() - original.keys()
    assert len(added) == 2 and len({split[k]["linkGroup"] for k in added}) == 1
    assert split["c1"]["linkGroup"] == split["a_c1"]["linkGroup"] != split[next(iter(added))]["linkGroup"]
    assert split["c1"]["length"] == 40 and split["a_c1"]["length"] == 80080
    select(104)
    ui.click("Remove")
    kept = at_revision(2)
    assert kept.keys() == original.keys()
    assert kept["c1"] == split["c1"] and kept["a_c1"] == split["a_c1"]
    assert kept["c2"]["start"] == 40 and kept["a_c2"]["start"] == 80080
    for revision, key, expected in [(3, "ctrl+z", split), (4, "ctrl+shift+z", kept),
                                    (5, "ctrl+z", split), (6, "ctrl+z", original)]:
        ui.keys(key)
        assert at_revision(revision) == expected
    print("Split, removed one linked pair, checked ripple and restored all clips with undo/redo.", flush=True)


def shader_authoring(ui):
    # Aurora supplies transparent artwork. Applying it to the selected shot
    # directly would replace the picture instead of layering it above the shot.
    before = ui.snapshot()["sequences"]["main"]["clips"]
    shot = ui.named("Opening shot on Picture, 144 frames", "toggle button")
    if not shot.get_state_set().contains(Atspi.StateType.PRESSED):
        assert shot.do_action(0)
    wait_for("shot selected", lambda: shot.get_state_set().contains(Atspi.StateType.PRESSED))
    ui.click("Motion", role="page tab")
    ui.click("Shader Studio")
    ui.fill("Search shaders", "Aurora")
    wait_for("filtered shader list", lambda: not has_text(ui.window, "Prism Echo"))
    ui.click("Open")
    wait_for("overlay controls", lambda: has_text(ui.window, "Aurora v1"))
    ui.click("Add layer")

    def new_layer():
        clips = ui.snapshot()["sequences"]["main"]["clips"]
        return clips if len(clips) == len(before) + 1 else None

    clips = wait_for("new overlay layer", new_layer)
    assert all(clips[k] == v for k, v in before.items())
    overlay = clips[next(iter(clips.keys() - before.keys()))]
    assert overlay["source"]["kind"] == "generator" and overlay["name"] == "Aurora"
    ui.named("Update effect", "push button")
    print("Placed Aurora above the selected shot and kept all original clips intact.", flush=True)

    # The UI must let the engine see conflicting fields, including pasted
    # package text. Both paths should recover without closing the editor.
    ui.click("Create", role="toggle button")
    bad = '{"name":"First","name":"Second","type":"effect","version":"1.0.0"}'
    good = '{"name":"One copy","type":"effect","version":"1.0.0"}'
    ui.fill("Manifest (JSON)", bad)
    ui.click("Validate")
    wait_for("duplicate draft key", lambda: has_text(ui.window, "duplicate key"))
    ui.fill("Manifest (JSON)", good)
    ui.click("Preview")
    ui.named("Draft preview", "image")

    ui.click("Review", role="toggle button")
    for manifest in (bad, good):
        text = '{"manifest":' + manifest + ',"source":"vec4 effect(vec2 uv){return source(uv);}"}'
        ui.fill("Or paste one-file package JSON", text)
        ui.click("Review pasted JSON")
        if manifest == bad:
            wait_for("duplicate package key", lambda: has_text(ui.window, "duplicate key"))
        else:
            ui.named("Package preview", "image")
    assert not list(ui.tmp.rglob("*.ovpshader"))
    ui.click("I reviewed this package", role="check box")
    ui.click("Install…")
    alert = ui.named("Information", "alert")
    wait_for("package confirmation", lambda: has_text(alert, "One copy"), 6)
    ui.click("OK", alert)
    installed = wait_for("approved package", lambda: list(ui.tmp.rglob("*.ovpshader")))
    assert len(installed) == 1 and json.loads(installed[0].read_text())["manifest"]["name"] == "One copy"
    ui.click("Close Shader Studio")
    print("Rejected duplicate fields and previewed and installed the corrected shader.", flush=True)


def editor_import(ui):
    path = ui.tmp / "Interview #03.wav"
    write_sound(path)
    ui.click("Import Media")
    dialog = ui.named("Import Media", "dialog")
    ui.fill("Media file", str(path))
    asset_id = "a_Interview_03"
    field = ui.named("Asset ID", "entry")
    wait_for("automatic asset ID", lambda: Atspi.Text.get_text(field, 0, -1) == asset_id)
    ui.click("Import", dialog)
    wait_for("import commit", lambda: ui.snapshot()["assets"].get(asset_id))
    ui.named("MEDIA BIN (3)", "heading")
    assert (ui.project.parent / "media" / path.name).read_bytes() == path.read_bytes()
    print("Imported real WAV through editor and confirmed the project copy.", flush=True)
    # The next camera card reuses the same file name.
    other = ui.tmp / "Card B" / path.name
    other.parent.mkdir()
    write_sound(other, 24000)
    ui.click("Import Media")
    dialog = ui.named("Import Media", "dialog")
    bad = ui.tmp / "Incomplete.mov"
    bad.write_bytes(b"camera disconnected")
    ui.fill("Media file", str(bad))
    ui.click("Import", dialog)
    wait_for("actionable error", lambda: has_text(dialog, "could not read"))
    assert not (ui.project.parent / "media" / bad.name).exists()
    ui.fill("Media file", str(other))
    field = ui.named("Asset ID", "entry")
    wait_for("unique ID", lambda: Atspi.Text.get_text(field, 0, -1) == asset_id + "_2")
    ui.click("Import", dialog)
    wait_for("second import", lambda: ui.snapshot()["assets"].get(asset_id + "_2"))
    ui.named("MEDIA BIN (4)", "heading")
    assert (ui.project.parent / "media" / "Interview #03-2.wav").read_bytes() == other.read_bytes()
    assert (ui.project.parent / "media" / path.name).read_bytes() == path.read_bytes()
    print("Retried a broken import, preserved two takes with identical filenames.", flush=True)


def relay_edit(ui):
    with subprocess.Popen([ui.folder / "ovp-mcp", "--stdio"], env=ui.env, cwd=ui.tmp,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf8") as relay:
        serial = 0

        def rpc(method, params, approve=False):
            nonlocal serial
            serial += 1
            print(json.dumps(dict(jsonrpc="2.0", id=serial, method=method, params=params)),
                  file=relay.stdin, flush=True)
            if approve:
                # The first call can arrive during startup. Wait for this client's
                # actual dialog, not a delay, and answer it exactly once.
                dialog = ui.named("Allow project access?", "dialog")
                wait_for("requesting agent", lambda: has_text(dialog, "OVP test editor wants to work on"), 6)
                ui.click("Allow", dialog)
            assert select.select([relay.stdout], [], [], 50)[0], "Relay did not respond to " + method
            response = json.loads(relay.stdout.readline())
            assert response.get("id") == serial and "result" in response, str(response)[:200]
            return response["result"]

        def call(name, **args):
            result = rpc("tools/call", dict(name=name, arguments=args))
            assert not result.get("isError"), (name, str(result)[:200])
            return result["structuredContent"]

        rpc("initialize", dict(clientInfo=dict(name="OVP test editor", version="1"),
                               protocolVersion="2025-06-18", capabilities={}))
        first = rpc("tools/call", dict(name="project_inspect", arguments={}), approve=True)
        assert not first.get("isError"), str(first)[:260]
        before = first["structuredContent"]
        doc = ui.snapshot()
        assert (before["revision"], before["projectId"]) == (doc["revision"], doc["projectId"])

        sound = ui.tmp / "Remote field tape #1.wav"
        write_sound(sound, 32000)
        job = call("media_import", projectId=before["projectId"], files=[str(sound)])
        assert job["status"] == "awaitingApproval"
        assert call("media_list")["total"] == len(doc["assets"])
        dialog = ui.named("Review media import", "dialog")
        wait_for("requested media path", lambda: has_text(dialog, str(sound)), 6)
        ui.click("Import files", dialog)

        def finished():
            status = call("media_import_status", requestId=job["requestId"])
            assert status["status"] in ("awaitingApproval", "importing", "complete"), status
            return status if status["status"] == "complete" else None

        receipt = wait_for("approved agent import", finished)
        assert receipt["added"] == 1 and receipt["revision"] == before["revision"] + 1
        ui.named("MEDIA BIN (5)", "heading")
        assert call("media_list")["total"] == 5
        print("Approved a separate agent file request. Agent and editor agree on five assets.", flush=True)
        context = dict(projectId=before["projectId"], branchId="main")
        plugins = call("shader_list", **context)["report"]["plugins"]
        shader = next(p for p in plugins if p["builtin"] and p["manifest"]["name"] == "Halftone")
        target = dict(**context, hash=shader["hash"], clipId="c1")
        draft = call("shader_apply", **target)
        tx = draft["transaction"]
        call("project_validate", transaction=tx)
        stage = call("proposal_stage", runId="ui_edit", proposalId="print_look", transaction=tx)
        assert stage["status"] == "pending"
        assert call("project_inspect")["revision"] == receipt["revision"]
        ui.click("Agent Review (1 pending)")
        ui.click("Review & Inspect")
        ui.click("Approve & Commit")
        wait_for("approved shader", lambda: ui.snapshot()["revision"] == receipt["revision"] + 1)
        current = ui.snapshot()
        effect = current["sequences"]["main"]["clips"]["c1"]["effects"][draft["report"]["effectId"]]
        assert effect["packageHash"] == shader["hash"]
        assert call("project_inspect")["revision"] == current["revision"]
        print("Reviewed and committed a staged Halftone effect in the running editor.", flush=True)


def editor_photo(ui):
    path = ui.tmp / "Portrait #06.jpg"
    raw = subprocess.check_output([
        "ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=160x96",
        "-frames:v", "1", "-pix_fmt", "yuvj444p", "-q:v", "3", "-f", "image2pipe",
        "-vcodec", "mjpeg", "-"])
    # A landscape JPEG with the camera's EXIF "rotate 90 clockwise" tag.
    exif = b"Exif\0\0II" + struct.pack("<HIHHHIHHI", 42, 8, 1, 274, 3, 1, 6, 0, 0)
    path.write_bytes(raw[:2] + b"\xff\xe1" + struct.pack(">H", len(exif) + 2) + exif + raw[2:])
    ui.click("Import Media")
    dialog = ui.named("Import Media", "dialog")
    ui.fill("Media file", str(path))
    asset_id = "a_Portrait_06"
    field = ui.named("Asset ID", "entry")
    wait_for("suggested photo ID", lambda: Atspi.Text.get_text(field, 0, -1) == asset_id)
    ui.click("Import", dialog)
    asset = wait_for("photo import", lambda: ui.snapshot()["assets"].get(asset_id))
    wait_for("portrait in Media bin", lambda: has_text(ui.window, "96×160 srgb/rgb/full (Still)"))
    assert not has_text(ui.window, "undefined Hz")
    ui.click(f"Append {asset['name']} ({asset_id}) to timeline")

    def placed():
        clips = ui.snapshot()["sequences"]["main"]["clips"].values()
        return next((c for c in clips if c["source"].get("assetId") == asset_id), None)

    clip = wait_for("photo on Picture", placed)
    fps = ui.snapshot()["sequences"]["main"]["fps"]
    assert clip["length"] == (5 * fps["n"] + fps["d"] - 1) // fps["d"]
    ui.keys("ctrl+z")
    wait_for("photo undo", lambda: not placed())
    ui.keys("ctrl+shift+z")
    wait_for("photo redo", placed)
    print("Placed, undid and restored a five-second portrait photo.", flush=True)


def private_take(ui):
    main = ui.snapshot()
    size = len(main["assets"])
    # Revisions are allocated across the journal. The new draft starts
    # at the main head, followed by one import and one placement.
    placed_revision = f"rev r{main['revision'] + 2}"
    path = ui.tmp / "Private Take #4.wav"
    write_sound(path, 36000)
    ui.click("Cuts", role="page tab")
    ui.click("New Alternate Cut…")
    dialog = ui.named("New Alternate Cut", "dialog")
    ui.fill("Cut name", "alt_take")
    ui.click("Create Cut", dialog)
    ui.named("alt_take", "push button")
    ui.click("Import Media")
    dialog = ui.named("Import Media", "dialog")
    ui.fill("Media file", str(path))
    field = ui.named("Asset ID", "entry")
    take = "a_Private_Take_4"
    wait_for("private take ID", lambda: Atspi.Text.get_text(field, 0, -1) == take)
    ui.click("Import", dialog)
    ui.named(f"MEDIA BIN ({size + 1})", "heading")
    assert ui.snapshot() == main
    append = f"Append {path.name} ({take}) to timeline"
    ui.click(append)
    wait_for("placing take on draft", lambda: has_text(ui.window, placed_revision))
    ui.click("Original Cut")
    ui.named(f"MEDIA BIN ({size})", "heading")
    assert not ui.find(append, "push button")
    ui.click("alt_take")
    ui.named(append, "push button")
    assert ui.snapshot() == main
    wait_for("draft revision restored", lambda: has_text(ui.window, placed_revision))
    ui.click("Merge into Original Cut")
    ui.named("Approve & Commit", "push button")
    assert ui.snapshot() == main
    ui.click("Cuts", role="page tab")
    ui.click("alt_take")
    ui.click("Agent Review (1 pending)")
    ui.named("Review on Original Cut", "push button")
    assert not ui.find("Approve & Commit", "push button")
    ui.click("Review on Original Cut")
    ui.click("Review & Inspect")
    ui.click("Approve & Commit")
    wait_for("merge committed", lambda: take in ui.snapshot()["assets"])
    merged = ui.snapshot()
    assert len(merged["assets"]) == size + 1
    assert sum(c["source"].get("assetId") == take
               for c in merged["sequences"]["main"]["clips"].values()) == 1
    for action, expected in (("ctrl+z", main), ("ctrl+shift+z", merged)):
        ui.named(f"MEDIA BIN ({len(ui.snapshot()['assets'])})", "heading")
        ui.keys(action)
        wait_for("merge history", lambda: ui.snapshot()["assets"] == expected["assets"])
        assert ui.snapshot()["sequences"] == expected["sequences"]
    print("Kept a take private, reviewed it on main, committed it, then verified undo and redo.", flush=True)


def transfer_history(ui):
    # GTK uses its own windows. Only send keys to a dialog belonging to the test editor.
    def dialog_input(title, *args):
        def dialog_id():
            out = subprocess.run(["xdotool", "search", "--onlyvisible", "--all", "--pid",
                                  str(ui.app.pid), "--name", "^" + title + "$"],
                                 capture_output=True, text=True)
            return next((i for i in out.stdout.splitlines() if i.isdecimal() and i != ui.wid), None)
        wid = wait_for(title, dialog_id)
        subprocess.run(["xdotool", "windowfocus", "--sync", wid], check=True)
        assert int(subprocess.check_output(["xdotool", "getwindowfocus", "getwindowpid"])) == ui.app.pid
        subprocess.run(["xdotool", *args], check=True)

    def collect():
        ui.click("Collect Media…")
        ui.click("Save", ui.named("Collect Project and Media", "file chooser"))
        ui.named("Include History", "push button")

    def open_copy():
        ui.click("Open Project")
        picker = ui.named("Open Project", "file chooser")
        dialog_input("Open Project", "key", "alt+Home")
        row = ui.named(package.name, "table cell", picker)
        rect = Atspi.Component.get_extents(row, Atspi.CoordType.SCREEN)
        assert rect.x > 0 and rect.width > 0
        dialog_input("Open Project", "mousemove", str(rect.x + 15), str(rect.y + rect.height // 2), "click", "1")
        wait_for("project folder selection", lambda: row.get_state_set().contains(Atspi.StateType.SELECTED))
        ui.click("Open", picker)
        ui.named("Restore History", "push button")

    before = ui.snapshot()
    assert "a_Private_Take_4" in before["assets"]
    journals = set(ui.tmp.rglob("journal.sqlite"))
    package = ui.tmp / "Project Copy.ovp"
    collect()
    dialog_input("Collect Project and Media", "key", "Escape")
    wait_for("cancel collection", lambda: not ui.find("Include History", "push button"))
    assert not package.exists()
    collect()
    ui.click("Include History")
    wait_for("collected history", (package / "history.json").is_file)
    document = package / "project.json"
    initial = document.read_bytes()
    open_copy()
    dialog_input("Open Project", "key", "Escape")
    wait_for("cancel restore", lambda: not ui.find("Restore History", "push button"))
    assert ui.snapshot() == before and document.read_bytes() == initial
    assert set(ui.tmp.rglob("journal.sqlite")) == journals
    open_copy()
    ui.click("Restore History")
    wait_for("opened transfer", lambda: has_text(ui.window, str(package)))
    ui.named(f"MEDIA BIN ({len(before['assets'])})", "heading")
    # The collected copy shares a project ID and title with the demo. The
    # status bar should follow the active folder and undo must affect only it.
    ui.keys("ctrl+shift+Tab")
    wait_for("original tab", lambda: has_text(ui.window, str(ui.project.parent)))
    ui.keys("ctrl+Tab")
    wait_for("copy tab", lambda: has_text(ui.window, str(package)))
    ui.keys("ctrl+z")
    wait_for("undo in copy", lambda: "a_Private_Take_4" not in json.loads(document.read_text())["assets"])
    assert ui.snapshot() == before
    def copied_sequence():
        return json.loads(document.read_text())["sequences"]["main"]
    original = copied_sequence()
    ui.click("Project Settings")
    settings = ui.named("Project Settings", "dialog")
    ui.click("Swap width and height", settings)
    ui.click("Apply Settings", settings)
    wait_for("portrait copy", lambda: copied_sequence()["width"] == original["height"])
    assert copied_sequence()["height"] == original["width"]
    assert ui.snapshot() == before
    ui.click("Undo")
    wait_for("undo canvas change", lambda: copied_sequence() == original)
    ui.keys("ctrl+w")
    wait_for("close copy", lambda: has_text(ui.window, str(ui.project.parent)))
    assert ui.snapshot() == before
    print("Cancelled collection and first open, restored history, then undid the merge only in the copy.", flush=True)


def editor_export(ui):
    master = ui.tmp / "Checked master #1.mp4"
    ui.click("Export Master…")
    dialog = ui.named("Checked Master & Interchange Export", "dialog")
    ui.fill("Save master to", str(master))
    ui.click("Save master as…", dialog)
    ui.click("Save", ui.named("Export master", "file chooser"))
    wait_for("master publication", master.is_file, 100)
    streams = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-count_frames", "-show_entries",
        "stream=codec_name,nb_read_frames,sample_rate,duration", "-of", "json", master]))["streams"]
    video = next(s for s in streams if s["codec_name"] == "h264")
    audio = next(s for s in streams if s["codec_name"] == "aac")
    assert int(video["nb_read_frames"]) == 360 and int(audio["sample_rate"]) == 48000
    assert abs(float(video["duration"]) - float(audio["duration"])) < .025
    ui.click("Close dialog", dialog)
    print("Decoded 360 video frames and matching 48 kHz audio from the editor export.", flush=True)


if __name__ == "__main__":
    if os.environ.get("GITHUB_ACTIONS") != "true" or sys.platform != "linux":
        raise SystemExit("Run only on a disposable GitHub Actions Linux desktop.")
    Atspi.init()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as directory:
        ui = Editor(Path(sys.argv[1]).resolve(), Path(directory))
        try:
            ui.ready()
            about_navigation(ui)
            linked_edit(ui)
            editor_import(ui)
            relay_edit(ui)
            editor_export(ui)
            shader_authoring(ui)
            editor_photo(ui)
            private_take(ui)
            transfer_history(ui)
        finally:
            ui.close()
