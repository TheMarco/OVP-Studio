"""Exercise the Linux editor panels and real microphone permission UI under Xvfb."""
import argparse
from html import unescape
import json
import re
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DESKTOP = ROOT / "apps/desktop"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser", type=Path,
                        help="Run the portable panel tests in a Chromium executable, skipping GTK microphone tests")
    args = parser.parse_args()
    config = json.loads((DESKTOP / "src-tauri/tauri.conf.json").read_text())
    with tempfile.TemporaryDirectory(prefix="ovp-webkit-") as folder:
        script = Path(folder) / "panel.js"
        subprocess.run([
            DESKTOP / "node_modules/.bin/esbuild", DESKTOP / "tests/webkit.jsx",
            "--bundle", "--jsx=automatic", f"--outfile={script}",
        ], cwd=ROOT, check=True)
        if args.browser:
            page = script.with_name("index.html")
            page.write_text('<!doctype html><meta charset="utf-8"><title>Running</title>'
                            '<main></main><script src="panel.js"></script>', encoding="utf-8")
            result = subprocess.run([
                args.browser, "--headless", "--disable-background-networking", "--disable-extensions",
                "--disable-sync", "--no-first-run", "--no-default-browser-check", "--disable-gpu",
                f"--user-data-dir={folder}/profile", "--virtual-time-budget=65000",
                "--dump-dom", page.as_uri(),
            ], capture_output=True, text=True, timeout=90)
            if result.returncode:
                raise RuntimeError(result.stderr)
            title = re.search(r"<title>(.*?)</title>", result.stdout, re.S)
            status = unescape(title[1]) if title else "Panel test page did not load"
            print(status)
            if status != "OK portable panels":
                raise RuntimeError("Panel tests failed or timed out")
            return
        run = subprocess.run([
            "xvfb-run", "-a", "dbus-run-session", "--",
            "cargo", "test", "--release", "--locked", "-p", "ovp-desktop", "--lib",
            "linux_microphone::webkit_editor_panels", "--",
            "--ignored", "--exact", "--nocapture", "--test-threads=1",
        ], cwd=ROOT, stdout=subprocess.PIPE, text=True, env={
            **os.environ, "OVP_PANEL_JS": str(script),
            "OVP_CSP": config["app"]["security"]["csp"],
        })
        print(run.stdout, end="")
        run.check_returncode()
        if "GTK prompts:" not in run.stdout:
            raise RuntimeError("WebKitGTK permission test did not run")


if __name__ == "__main__":
    main()
