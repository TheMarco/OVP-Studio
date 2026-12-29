"""Exercise the packaged editor, webview and stdio relay on disposable CI desktops."""
import ctypes
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import wave

WINDOWS = sys.platform == "win32"


def decline(pid):
    """Send Escape only while our test editor owns the active window."""
    if WINDOWS:
        user = ctypes.WinDLL("user32")
        user.GetForegroundWindow.restype = ctypes.c_void_p
        window = user.GetForegroundWindow()
        owner = ctypes.c_ulong()
        user.GetWindowThreadProcessId(ctypes.c_void_p(window), ctypes.byref(owner))
        if owner.value != pid:
            return False
        user.keybd_event(0x1B, 0, 0, 0)
        user.keybd_event(0x1B, 0, 2, 0)
    else:
        find = subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(pid),
                               "--name", "OVP Studio"], capture_output=True, text=True)
        if find.returncode or not find.stdout.strip():
            return False
        window = find.stdout.splitlines()[0]
        subprocess.run(["xdotool", "windowfocus", "--sync", window, "key", "Escape"], check=True)
    return True


def check(folder, tmp):
    suffix = ".exe" if WINDOWS else ""
    env = dict(os.environ, TMPDIR=tmp, TMP=tmp, TEMP=tmp)
    # Match Tauri's app_local_data_dir(). Windows resolves its per-user
    # known folder. On Linux keep the demo and relay entirely inside tmp.
    if WINDOWS:
        if env.get("RUNNER_ENVIRONMENT") != "github-hosted":
            raise SystemExit("Windows UI checks require a disposable GitHub-hosted desktop.")
        env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = "--force-renderer-accessibility"
        data_dir = Path(env["LOCALAPPDATA"])
        if (data_dir / "org.ovp.studio/ovp-studio-demo-5").exists():
            raise SystemExit("Expected a clean Windows test profile.")
    else:
        data_dir = Path(tmp) / "data"
        env["XDG_DATA_HOME"] = str(data_dir)
    editor = subprocess.Popen([folder / ("ovp-desktop" + suffix), "--demo"], env=env, cwd=tmp)
    relay = None
    done = threading.Event()
    pressed = threading.Event()

    def dismiss():
        while not done.wait(1):
            if editor.poll() is not None:
                return
            if decline(editor.pid):
                pressed.set()

    def rpc(n, method, params):
        req = dict(jsonrpc="2.0", id=n, method=method, params=params)
        print(json.dumps(req), file=relay.stdin, flush=True)
        result = json.loads(relay.stdout.readline())
        assert result["id"] == n, result
        return result["result"]

    try:
        # This file is flushed by project_open_demo from the running frontend.
        project = data_dir / "org.ovp.studio" / "ovp-studio-demo-5" / "project.json"
        for _ in range(120):
            if editor.poll() is not None:
                raise RuntimeError(f"editor exited with {editor.returncode}")
            if project.is_file() and project.stat().st_size:
                break
            time.sleep(0.5)
        else:
            raise RuntimeError("The packaged webview did not open the demo")
        print("Editor loaded and saved the demo", flush=True)
        relay = subprocess.Popen([folder / ("ovp-mcp" + suffix), "--stdio"], env=env,
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 cwd=tmp, text=True, encoding="utf-8")
        rpc(1, "initialize", {"clientInfo": {"name": "OVP CI", "version": "1"},
                              "protocolVersion": "2025-06-18", "capabilities": {}})
        catalog = rpc(2, "tools/list", {})
        tools = {item["name"] for item in catalog["tools"]}
        assert {"media_list", "media_import", "media_import_status", "proposal_stage",
                "shader_list", "shader_validate", "shader_preview", "shader_submit",
                "shader_apply", "shader_remove", "branch_create", "project_commit",
                "export_start", "export_status"} <= tools
        assert tools.isdisjoint({"proposal_decide", "shader_install", "shader_reject"})
        keyboard = threading.Thread(target=dismiss, daemon=True)
        keyboard.start()
        result = rpc(3, "tools/call", {"name": "project_inspect", "arguments": {}})
        # The app can answer on key-down while xdotool is still sending key-up.
        # Finish that invocation, without sending any more keys after the reply.
        done.set()
        keyboard.join(timeout=3)
        assert pressed.is_set() and result.get("isError") and (
            result["structuredContent"]["code"] == "PERMISSION_DENIED"
        ), (pressed.is_set(), result)
        print("The active editor declined the packaged relay. No project data returned.", flush=True)
        if WINDOWS:
            take = Path(tmp) / "Windows Take #1.wav"
            with wave.open(str(take), "wb") as audio:
                audio.setparams((2, 2, 48000, 0, "NONE", ""))
                audio.writeframes(bytes(48000 * 4))
            subprocess.run([
                "powershell.exe", "-NoProfile", "-NonInteractive", "-File",
                Path(__file__).with_name("verify_windows_editor.ps1").resolve(),
                "-EditorId", str(editor.pid), "-MediaPath", take, "-ProjectFile", project,
            ], check=True, env=env, timeout=180)
            assert (project.parent / "media" / take.name).read_bytes() == take.read_bytes()
    finally:
        done.set()
        if relay is not None:
            relay.terminate()
            relay.wait(timeout=10)
        editor.terminate()
        editor.wait(timeout=10)


if __name__ == "__main__":
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Run only on a disposable GitHub Actions desktop.")
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as root:
        check(Path(sys.argv[1]).resolve(), root)
