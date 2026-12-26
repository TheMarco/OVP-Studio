//! Fused software path for ordinary opaque, ungraded SDR footage. Avoid the
//! two full-frame float rasters used for general layering and compositing.
use super::{
    cpu_fallback::{decode_tr, encode_tr},
    *,
};

pub(super) fn quantize(code: f32, x: usize, y: usize, transfer: TransferMode) -> u8 {
    const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let d = if transfer != TransferMode::Linear && (code - code.round()).abs() > 0.07 {
        (BAYER[(y & 3) * 4 + (x & 3)] as f32 - 7.5) / 16.0
    } else {
        0.0
    };
    (code + d).round().clamp(0.0, 255.0) as u8
}

// A 720p preview usually needs almost three million transfer evaluations.
// SDR encoding and quantization are monotonic for each fixed dither phase.
// Reuse a code only if *both* ends of the interval map to that same byte.
// Evaluate the exact transfer at boundaries. No interpolation or rounding
// of linear-light samples is needed.
const INTERVALS: usize = 8192;
fn codes(out: TransferMode) -> &'static [[u8; 16]] {
    use std::sync::OnceLock;
    static TABLES: [OnceLock<Vec<[u8; 16]>>; 4] = [const { OnceLock::new() }; 4];
    TABLES[out as usize].get_or_init(|| {
        (0..=INTERVALS)
            .map(|i| {
                let code = encode_tr([i as f32 / INTERVALS as f32; 3], out)[0] * 255.0;
                std::array::from_fn(|phase| quantize(code, phase % 4, phase / 4, out))
            })
            .collect()
    })
}

pub(super) fn single(w: u32, h: u32, l: &MetalLayer<'_>, out: TransferMode) -> Option<Vec<u8>> {
    let pixels = l.rgba_pixels?;
    let sdr = |mode| !matches!(mode, TransferMode::Pq2084 | TransferMode::Hlg);
    if !sdr(l.transfer_in)
        || !sdr(out)
        || w == 0
        || h == 0
        || w > l.src_w
        || h > l.src_h
        || w as u64 * l.src_h as u64 != h as u64 * l.src_w as u64
        || l.scale != 1.0
        || l.rotation_deg != 0.0
        || l.tx != 0.0
        || l.ty != 0.0
        || l.crop_top != 0.0
        || l.crop_bottom != 0.0
        || l.crop_left != 0.0
        || l.crop_right != 0.0
        || l.opacity != 1.0
        || l.fade_gain != 1.0
        || l.exposure_stops != 0.0
        || l.grade != ColorGradeParams::default()
        || l.lut_3d.is_some()
        || pixels.len() != l.src_w as usize * l.src_h as usize * 4
        || !pixels.chunks_exact(4).all(|p| p[3] == 255)
    {
        return None;
    }
    // SDR transfer functions are separable. Reuse 256 exact decode values.
    let linear: [f32; 256] =
        std::array::from_fn(|i| decode_tr([i as f32 / 255.0; 3], l.transfer_in)[0]);
    let mut result = vec![255; w as usize * h as usize * 4];
    if w == l.src_w {
        let table: [[u8; 256]; 16] = std::array::from_fn(|phase| {
            std::array::from_fn(|i| {
                quantize(
                    encode_tr([linear[i]; 3], out)[0] * 255.0,
                    phase % 4,
                    phase / 4,
                    out,
                )
            })
        });
        for (y, (row, src)) in result
            .chunks_exact_mut(w as usize * 4)
            .zip(pixels.chunks_exact(w as usize * 4))
            .enumerate()
        {
            for (x, (dst, p)) in row.chunks_exact_mut(4).zip(src.chunks_exact(4)).enumerate() {
                let t = &table[(y & 3) * 4 + (x & 3)];
                for c in 0..3 {
                    dst[c] = t[p[c] as usize];
                }
            }
        }
        return Some(result);
    }
    // Same sample positions and accumulation order as the general compositor.
    // Precompute each axis once, then write independent bands of output.
    let footprint = 1.0 / (w as f32 / l.src_w as f32);
    let taps = if footprint <= 1.01 {
        1
    } else {
        (footprint.ceil() as usize).clamp(2, 12)
    };
    let axis = |dst: u32, src: u32| -> Vec<usize> {
        (0..dst)
            .flat_map(|x| {
                (0..taps).map(move |k| {
                    let center = (x as f32 + 0.5 - dst as f32 * 0.5) * footprint + src as f32 * 0.5;
                    let delta = ((k as f32 + 0.5) / taps as f32 - 0.5) * footprint;
                    (center + delta).clamp(0.0, src as f32 - 1.0) as usize
                })
            })
            .collect()
    };
    let xs = axis(w, l.src_w);
    let ys = axis(h, l.src_h);
    let stride = l.src_w as usize * 4;
    let row_bytes = w as usize * 4;
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let rows = (h as usize).div_ceil(workers).max(64);
    let codes = codes(out);
    let render = |band: usize, chunk: &mut [u8]| {
        for (r, row) in chunk.chunks_exact_mut(row_bytes).enumerate() {
            let y = r + band * rows;
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                let mut rgb = [0.0; 3];
                let xx = &xs[x * taps..(x + 1) * taps];
                let yy = &ys[y * taps..(y + 1) * taps];
                let mut accumulate = |sx, sy| {
                    let base: usize = sy * stride + sx * 4;
                    for c in 0..3 {
                        rgb[c] += linear[pixels[base + c] as usize];
                    }
                };
                if taps == 2 {
                    // Common 1080p to 720p preview, still in row-major order.
                    accumulate(xx[0], yy[0]);
                    accumulate(xx[1], yy[0]);
                    accumulate(xx[0], yy[1]);
                    accumulate(xx[1], yy[1]);
                } else {
                    for &sy in yy {
                        for &sx in xx {
                            accumulate(sx, sy);
                        }
                    }
                }
                let phase = (y & 3) * 4 + (x & 3);
                for c in 0..3 {
                    let sample = rgb[c] / (taps * taps) as f32;
                    let i = ((sample * INTERVALS as f32) as usize).min(INTERVALS - 1);
                    let lo = codes[i][phase];
                    pixel[c] = if lo == codes[i + 1][phase] {
                        lo
                    } else {
                        quantize(encode_tr([sample; 3], out)[0] * 255.0, x, y, out)
                    };
                }
            }
        }
    };
    std::thread::scope(|scope| {
        let mut chunks = result.chunks_mut(rows * row_bytes);
        let first = chunks.next().unwrap();
        let render = &render;
        for (i, chunk) in chunks.enumerate() {
            scope.spawn(move || render(i + 1, chunk));
        }
        render(0, first);
    });
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sdr_single_matches_layered_output_exactly() {
        let mut cpu = cpu_fallback::MetalCompositor::new().unwrap();
        let pixels: Vec<u8> = (0..360 * 216)
            .flat_map(|i| [i as u8, (i / 2) as u8, (i / 11) as u8, 255])
            .collect();
        let layer = MetalLayer::from_rgba(360, 216, &pixels, TransferMode::Rec709Scene);
        let empty = MetalLayer::from_rgba(1, 1, &[0, 0, 0, 0], TransferMode::Linear);
        for out in [
            TransferMode::Srgb,
            TransferMode::Rec709Scene,
            TransferMode::Bt1886Display,
            TransferMode::Linear,
        ] {
            for (w, h) in [(360, 216), (240, 144), (120, 72)] {
                let actual = single(w, h, &layer, out).unwrap();
                let reference = cpu
                    .composite_to_rgba(w, h, &[empty.clone(), layer.clone()], None, out, true)
                    .unwrap();
                assert_eq!(actual.len(), reference.len());
                assert_eq!(
                    actual.iter().zip(reference).position(|(a, b)| *a != b),
                    None,
                    "first differing byte at {w}x{h} for {out:?}"
                );
            }
        }
    }
}
