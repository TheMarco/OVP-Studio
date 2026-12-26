"""Check every sample of a one-hour FLAC bounce with unique boundary pulses."""
import argparse
import ctypes as c
import json
import os
from pathlib import Path
import resource
import struct
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
APP = Path(os.environ.get("OVP_TEST_APP", ROOT / "apps/macos/dist/OVP Studio.app"))
BIN = APP / "Contents/MacOS"
RATE = 48000


def block(second, floating):
    data = bytearray(RATE * (8 if floating else 4))
    for frame in (0, 1, 1023, 1024, 4608, 47999):
        value = second + 100
        if floating:
            struct.pack_into("<ff", data, frame*8, value/32768, -value/32768)
        else:
            struct.pack_into("<hh", data, frame*4, value, -value)
    return data


def verify(root, seconds):
    def cli(*args):
        return json.loads(subprocess.check_output([BIN / "ovp", *args], text=True))
    path = root / "studio"
    wav = root / "bounce.wav"
    flac = root / "reference.flac"
    with subprocess.Popen([BIN / "ffmpeg", "-v", "error", "-f", "s16le", "-ar", "48000", "-ac", "2",
                           "-i", "pipe:0", "-c:a", "flac", flac], stdin=subprocess.PIPE) as ff:
        for second in range(seconds):
            ff.stdin.write(block(second, False))
        ff.stdin.close()
        if ff.wait():
            raise RuntimeError("FLAC fixture encoding failed")
    cli("project", "init", path, "--fps", "24/1", "--id", "longaudio")
    cli("project", "import", path, flac, "--asset-id", "recording", "--copy")
    tx = json.loads((ROOT / "OVP-Developer-Kit-v4/fixture/trim.json").read_text())
    tx.update(projectId="longaudio", baseRevision=1, transactionId="placeaudio", description="Check FLAC alignment")
    tx["operations"] = [dict(op="clip.insert", sequenceId="main", clipId="pulse", mode="place",
        clip=dict(name="Pulse", trackId="a1", source=dict(kind="asset", assetId="recording", streamId="sound"),
                  start=0, length=seconds*RATE, sourceIn=dict(n=0, d=1), speed=dict(n=1, d=1),
                  enabled=True, effects={}, effectOrder=[]))]
    file = root / "place.json"
    file.write_text(json.dumps(tx))
    cli("project", "commit", path, "--transaction", file)
    lib = c.CDLL(str(APP / "Contents/Frameworks/libovp_engine.dylib"))
    ptr, string, integer = c.c_void_p, c.c_char_p, c.c_int64
    lib.ovp_engine_create.restype = ptr
    lib.ovp_engine_destroy.argtypes = [ptr]
    lib.ovp_string_free.argtypes = [ptr]
    lib.ovp_open_project_json.argtypes = [ptr, string]
    lib.ovp_open_project_json.restype = ptr
    lib.ovp_bounce_audio_wav_json.argtypes = [ptr, string, integer, integer, string, string]
    lib.ovp_bounce_audio_wav_json.restype = ptr

    def check(p):
        if not p:
            raise RuntimeError("Null result")
        try:
            result = json.loads(c.string_at(p))
            if not result["ok"]:
                raise RuntimeError(result["error"])
        finally:
            lib.ovp_string_free(p)

    engine = lib.ovp_engine_create()
    try:
        check(lib.ovp_open_project_json(engine, os.fsencode(path)))
        start = time.perf_counter()
        check(lib.ovp_bounce_audio_wav_json(engine, b"main", 0, seconds*24, os.fsencode(wav), b"main"))
        elapsed = time.perf_counter() - start
    finally:
        lib.ovp_engine_destroy(engine)
    with wav.open("rb") as stream:
        header = stream.read(44)
        assert header[:4] == b"RIFF" and header[36:40] == b"data"
        assert struct.unpack_from("<HHI", header, 20) == (3, 2, RATE)
        assert struct.unpack_from("<I", header, 40)[0] == seconds * RATE * 8
        for second in range(seconds):
            expected = block(second, True)
            actual = stream.read(len(expected))
            assert actual == expected, f"PCM mismatch at second {second}"
        assert not stream.read(1)
    return dict(source="FLAC", fps=24, seconds=seconds, sampleRate=RATE,
                stereoFramesCompared=seconds*RATE, exactFloat32=True, bounceSeconds=elapsed,
                pythonAndEnginePeakRSSBytes=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--seconds", type=int, choices=[61, 3600], default=3600)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        result = json.dumps(verify(Path(work), args.seconds), indent=2) + "\n"
        if args.seconds == 3600:
            (ROOT / "reports/long-audio.json").write_text(result)
        print(result)
