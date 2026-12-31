#!/usr/bin/env python3
"""Check a real Studio lossless export with synthetic flashes and short beeps.

Uses OVP_TEST_APP or OVP_TEST_BIN_DIR like verify_shader_workflow.py.
Requires FFmpeg and ffprobe. All fixtures and exports are disposable.
"""
from fractions import Fraction
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WINDOWS = sys.platform == "win32"
EXE = ".exe" if WINDOWS else ""
APP = os.getenv("OVP_TEST_APP")
BIN = (Path(APP) / "Contents/MacOS" if APP else
       Path(os.getenv("OVP_TEST_BIN_DIR", ROOT / "target/release"))).resolve()

FPS = 24
WIDTH, HEIGHT = 320, 180
DUR = 4.0
NFRAMES = int(FPS * DUR)  # 96
RATE = 48000
FLASH_A, FLASH_B = 6, NFRAMES - 7          # white-frame indices near both ends
SKEW_TOL = 0.005
DRIFT_TOL = 0.003
SSIM_MIN = 0.999
PSNR_MIN_DB = 50.0


def run(*cmd):
    proc = subprocess.run(cmd, capture_output=True, timeout=240)
    if proc.returncode:
        raise RuntimeError(f"{cmd[0]} failed: {proc.stderr[-1000:]!r} {proc.stdout[:300]!r}")
    return proc


def ovp(*args):
    return json.loads(run(str(BIN / ("ovp" + EXE)), *args).stdout)


def gen_source(path):
    # Lossless RGB. Center each 40 ms tone exactly on its flash's midpoint.
    vf = (f"testsrc=size={WIDTH}x{HEIGHT}:rate={FPS}:duration={DUR},"
          f"drawbox=x=0:y=0:w=iw:h=ih:c=white:t=fill:enable='eq(n,{FLASH_A})+eq(n,{FLASH_B})'")
    gates = "+".join(f"lt(abs(n-{int((f+.5)*RATE/FPS)}),960)" for f in (FLASH_A, FLASH_B))
    af = f"aevalsrc='0.35*sin(2*PI*880*t)*({gates})':s={RATE}:d={DUR}"
    run("ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", vf,
        "-f", "lavfi", "-i", af, "-c:v", "png", "-pix_fmt", "rgb24",
        "-c:a", "pcm_s16le", "-ac", "2", str(path))


def cut_and_export(work, src):
    proj = work / "Sync.ovp"
    ovp("project", "init", str(proj), "--id", "film", "--name", "Sync",
        "--size", f"{WIDTH}x{HEIGHT}", "--fps", str(FPS))
    ovp("project", "import", str(proj), str(src), "--asset-id", "src", "--copy")
    rev = json.loads((proj / "project.json").read_text())["revision"]

    def clip(name, track, stream, start, length):
        return {"op": "clip.place", "clipId": name, "clip": {
            "name": name, "trackId": track,
            "source": {"kind": "asset", "assetId": "src", "streamId": stream},
            "start": start, "length": length,
            "sourceIn": {"n": 0, "d": 1}, "speed": {"n": 1, "d": 1},
            "enabled": True, "effects": {}, "effectOrder": []}}

    tx = {"apiVersion": "5.0.0-draft.1", "projectId": "film", "branchId": "main",
          "baseRevision": rev, "transactionId": "qa_avsync", "description": "AV sync cut",
          "operations": [{"op": "sequence.editMany", "sequenceId": "main", "entries": [
              clip("vcut", "v1", "picture", 0, NFRAMES),
              clip("acut", "a1", "sound", 0, int(RATE * DUR))]}]}
    txp = work / "tx.json"
    txp.write_text(json.dumps(tx))
    ovp("project", "commit", str(proj), "--transaction", str(txp))
    out = work / "out.mov"
    rep = ovp("render", "export", str(proj), "--preset", "lossless-png-mov",
              "--out", str(out))
    assert rep.get("frames") == NFRAMES, f"export frame count: {rep!r}"[:300]
    return out


def clocks(path):
    info = json.loads(run("ffprobe", "-v", "error", "-of", "json", "-show_streams",
                          "-show_frames", str(path)).stdout)
    streams = {s["codec_type"]: s for s in info["streams"]}
    v, a = streams["video"], streams["audio"]
    assert v["pix_fmt"] in ("rgb24", "rgba"), v["pix_fmt"]
    assert v.get("color_range", "pc") == "pc", v["color_range"]
    assert (v["width"], v["height"], v["codec_name"]) == (WIDTH, HEIGHT, "png")
    assert Fraction(v["avg_frame_rate"]) == FPS
    assert a["codec_name"].startswith("pcm") and (int(a["sample_rate"]), a["channels"]) == (RATE, 2)
    starts = {}
    counts = {"audio": 0, "video": 0}
    for frame in info["frames"]:
        kind = frame["media_type"]
        pts = frame["pts"] * Fraction(streams[kind]["time_base"])
        zero = starts.setdefault(kind, pts)
        clock = RATE if kind == "audio" else FPS
        assert pts - zero == Fraction(counts[kind], clock), f"discontinuous {kind} PTS at {pts}"
        counts[kind] += int(frame.get("nb_samples", 1))
    assert counts["video"] == NFRAMES and counts["audio"] == RATE * DUR, counts
    return starts


def rgb(path):
    raw = run("ffmpeg", "-v", "error", "-i", str(path), "-map", "0:v:0",
              "-fps_mode", "passthrough", "-pix_fmt", "rgb24", "-f", "rawvideo", "-").stdout
    size = WIDTH * HEIGHT * 3
    assert len(raw) == size * NFRAMES
    return [raw[i:i+size] for i in range(0, len(raw), size)]


def measure_sync(path, frames):
    starts = clocks(path)
    flashes = [i for i, f in enumerate(frames) if min(f[::83]) > 240]
    assert flashes == [FLASH_A, FLASH_B], f"flash frames: {flashes}"
    raw = run("ffmpeg", "-v", "error", "-i", str(path), "-map", "0:a:0",
              "-ac", "1", "-f", "f32le", "-").stdout
    hot = [i for i, (x,) in enumerate(struct.iter_unpack("<f", raw)) if abs(x) > 0.04]
    groups = []
    for i in hot:
        if not groups or i - groups[-1][-1] > RATE // 200:
            groups.append([])
        groups[-1].append(i)
    assert len(groups) == 2 and min(map(len, groups)) > RATE // 100, "Expected two tone pulses"
    skew = [float(starts["audio"] - starts["video"]) +
            (g[0] + g[-1]) / (2 * RATE) - (f + .5) / FPS for g, f in zip(groups, flashes)]
    return skew, skew[1] - skew[0]


def scores(out, src):
    # Normalize both full-range PNGs to identical planar RGB, preserving all
    # channels. clocks() has already checked every decoded frame timestamp.
    normalize = "format=gbrp,settb=AVTB,setpts=PTS-STARTPTS,split"
    filters = (f"[0:v]{normalize}[x][a];[1:v]{normalize}[y][b];"
               "[x][y]ssim[s];[a][b]psnr[p]")
    data = run("ffmpeg", "-hide_banner", "-i", str(out), "-i", str(src),
               "-filter_complex", filters, "-map", "[s]", "-map", "[p]",
               "-f", "null", "-").stderr.decode(errors="replace")
    ssim = float(data.split("SSIM")[-1].split("All:")[1].split()[0])
    psnr = float(data.split("PSNR")[-1].split("average:")[1].split()[0])
    return ssim, psnr


def negative_controls(work, out, frames):
    # Insert silence at the head or change the sample clock by 1%.
    for label, af in (("offset", "adelay=80|80,atrim=end_sample=192000"),
                      ("drift", "asetrate=47520,aresample=48000,atrim=end_sample=192000")):
        bad = work / f"{label}.mov"
        run("ffmpeg", "-v", "error", "-i", str(out), "-c:v", "copy",
            "-c:a", "pcm_s16le", "-af", af, str(bad))
        skew, drift = measure_sync(bad, frames)
        if label == "offset":
            assert min(skew) > SKEW_TOL and abs(drift) < DRIFT_TOL, skew
        else:
            assert abs(drift) > DRIFT_TOL, drift
        print(f"Detected {label}: initial skew {skew[0]*1000:.2f} ms, drift {drift*1000:.2f} ms")
    damaged = work / "damaged.mov"
    run("ffmpeg", "-v", "error", "-i", str(out),
        "-vf", "drawbox=c=black:t=fill:enable='eq(n,50)'", "-c:v", "png", "-c:a", "copy", str(damaged))
    assert [i for i, f in enumerate(rgb(damaged)) if f != frames[i]] == [50]
    ssim, psnr = scores(damaged, out)
    assert ssim < SSIM_MIN and psnr < PSNR_MIN_DB, (ssim, psnr)
    print(f"Detected damaged frame 50: SSIM {ssim}, PSNR {psnr} dB")


def main():
    if not __debug__:
        raise RuntimeError("Verification requires Python assertions")
    if WINDOWS:
        os.environ["PATH"] = str(BIN) + os.pathsep + os.environ["PATH"]
    if not shutil.which("ffmpeg") or not shutil.which("ffprobe"):
        raise RuntimeError("FFmpeg and ffprobe are required for export verification")
    filters = run("ffmpeg", "-hide_banner", "-filters").stdout
    for name in (b"ssim", b"psnr"):
        if not any(line.split()[1:2] == [name] for line in filters.splitlines()):
            raise RuntimeError(f"FFmpeg lacks the {name.decode()} filter")
    with tempfile.TemporaryDirectory(prefix="ovp-avsync-") as tmp:
        work = Path(tmp)
        os.environ.update(HOME=tmp, XDG_DATA_HOME=tmp, XDG_CONFIG_HOME=tmp, XDG_CACHE_HOME=tmp)
        src = work / "src.mov"
        gen_source(src)
        out = cut_and_export(work, src)
        assert clocks(src) == {"audio": 0, "video": 0}
        frames, reference = rgb(out), rgb(src)
        skew, drift = measure_sync(out, frames)
        print(f"Skew {skew[0]*1000:.3f} / {skew[1]*1000:.3f} ms, drift {drift*1000:.3f} ms")
        assert all(abs(s) <= SKEW_TOL for s in skew) and abs(drift) <= DRIFT_TOL
        ssim, psnr = scores(out, src)
        print(f"SSIM {ssim}, PSNR {psnr} dB")
        assert ssim >= SSIM_MIN and psnr >= PSNR_MIN_DB
        bad = [i for i, f in enumerate(frames) if f != reference[i]]
        assert not bad, f"Decoded picture differs at frames {bad[:5]}"
        negative_controls(work, out, frames)
    print("PASS: Studio export sync and picture quality")


if __name__ == "__main__":
    main()
