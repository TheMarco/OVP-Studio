# Frame selection check

This directory contains a silent, original numbered test card encoded as a 320 × 180 RGB PNG video in MOV. The source has 240 frames at 24000/1001 fps. Its presentation duration is exactly 10.010 seconds. Eight shaded cells along the bottom encode the source frame ID from most significant bit to least significant bit. The visible three-digit label uses the same zero-based number.

## Run the reference

Use Python 3.9+ with ffmpeg and ffprobe on PATH. The recorded run used Python 3.12.16 and FFmpeg 7.1.6 on Linux. No Python packages or network access are required.

```sh
python3 check_frames.py
python3 check_frames.py --check cut-96.mov --count 96
python3 check_frames.py --emit generated
```

The first command generates a new source in a temporary directory, checks it against the packaged source, then exports and verifies three cuts. It also verifies that the checker rejects a cut starting one frame late. The second independently checks the included reference output. The third saves a fresh source and all three reference cuts into a new directory. The script exits with a nonzero status on a failure. It never replaces files in an existing directory. Encoder builds may produce different container hashes. Compare decoded RGB and timing for this test.

## Test an editor backend

Open a working copy of project.json with its media/ directory in place. Export the main sequence with exactly one video stream, native size, square pixels, 24000/1001 fps, zero initial PTS, and explicit duration for the last sample. Apply trim.json at revision 0 and export again. Apply extend.json at revision 1 and export once more.

| State | Frames | First and last source IDs | Duration |
|---|---:|---|---:|
| Initial | 144 | 23 to 166 | 6.006 s |
| After trim | 96 | 23 to 118 | 4.004 s |
| After extension | 120 | 23 to 142 | 5.005 s |

For strict comparison, export lossless RGB passthrough PNG-in-MOV, then check each file with its matching length.

```sh
python3 check_frames.py --check engine-144.mov --count 144
python3 check_frames.py --check engine-96.mov --count 96
python3 check_frames.py --check engine-120.mov --count 120
```

Use `--ids-only` with `--check` for a test that permits RGB changes. This verifies every source ID, output timestamp, frame count, dimension and duration. It omits the per-pixel RGB comparison and provides no color fidelity guarantee. The small reference reads one whole decoded clip into memory. Use it only on these short, locally trusted fixture renders.

## Sampling rule

For each output frame j, evaluate the source time at the start of the frame. Source frames cover half-open presentation intervals. The first source timestamp is zero and sourceIn is one second. Select the latest source frame whose presentation timestamp is at or before that sample time.

```text
sourceTime(j) = 1 + j × 1001/24000
sourceId(j)   = floor(sourceTime(j) × 24000/1001) = 23 + j
```

Frame 23 starts at 23023/24000 seconds. Frame 24 starts at 1.001 seconds. Rounding one second to frame 24 moves the entire shot forward. The negative control demonstrates this failure.

## Scope of the result

The script supplies the expected output independently of the project reducer. FFmpeg trims by known source index, resets PTS and sets explicit constant-rate output. The verifier independently calculates expected IDs with exact rational arithmetic and inspects the decoded pixels. results.json records the run, including the deliberately rejected offset.

During development, a passthrough output cadence after trim and setpts yielded a MOV advertising 144 frames with only 143 decoded frames on this FFmpeg build. Explicit constant-rate encoding and 24000-unit movie and track timescales resolved that test. Always count decoded frames and verify the end timestamp as separate checks. This fixture does not establish variable-frame-rate behavior, audio synchronization, engine performance or GPU compatibility.

## MLT smoke test

With MLT's melt executable and its avformat service available, run the second adapter in the same directory.

```sh
python3 -B check_mlt.py
```

The adapter passes the three expected cuts directly to melt. It uses an explicit 24000/1001 profile, converts each half-open source range to inclusive MLT in/out positions and sets the two distinct image format properties. This isolates MLT from any project schema or transaction implementation. On Linux x86_64 with melt 7.30.0, all 360 decoded output frames matched the FFmpeg reference in source IDs, PTS and every RGB byte. The test records output in mlt-results.json.

The passing combination was `mlt_image_format=rgb` with `pix_fmt=rgb24`. Setting both to `rgb24` on this build preserved timing and IDs but changed RGB values starting with frame zero. The runner repeats this secondary probe independently. Neither test exercises compositing, audio, Apple hardware or a full editing engine API.
