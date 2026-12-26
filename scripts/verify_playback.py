"""Exercise the desktop renderer against a generated 1080p H.264 edit."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
PROBE = ROOT / "target/release/examples" / ("playback_probe.exe" if os.name == "nt" else "playback_probe")


def run(project, mode, *args, **overrides):
    env = {**os.environ, **overrides}
    report = json.loads(subprocess.check_output([PROBE, project, "48", *args], env=env))
    print(mode, json.dumps(report), flush=True)
    assert report["actualFrames"] == 48
    assert report["sampleChecksum"]
    assert report["compositing"]["framesRendered"] >= 48
    assert report["decoders"][0]["framesDecoded"] >= 48
    assert (report["width"], report["height"]) == ((1280, 720) if args else (1920, 1080))
    return report


def check(project, require_hardware):
    data = json.loads((ROOT / "OVP-Developer-Kit-v4/fixture/project.json").read_text())
    asset = data["assets"]["roll"]
    video = project / asset["uri"]
    video.parent.mkdir()
    subprocess.run([
        "ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=24000/1001",
        "-frames:v", "240", "-c:v", "libx264", "-preset", "veryfast", "-g", "24", "-bf", "2",
        "-pix_fmt", "yuv420p", "-colorspace", "bt709", "-color_trc", "bt709",
        "-color_primaries", "bt709", "-video_track_timescale", "24000", str(video),
    ], check=True)
    asset["sha256"] = hashlib.sha256(video.read_bytes()).hexdigest()
    asset["streams"]["picture"].update(width=1920, height=1080, color="bt709/yuv/limited")
    data["sequences"]["main"].update(width=1920, height=1080)
    (project / "project.json").write_text(json.dumps(data))
    auto = run(project, "full resolution")
    preview = run(project, "embedded preview", "--monitor")
    sw = run(project, "software decoder", "--monitor", OVP_COMPOSITOR="cpu", OVP_VIDEO_DECODE="software")
    assert sw["decoders"][0]["hwFrames"] == 0
    if os.name == "nt" or sys.platform.startswith("linux"):
        assert sw["device"].startswith("CPU")
    if require_hardware:
        for result in [auto, preview]:
            assert result["decoders"][0]["hwFrames"] > 0, "No hardware video frames"
            assert result["decoders"][0]["hardwareBackend"], "Decoder fell back to software"
            assert not result["device"].startswith("CPU"), "No GPU compositor"
            assert result["compositing"]["pooledTextures"] > 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-hardware", action="store_true", help="Fail if hardware decode or GPU composition is unavailable")
    opts = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        check(Path(work), opts.require_hardware)
