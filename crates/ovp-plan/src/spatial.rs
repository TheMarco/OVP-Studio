//! Both inputs are straight alpha, linear, RGBA16, on the same canvas.
//! Existing grading and transforms have already run on each shot.
use ovp_format::{
    Clip, ClipSource, ErrorCode, MaskDirection, OvpError, OvpResult, SpatialTransition, Stream,
    TransitionMask,
};
use ovp_time::Rational;

// Use the standard decoder clock (including start offset, VFR and proxy
// lookup). Sample the centre of each interval, never the exclusive end.
pub(super) fn mask_sample(
    m: &TransitionMask,
    stream: &Stream,
    i: i64,
    len: i64,
) -> OvpResult<(Clip, i64, Rational)> {
    let mut clip = super::studio::layer(
        ClipSource::Asset {
            asset_id: m.asset_id.clone(),
            stream_id: m.stream_id.clone(),
        },
        "Transition mask",
        "",
        0,
        len,
    );
    match stream {
        Stream::Still { .. } => Ok((clip, 0, Rational::from_i64(1))),
        Stream::Video {
            start_offset,
            duration,
            ..
        } => {
            if let Some(offset) = start_offset {
                clip.source_in = *offset;
            }
            let rate = Rational::from_i64(2 * len)
                .checked_div(Rational::from_wire_positive(*duration)?)?;
            let index = if m.reverse { len - 1 - i } else { i };
            Ok((clip, 2 * index + 1, rate))
        }
        _ => Err(OvpError::new(
            ErrorCode::InvalidTransition,
            "Mask must be a still or movie",
        )),
    }
}

// All three buffers are 16-bit RGBA at sequence resolution. Mix every
// channel in linear light, including alpha for transparent upper tracks.
pub(super) fn apply_mask(
    a: &mut [u8],
    b: &[u8],
    mask: &[u8],
    width: usize,
    settings: &TransitionMask,
    animated: bool,
    t: f32,
) {
    let height = a.len() / 8 / width;
    let flip_x = matches!(
        settings.direction,
        MaskDirection::MirrorX | MaskDirection::Rotate180
    );
    let flip_y = matches!(
        settings.direction,
        MaskDirection::MirrorY | MaskDirection::Rotate180
    );
    let softness = settings.softness as f32 / 100.;
    let channel = |p: &[u8]| u16::from_le_bytes([p[0], p[1]]) as f32;
    for (i, (dst, src)) in a.chunks_exact_mut(8).zip(b.chunks_exact(8)).enumerate() {
        let (x, y) = (i % width, i / width);
        let mx = if flip_x { width - 1 - x } else { x };
        let my = if flip_y { height - 1 - y } else { y };
        let p = &mask[(my * width + mx) * 8..];
        let luma =
            (0.2126 * channel(p) + 0.7152 * channel(&p[2..]) + 0.0722 * channel(&p[4..])) / 65535.;
        let luma = if settings.invert { 1. - luma } else { luma };
        let delta = if animated {
            luma - 0.5
        } else {
            t * (1. + softness) - 0.5 * softness - luma
        };
        let weight = if softness == 0. {
            if delta >= 0. {
                1.
            } else {
                0.
            }
        } else {
            (0.5 + delta / softness).clamp(0., 1.)
        };
        // Mask alpha is coverage. Uncovered areas follow the underlying
        // dissolve, independently of hidden RGB, inversion or softness.
        let coverage = channel(&p[6..]) / 65535.;
        let weight = coverage * weight + (1. - coverage) * t;
        if weight == 1. {
            dst.copy_from_slice(src);
        } else if weight > 0. {
            let left = channel(&dst[6..]) * (1. - weight);
            let right = channel(&src[6..]) * weight;
            let alpha = left + right;
            let mix = if alpha == 0. { 0. } else { right / alpha };
            for (x, y) in dst[..6].chunks_exact_mut(2).zip(src.chunks_exact(2)) {
                let value = channel(x) * (1. - mix) + channel(y) * mix;
                x.copy_from_slice(&(value.round() as u16).to_le_bytes());
            }
            dst[6..].copy_from_slice(&(alpha.round() as u16).to_le_bytes());
        }
    }
}

pub(super) fn apply(a: &mut [u8], b: &[u8], w: usize, h: usize, kind: SpatialTransition, t: f32) {
    let t = t.clamp(0., 1.);
    let split = ((w as f32 * t).round() as usize).min(w) * 8;
    match kind {
        SpatialTransition::Wipe | SpatialTransition::Push => {
            for (left, right) in a.chunks_exact_mut(8 * w).zip(b.chunks_exact(8 * w)) {
                if kind == SpatialTransition::Wipe {
                    left[..split].copy_from_slice(&right[..split])
                } else {
                    left.copy_within(split.., 0);
                    left[w * 8 - split..].copy_from_slice(&right[..split])
                }
            }
        }
        SpatialTransition::Dip => {
            if t >= 0.5 {
                a.copy_from_slice(b)
            }
            let gain = (2. * t - 1.).abs();
            for pixel in a.chunks_exact_mut(8) {
                for (i, c) in pixel.chunks_exact_mut(2).enumerate() {
                    let x = u16::from_le_bytes([c[0], c[1]]) as f32;
                    let black = if i == 3 { 65535. } else { 0. };
                    c.copy_from_slice(&((black + (x - black) * gain).round() as u16).to_le_bytes())
                }
            }
        }
        SpatialTransition::Zoom => {
            let p = if t < 0.5 {
                std::borrow::Cow::Owned(a.to_vec())
            } else {
                std::borrow::Cow::Borrowed(b)
            };
            let scale = 1. + 0.45 * (1. - (2. * t - 1.).abs());
            let source = |pos: usize, size: usize| {
                let center = size as f32 * 0.5;
                (((pos as f32 + 0.5 - center) / scale + center) as usize).min(size - 1)
            };
            for y in 0..h {
                let row = source(y, h) * w;
                for x in 0..w {
                    let src = (row + source(x, w)) * 8;
                    let dst = (y * w + x) * 8;
                    a[dst..dst + 8].copy_from_slice(&p[src..src + 8]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mask_direction_softness_alpha_and_inversion() {
        let mut settings = TransitionMask {
            asset_id: "map".into(),
            stream_id: "pic".into(),
            direction: MaskDirection::Normal,
            invert: false,
            reverse: false,
            softness: 0,
        };
        let black = [0, 0, 0, 0, 0, 0, 255, 255];
        let matte = black.into_iter().chain([255; 8]).collect::<Vec<_>>();
        let mut pixels = [0u8; 16];
        let white = [255u8; 16];
        apply_mask(&mut pixels, &white, &matte, 2, &settings, false, 0.5);
        assert_eq!(pixels[..8], white[..8]);
        assert_eq!(pixels[8..], [0; 8]);
        settings.direction = MaskDirection::MirrorX;
        pixels.fill(0);
        apply_mask(&mut pixels, &white, &matte, 2, &settings, false, 0.5);
        assert_eq!(pixels[..8], [0; 8]);
        assert_eq!(pixels[8..], white[8..]);
        settings.invert = true;
        pixels.fill(0);
        apply_mask(&mut pixels, &white, &matte, 2, &settings, true, 0.5);
        assert_eq!(pixels[..8], [0; 8]);
        assert_eq!(pixels[8..], white[8..]);
        settings.softness = 100;
        pixels.fill(0);
        apply_mask(&mut pixels, &white, &[128; 16], 2, &settings, true, 0.5);
        assert_eq!(pixels[..6], [255; 6]); // half-transparent white, not dark grey
        assert!((126..=128).contains(&pixels[7]));
    }

    #[test]
    fn mask_alpha_blends_with_dissolve_in_both_modes() {
        let settings = TransitionMask {
            asset_id: "map".into(),
            stream_id: "pic".into(),
            direction: MaskDirection::Normal,
            invert: true,
            reverse: false,
            softness: 0,
        };
        for animated in [false, true] {
            let mut pixels = [0, 0, 0, 0, 0, 0, 255, 255];
            let white = [255; 8];
            let mut mask = [255; 8];
            mask[6..].copy_from_slice(&0u16.to_le_bytes());
            apply_mask(&mut pixels, &white, &mask, 1, &settings, animated, 0.25);
            assert_eq!(u16::from_le_bytes([pixels[0], pixels[1]]), 16384);
            pixels[..6].fill(0);
            mask[6..].copy_from_slice(&32768u16.to_le_bytes());
            apply_mask(&mut pixels, &white, &mask, 1, &settings, animated, 0.25);
            let expected = if animated { 8192 } else { 40960 };
            assert!(u16::from_le_bytes([pixels[0], pixels[1]]).abs_diff(expected) <= 1);
        }
    }

    #[test]
    fn spatial_endpoints_and_direction() {
        let pixels = |start: u8| (start..start + 8).flat_map(|x| [x; 8]).collect::<Vec<_>>();
        let b = pixels(10);
        for k in [
            SpatialTransition::Wipe,
            SpatialTransition::Push,
            SpatialTransition::Dip,
            SpatialTransition::Zoom,
        ] {
            let mut a = pixels(1);
            apply(&mut a, &b, 4, 2, k, 0.);
            assert_eq!(a, pixels(1));
            apply(&mut a, &b, 4, 2, k, 0.5);
            match k {
                SpatialTransition::Wipe => assert_eq!([a[0], a[16], a[32]], [10, 3, 14]),
                SpatialTransition::Push => assert_eq!([a[0], a[16], a[32]], [3, 10, 7]),
                SpatialTransition::Dip => assert_eq!(&a[..8], &[0, 0, 0, 0, 0, 0, 255, 255]),
                SpatialTransition::Zoom => assert!(a[0] >= 10),
            }
            apply(&mut a, &b, 4, 2, k, 1.);
            assert_eq!(a, b);
        }
    }
}
