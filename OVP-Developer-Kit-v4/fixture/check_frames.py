#!/usr/bin/env python3
"""OVP reference: independently prove which decoded frame is on each cut."""
import argparse
from fractions import Fraction as F
from functools import lru_cache
from hashlib import sha256
import json
from pathlib import Path
import platform
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent
MEDIA = ROOT / "media" / "numbered.mov"
RATE = F(24000, 1001)
STEP = 1 / RATE
W, H, SOURCE_COUNT = 320, 180, 240
CUTS = (144, 96, 120)
DIGITS = (
    "111101101101111", "010110010010111", "111001111100111",
    "111001111001111", "101101111001001", "111100111001111",
    "111100111101111", "111001001001001", "111101111101111",
    "111101111001111",
)
FF = ["ffmpeg", "-v", "error", "-nostdin"]
MOV = ["-an", "-c:v", "png", "-pix_fmt", "rgb24", "-threads:v", "1",
       "-r", str(RATE), "-fps_mode", "cfr", "-video_track_timescale", "24000",
       "-movie_timescale", "24000", "-color_primaries", "bt709",
       "-color_trc", "bt709", "-colorspace", "rgb", "-color_range", "pc"]


def run(command, **kwargs):
    return subprocess.run(command, stdout=subprocess.PIPE, check=True, **kwargs).stdout


def require(condition, message):
    if not condition:
        raise ValueError(message)


@lru_cache(maxsize=64)
def pattern(index):
    # Original test card. Three large digits and eight independently readable ID cells.
    frame = bytearray((18, 24, 36) * (W * H))

    def rectangle(x, y, width, height, color):
        row = bytes(color) * width
        for r in range(y, y + height):
            offset = 3 * (W * r + x)
            frame[offset:offset + len(row)] = row

    rectangle(16, 15, 288, 3, (46, 57, 73))
    rectangle(16, 15, int((index + 1) * 288 / 240), 3, (75, 217, 181))
    for place, digit in enumerate(f"{index:03d}"):
        for k, bit in enumerate(DIGITS[int(digit)]):
            if bit == "1":
                rectangle(61 + 72 * place + 18 * (k % 3), 32 + 18 * (k // 3),
                          18, 18, (244, 247, 255))
    for cell in range(8):
        value = 232 if index & (128 >> cell) else 32
        rectangle(16 + 36 * cell, 138, 32, 26, (value, value, value))
    return bytes(frame)


def generate(path):
    run(FF + ["-f", "rawvideo", "-pixel_format", "rgb24", "-video_size", f"{W}x{H}",
              "-framerate", str(RATE), "-i", "pipe:0"] + MOV + [str(path)],
        input=b"".join(pattern(j) for j in range(SOURCE_COUNT)))


def trim(source, destination, start, count):
    # Trim by input index, then renormalize timestamps. Never seek by wall-clock second.
    filt = f"trim=start_frame={start}:end_frame={start + count},setpts=PTS-STARTPTS"
    run(FF + ["-i", str(source), "-map", "0:v:0", "-vf", filt] + MOV + [str(destination)])


def metadata(path):
    result = json.loads(run(["ffprobe", "-v", "error", "-of", "json", "-show_entries",
        "stream=codec_type,codec_name,width,height,time_base,duration_ts:frame=pts",
        str(path)]))
    streams = result["streams"]
    require(len(streams) == 1 and streams[0]["codec_type"] == "video",
            "The reference profile expects exactly one video stream and zero audio streams")
    stream = streams[0]
    require((stream["width"], stream["height"]) == (W, H), "Expected 320x180")
    tb = F(stream["time_base"])
    return [int(frame["pts"]) * tb for frame in result["frames"]], int(stream["duration_ts"]) * tb


def read_id(pixels):
    # Center samples avoid compression artifacts along the cell edges.
    encoded = 0
    for cell in range(8):
        offset = 3 * (151 * W + 32 + 36 * cell)
        level = sum(pixels[offset:offset + 3]) / 3
        require(level < 80 or level > 176, f"Ambiguous ID cell {cell}, gray {level:.1f}")
        encoded = encoded * 2 + int(level > 128)
    return encoded


def verify(path, count, origin=F(1), pixel_exact=True):
    pts, duration = metadata(path)
    require(len(pts) == count, f"Expected {count} PTS, saw {len(pts)}")
    require(duration == count * STEP, f"Duration {duration} != {count * STEP}")
    pixels = run(FF + ["-i", str(path), "-map", "0:v:0", "-fps_mode", "passthrough",
                       "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
    size = W * H * 3
    require(len(pixels) == count * size, "Decoded RGB frame count mismatch")
    ids = []
    for j in range(count):
        require(pts[j] == j * STEP, f"Output PTS {j} is {pts[j]}, expected {j * STEP}")
        expected = (origin + pts[j]) // STEP
        image = pixels[j * size:(j + 1) * size]
        actual = read_id(image)
        require(actual == expected, f"Output frame {j} has source ID {actual}, expected {expected}")
        if pixel_exact:
            require(image == pattern(expected), f"RGB mismatch at output {j}, source {expected}")
        ids.append(actual)
    return {"frames": count, "durationSeconds": str(duration),
            "expectedFirst": origin // STEP, "observedFirst": ids[0],
            "expectedLast": (origin + (count - 1) * STEP) // STEP, "observedLast": ids[-1],
            "checkedPTS": len(pts), "checkedFrameIDs": len(ids),
            "checkedExactRGB": count if pixel_exact else 0, "rgb24Sha256": sha256(pixels).hexdigest()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", type=Path, help="Verify a separate engine's single-stream render")
    parser.add_argument("--count", type=int, choices=CUTS, help="Nominal cut length for --check")
    parser.add_argument("--ids-only", action="store_true", help="Allow RGB conversion for --check")
    parser.add_argument("--emit", type=Path, help="Write new reference MOVs into a NEW directory")
    args = parser.parse_args()
    if args.check:
        if args.emit or not args.count:
            parser.error("--check requires --count and cannot be used with --emit")
        print(json.dumps(verify(args.check.resolve(), args.count,
                                pixel_exact=not args.ids_only), indent=2))
        return
    if args.ids_only or args.count:
        parser.error("--ids-only and --count require --check")
    report = {"python": platform.python_version(),
              "ffmpeg": run(["ffmpeg", "-version"]).decode().splitlines()[0], "fps": str(RATE)}
    with tempfile.TemporaryDirectory() as folder:
        scratch = Path(folder)
        destination = args.emit or scratch
        if args.emit:
            destination.mkdir(parents=True, exist_ok=False)
        generated = destination / "numbered.mov"
        generate(generated)
        report["generatedSource"] = verify(generated, SOURCE_COUNT, origin=F(0))
        if MEDIA.exists():
            report["bundledSource"] = verify(MEDIA, SOURCE_COUNT, origin=F(0))
            report["bundledFileSha256"] = sha256(MEDIA.read_bytes()).hexdigest()
            require(report["bundledSource"] == report["generatedSource"], "Source differs")
        source = MEDIA if MEDIA.exists() else generated
        report["cuts"] = []
        for count in CUTS:
            output = destination / f"cut-{count}.mov"
            trim(source, output, 23, count)
            report["cuts"].append(verify(output, count))
        wrong = scratch / "wrong.mov"
        trim(source, wrong, 24, 96)
        try:
            verify(wrong, 96)
        except ValueError as error:
            require(str(error) == "Output frame 0 has source ID 24, expected 23", str(error))
            report["negativeControlRejected"] = str(error)
        else:
            raise ValueError("A one-frame error unexpectedly passed")
    report["status"] = "PASS"
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
