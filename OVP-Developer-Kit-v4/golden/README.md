# Two-layer picture test and SDR transfer vectors

**Decision.** A naive switch to MLT 7.30.0's exposure filter and luma transition failed all 18,432 interior samples on the recorded Linux build (preserved verbatim in `evidence/linux-mlt-7.30-dissolve.json`). The explicit FFmpeg float filter graph passes 0 / 18,432 failures on both Linux x86-64 and macOS arm64 and serves as the reference oracle for the `srgb/rgb/full` dissolve scene.

## Reproduce

From the kit root, use Python 3.12, `ffmpeg`, and `ffprobe` (plus optional `melt` to re-probe MLT). No downloaded media or third-party Python modules are required.

```sh
python3 -B golden/check_dissolve.py
python3 -B golden/check_dissolve.py --transfer-vectors
python3 -B golden/check_dissolve.py --require both
```

The first command runs the FFmpeg float reference (and probes `melt` if installed). The second outputs exact 8-bit code reference vectors across all three V4 SDR transfer definitions (`srgb/rgb/full`, `bt709/rgb/full`, `bt709/yuv/limited`) so Metal/wgpu shaders cannot confuse sRGB, Rec.709 scene OETF, and BT.1886 gamma 2.4. The third command requires both FFmpeg and MLT to pass and exits 1 when MLT is absent or fails the linear check.

## Scene and scoring

Generate two original 128 × 32 straight RGBA cards tagged explicitly as `srgb/rgb/full` (`bt709` primaries, `iec61966-2-1` sRGB transfer, `rgb`, full range). Each has four 32-pixel stripes held for eight frames at 24 fps: opaque, translucent, and two hidden-RGB-under-zero-alpha controls. Transparent RGB must never contaminate visible pixels.

The dissolve spans all eight frames with center-sampled weights `w = (i + 0.5) / 8`, +1 EV exposure on A in linear light, premultiplied alpha blending, safe unpremultiplication, and sRGB output encoding:

```text
w             = (i + 0.5) / 8      where i is 0 through 7
alpha         = (1-w) * alphaA + w * alphaB
color         = (1-w) * alphaA * 2 * srgb_decode(A) + w * alphaB * srgb_decode(B)
straightRGB   = srgb_encode(color / alpha) if alpha > 0, otherwise zero
output        = round_half_up(255 * clamp(straightRGB, alpha))
```

Any RGBA channel more than one 8-bit code from expected across the central 24 × 24 pixels of every stripe fails the candidate.

| Path and host | Frames | Pixels outside tolerance | Max abs error R, G, B, A |
|---|---:|---:|---|
| FFmpeg (macOS arm64 & Linux x86-64), `gbrapf32le` explicit float graph | 8 | 0 / 18,432 | 0, 0, 0, 1 |
| melt 7.30.0 (Linux x86-64, preserved in `evidence/linux-mlt-7.30-dissolve.json`) | 8 | 18,432 / 18,432 | 200, 133, 150, 191 |

Four negative controls confirm the scene rejects start-of-frame weights (173), straight-alpha blending (200), encoded-space blending (39), and missing exposure (57).

## SDR transfer divergence check

At linear `0.01`, `0.05`, and `0.18` (mid-gray), the three SDR transfer functions diverge sharply:

| Linear | `srgb8` (`1-13-0`) | `rec709Scene8` (`1-1-1` / `1-1-0`) | `bt1886Display8` (`γ=2.4`) |
|---:|---:|---:|---:|
| 0.01 | 25 | 11 | 37 |
| 0.05 | 63 | 48 | 73 |
| 0.18 | 118 | 104 | 125 |
| 0.50 | 188 | 180 | 191 |

Shader implementations in `ENG-001` must pass both the dissolve probe (`--emit` / `--check`) and the exact transfer vectors above before certifying an SDR export profile.
