//! Both inputs are straight alpha, linear, RGBA16, on the same canvas.
//! Existing grading and transforms have already run on each shot.
use ovp_format::SpatialTransition;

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
