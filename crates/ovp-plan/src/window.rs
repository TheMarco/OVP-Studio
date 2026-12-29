//! Per-shot secondary correction in straight linear RGBA16. Coordinates
//! are normalized to the canvas. Feather distances are in picture heights.
pub(super) struct Window {
    pub coords: Vec<[f32; 2]>,
    pub feather: f32,
    pub invert: bool,
    pub hue: f32,
    pub width: f32,
    pub softness: f32,
    pub gain: f32,
    pub saturation: f32,
    pub curve: [f32; 5],
}
/// Closed uniform Catmull-Rom curve. Match the editor's cubic handles.
pub(super) fn outline(points: Vec<[f32; 2]>, spline: bool) -> Vec<[f32; 2]> {
    if !spline || points.len() < 3 {
        return points;
    }
    let n = points.len();
    let mut path = Vec::with_capacity(n * 8);
    for i in 0..n {
        let [a, b, c, d] = [n - 1, 0, 1, 2].map(|k| points[(i + k) % n]);
        for step in 0..8 {
            let t = step as f32 / 8.;
            path.push(std::array::from_fn(|j| {
                b[j] + 0.5
                    * t
                    * ((c[j] - a[j])
                        + t * ((2. * a[j] - 5. * b[j] + 4. * c[j] - d[j])
                            + t * (3. * (b[j] - c[j]) + d[j] - a[j])))
            }));
        }
    }
    path
}
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}
impl Window {
    fn weight(&self, [x, y]: [f32; 2], aspect: f32, rgb: [f32; 3], edges: &[usize]) -> f32 {
        let mut inside = false;
        let mut distance = f32::MAX;
        for &i in edges {
            let [x1, y1] = self.coords[i];
            let [x2, y2] = self.coords[(i + 1) % self.coords.len()];
            if (y1 > y) != (y2 > y) && x < x1 + (y - y1) * (x2 - x1) / (y2 - y1) {
                inside = !inside
            }
            if self.feather > 0. {
                let (dx, dy) = ((x2 - x1) * aspect, y2 - y1);
                let (px, py) = ((x - x1) * aspect, y - y1);
                let k = ((px * dx + py * dy) / (dx * dx + dy * dy).max(1e-12)).clamp(0., 1.);
                distance = distance.min((px - k * dx).powi(2) + (py - k * dy).powi(2));
            }
        }
        let mask = if self.feather <= 0. {
            u8::from(inside) as f32
        } else {
            smooth(0.5 + distance.sqrt() / self.feather * if inside { 1. } else { -1. })
        };
        let mask = if self.invert { 1. - mask } else { mask };
        if self.width >= 180. || mask == 0. {
            return mask;
        }
        let [r, g, b] = rgb;
        let max = r.max(g).max(b);
        let chroma = max - r.min(g).min(b);
        if chroma < 0.0001 {
            return 0.;
        }
        let hue = 60.
            * if max == r {
                (g - b) / chroma
            } else if max == g {
                (b - r) / chroma + 2.
            } else {
                (r - g) / chroma + 4.
            };
        let gap = ((hue - self.hue + 180.).rem_euclid(360.) - 180.).abs();
        mask * (1. - smooth((gap - self.width) / self.softness.max(0.0001)))
    }
    pub(super) fn apply(&self, pixels: &mut [u8], w: u32, h: u32, mode: &str) {
        let aspect = w as f32 / h as f32;
        let mut edges = Vec::with_capacity(self.coords.len());
        // An edge can only affect scanlines within its vertical extent plus
        // half the feather width. Outside that band the smoothstep is saturated.
        for (row, line) in pixels.chunks_exact_mut(w as usize * 8).enumerate() {
            let y = (row as f32 + 0.5) / h as f32;
            edges.clear();
            for i in 0..self.coords.len() {
                let a = self.coords[i][1];
                let b = self.coords[(i + 1) % self.coords.len()][1];
                if y >= a.min(b) - self.feather * 0.5 && y <= a.max(b) + self.feather * 0.5 {
                    edges.push(i)
                }
            }
            for (i, p) in line.chunks_exact_mut(8).enumerate() {
                let x = i as f32 + 0.5;
                let mut rgba: [f32; 4] = std::array::from_fn(|c| {
                    u16::from_le_bytes([p[2 * c], p[2 * c + 1]]) as f32 / 65535.
                });
                let [r, g, b, _] = rgba;
                let mask = self.weight([x / w as f32, y], aspect, [r, g, b], &edges);
                match mode {
                    "matte" => rgba = [mask, mask, mask, 1.],
                    "cutout" => rgba[3] *= mask,
                    _ if mask > 0. => {
                        let luma = r * 0.2126 + g * 0.7152 + b * 0.0722;
                        for v in &mut rgba[..3] {
                            let pos = ((luma + (*v - luma) * self.saturation) * self.gain)
                                .clamp(0., 1.)
                                * 4.;
                            let j = (pos as usize).min(3);
                            let adjusted = self.curve[j]
                                + (self.curve[j + 1] - self.curve[j]) * (pos - j as f32);
                            *v += (adjusted - *v) * mask;
                        }
                    }
                    _ => continue,
                }
                for (v, out) in rgba.iter().zip(p.chunks_exact_mut(2)) {
                    out.copy_from_slice(&((v.clamp(0., 1.) * 65535.).round() as u16).to_le_bytes())
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_spline_visits_all_concave_points() {
        let points = vec![[0., 0.], [1., 0.], [1., 1.], [0.5, 0.3], [0., 1.]];
        let path = outline(points.clone(), true);
        assert_eq!(path.len(), 40);
        assert_eq!(path.iter().step_by(8).copied().collect::<Vec<_>>(), points);
        assert_ne!(path[4], [0.5, 0.]);
    }
    #[test]
    fn hue_wrap_and_inverted_window_respect_original_alpha() {
        let mut win = Window {
            coords: vec![[0., 0.], [0.5, 0.], [0.5, 1.], [0., 1.]],
            feather: 0.,
            invert: false,
            hue: 355.,
            width: 10.,
            softness: 4.,
            gain: 2.,
            saturation: 1.,
            curve: [0., 0.25, 0.5, 0.75, 1.],
        };
        let red = [0u8, 64, 0, 0, 0, 0, 0, 128];
        let mut pixels = red.repeat(2);
        win.apply(&mut pixels, 2, 1, "grade");
        assert_eq!(pixels[1], 128);
        assert_eq!(&pixels[8..], &red);
        assert_eq!(win.weight([0.2, 0.5], 1., [0., 1., 0.], &[0, 1, 2, 3]), 0.);
        win.invert = true;
        win.apply(&mut pixels, 2, 1, "cutout");
        assert_eq!(pixels[7], 0);
        assert_eq!(pixels[15], 128);
        win.feather = 0.1;
        assert_eq!(win.weight([0.5, 0.5], 1., [1., 0., 0.], &[0, 1, 2, 3]), 0.5);
    }
}
