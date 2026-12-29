//! CPU green/blue screen chroma key for motion layers.
//!
//! Runs in place on straight-alpha linear-light RGBA16LE rasters (8 bytes per
//! pixel), the same buffers the motion engine flattens, so native preview and
//! export share this implementation through `motion_item`. Keying happens in
//! a luminance-independent chroma plane (Rec.709 Cb/Cr derived from linear
//! light, avoiding gamma skew on dark screens). The removal matte multiplies
//! into the existing alpha, never replacing it. Despill trims the key color's
//! dominant channel toward its neighbours on kept pixels only.

/// Removal matte for one linear-light pixel: 0 keeps, 1 keys out.
pub fn key_alpha(key: [f32; 3], rgb: [f32; 3], tolerance: f32, softness: f32) -> f32 {
    let distance = chroma_distance(rgb, key);
    let edge = softness.clamp(0., 1.).max(1e-6);
    let t = ((distance - tolerance.clamp(0., 1.)) / edge).clamp(0., 1.);
    1. - t * t * (3. - 2. * t)
}

fn chroma_distance(rgb: [f32; 3], key: [f32; 3]) -> f32 {
    let cbcr = |p: [f32; 3]| {
        let y = p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722;
        [(p[2] - y) / 1.8556, (p[0] - y) / 1.5748]
    };
    let (a, b) = (cbcr(rgb), cbcr(key));
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn read(px: &[u8]) -> [f32; 4] {
    std::array::from_fn(|c| u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]) as f32 / 65535.)
}

fn write(px: &mut [u8], v: [f32; 4]) {
    for (c, f) in v.iter().enumerate() {
        let q = (f.clamp(0., 1.) * 65535.).round() as u16;
        let b = q.to_le_bytes();
        px[c * 2] = b[0];
        px[c * 2 + 1] = b[1];
    }
}

/// Apply the key in place. `key` is linear-light RGB; `matte` selects the
/// diagnostic view (white foreground, black keyed out, opaque).
pub fn apply(
    pixels: &mut [u8],
    key: [f32; 3],
    tolerance: f32,
    softness: f32,
    spill: f32,
    matte: bool,
) {
    let spill = spill.clamp(0., 1.);
    let dominant = if key[1] >= key[0] && key[1] >= key[2] {
        1
    } else if key[2] >= key[0] {
        2
    } else {
        0
    };
    for px in pixels.chunks_exact_mut(8) {
        let p = read(px);
        let m = key_alpha(key, [p[0], p[1], p[2]], tolerance, softness);
        if matte {
            let v = 1. - m;
            write(px, [v, v, v, 1.]);
            continue;
        }
        let mut rgb = [p[0], p[1], p[2]];
        let others = if dominant == 0 {
            rgb[1].max(rgb[2])
        } else if dominant == 1 {
            rgb[0].max(rgb[2])
        } else {
            rgb[0].max(rgb[1])
        };
        let excess = (rgb[dominant] - others).max(0.);
        rgb[dominant] -= spill * (1. - m) * excess;
        write(px, [rgb[0], rgb[1], rgb[2], p[3] * (1. - m)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREEN: [f32; 3] = [0., 1., 0.];
    fn pack(v: [f32; 4]) -> Vec<u8> {
        let mut px = [0u8; 8];
        write(&mut px, v);
        px.to_vec()
    }
    fn unpack(buf: &[u8]) -> [f32; 4] {
        read(&buf[..8])
    }
    fn keyed(rgb: [f32; 3], alpha: f32) -> [f32; 4] {
        let mut buf = pack([rgb[0], rgb[1], rgb[2], alpha]);
        apply(&mut buf, GREEN, 0.2, 0.1, 0.5, false);
        unpack(&buf)
    }

    #[test]
    fn pure_key_is_removed_foreground_is_kept() {
        assert!(keyed([0., 1., 0.], 1.)[3] < 0.01);
        let red = keyed([1., 0., 0.], 1.);
        assert!((red[3] - 1.).abs() < 0.01);
        assert!((red[0] - 1.).abs() < 0.01 && red[1] < 0.01 && red[2] < 0.01);
    }

    #[test]
    fn existing_alpha_is_preserved_proportionally() {
        let half = keyed([0., 1., 0.], 0.5);
        assert!(half[3] < 0.01);
        let red = keyed([1., 0., 0.], 0.5);
        assert!((red[3] - 0.5).abs() < 0.01);
        let clear = keyed([1., 0., 0.], 0.);
        assert_eq!(clear[3], 0.);
    }

    #[test]
    fn spill_is_trimmed_on_kept_pixels_only() {
        let kept = keyed([0.4, 0.7, 0.1], 1.);
        assert!((kept[3] - 1.).abs() < 0.01);
        assert!(kept[1] < 0.7 && (kept[1] - 0.55).abs() < 0.02);
        assert!((kept[0] - 0.4).abs() < 0.01);
    }

    #[test]
    fn matte_view_shows_foreground_white() {
        let mut buf = pack([0., 1., 0., 1.]);
        apply(&mut buf, GREEN, 0.2, 0.1, 0.5, true);
        let back = unpack(&buf);
        assert!(back[0] < 0.01 && back[3] == 1.);
        let mut buf = pack([1., 0., 0., 1.]);
        apply(&mut buf, GREEN, 0.2, 0.1, 0.5, true);
        let fore = unpack(&buf);
        assert!(fore[0] > 0.99 && fore[3] == 1.);
    }

    #[test]
    fn zero_softness_keys_exact_color_only() {
        let mut buf = pack([0., 0.9, 0., 1.]);
        apply(&mut buf, GREEN, 0., 0., 0., false);
        assert!((unpack(&buf)[3] - 1.).abs() < 0.01);
    }
}
