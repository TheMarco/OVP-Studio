//! Motion processing on straight-alpha linear RGBA16LE rasters.
//! Shared fixed instruction set. Project strings are never compiled as shader source.
use ovp_format::{ErrorCode, OvpError, OvpResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    Blend = 1,
    Mask,
    Finish,
    Camera,
    Depth,
    Pin,
    Background,
    Shader,
}

#[derive(Clone, Debug)]
pub struct Pass {
    pub kind: Kind,
    pub controls: [f32; 32],
    pub code: Vec<[f32; 2]>,
}
impl Pass {
    pub fn new(kind: Kind, values: &[f32]) -> Self {
        let mut controls = [0.; 32];
        controls[..values.len()].copy_from_slice(values);
        Self {
            kind,
            controls,
            code: Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct Engine {
    #[cfg(feature = "wgpu-gpu")]
    gpu: Option<compute::Kernel>,
    #[cfg(feature = "wgpu-gpu")]
    tried: bool,
}
impl Engine {
    pub fn run(
        &mut self,
        w: u32,
        h: u32,
        input: &[u8],
        aux: Option<&[u8]>,
        fx: &Pass,
    ) -> OvpResult<Vec<u8>> {
        let len = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(8));
        if w == 0
            || h == 0
            || len != Some(input.len())
            || aux.is_some_and(|a| a.len() != input.len())
            || (aux.is_none()
                && (matches!(fx.kind, Kind::Depth | Kind::Blend)
                    || (fx.kind == Kind::Mask && fx.controls[0] >= 2.)))
            || fx.code.len() > 64
            || !fx.controls.iter().all(|v| v.is_finite())
        {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "invalid motion frame or controls",
            ));
        }
        #[cfg(feature = "wgpu-gpu")]
        {
            if !self.tried {
                self.tried = true;
                let pref = std::env::var("OVP_COMPOSITOR").unwrap_or_default();
                if pref != "cpu" {
                    self.gpu = pollster::block_on(compute::Kernel::new(pref == "wgpu"));
                }
            }
            if let Some(kernel) = self.gpu.as_mut().filter(|gpu| gpu.supports(input.len())) {
                if let Some(result) = kernel.run(w, h, input, aux, fx) {
                    return Ok(result);
                }
                self.gpu = None;
                eprintln!("Motion effects switched to CPU after a device error");
            }
        }
        Ok(reference(w, h, input, aux.unwrap_or(input), fx))
    }
}

type Rgba = [f32; 4];
fn clamp(v: f32) -> f32 {
    v.clamp(0., 1.)
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn luma(p: Rgba) -> f32 {
    p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722
}
fn fract(x: f32) -> f32 {
    x - x.floor()
}
fn read(px: &[u8], i: usize) -> Rgba {
    std::array::from_fn(|c| {
        u16::from_le_bytes([px[i * 8 + c * 2], px[i * 8 + c * 2 + 1]]) as f32 / 65535.
    })
}
fn noise(i: u32) -> f32 {
    let mut n = i.wrapping_mul(747796405).wrapping_add(2891336453);
    n = ((n >> ((n >> 28) + 4)) ^ n).wrapping_mul(277803737);
    ((n >> 22) ^ n) as f32 / 4294967296.
}

fn expression(fx: &Pass, p: Rgba, x: f32, y: f32) -> Rgba {
    let mut stack = [[0f32; 3]; 16];
    let mut n = 0usize;
    let u = fx.controls;
    for &[op, v] in &fx.code {
        let op = op as usize;
        let eat = match op {
            0..=8 => 0,
            9..=18 => 1,
            19..=23 => 2,
            _ => 3,
        };
        if eat > n || n - eat >= 16 {
            return p;
        }
        n -= eat;
        let a = stack[n];
        let b = stack[(n + 1).min(15)];
        let c = stack[(n + 2).min(15)];
        stack[n] = std::array::from_fn(|k| {
            match op {
                0 => v,
                1 => p[k],
                2 => x,
                3 => y,
                4..=8 => u[op - 4],
                9 => a[k].sin(),
                10 => a[k].cos(),
                11 => a[k].abs(),
                12 => fract(a[k]),
                13 => 1. - a[k],
                14 => luma([a[0], a[1], a[2], 1.]),
                15..=17 => a[op - 15],
                18 => clamp(a[k]),
                19 => a[k] + b[k],
                20 => a[k] - b[k],
                21 => a[k] * b[k],
                22 => a[k].min(b[k]),
                23 => a[k].max(b[k]),
                24 => [a[0], b[0], c[0]][k],
                _ => mix(a[k], b[k], c[k]),
            }
            .clamp(-10000., 10000.)
        });
        n += 1;
    }
    [
        mix(p[0], stack[0][0], u[5]),
        mix(p[1], stack[0][1], u[5]),
        mix(p[2], stack[0][2], u[5]),
        p[3],
    ]
}

fn reference(w: u32, h: u32, input: &[u8], aux: &[u8], fx: &Pass) -> Vec<u8> {
    let u = &fx.controls;
    let (fw, fh) = (w as f32, h as f32);
    let mut out = vec![0u8; input.len()];
    for (i, px) in out.chunks_exact_mut(8).enumerate() {
        let (col, row) = (i % w as usize, i / w as usize);
        let (x, y) = ((col as f32 + 0.5) / fw, (row as f32 + 0.5) / fh);
        let at = |s: f32, t: f32| {
            read(
                input,
                (s * fw).clamp(0., fw - 1.) as usize
                    + w as usize * (t * fh).clamp(0., fh - 1.) as usize,
            )
        };
        let p = read(input, i);
        let mut q = p;
        match fx.kind {
            Kind::Blend => {
                let b = read(aux, i);
                let a = b[3] * u[1];
                q[3] = p[3] + a * (1. - p[3]);
                for k in 0..3 {
                    let (s, d) = (b[k], p[k]);
                    let blend = match u[0] as u32 {
                        1 => s + d - s * d,
                        2 => (s + d).min(1.),
                        3 => s.max(d),
                        4 => (s - d).abs(),
                        5 => s * d,
                        6 => {
                            if d < 0.5 {
                                2. * d * s
                            } else {
                                1. - 2. * (1. - d) * (1. - s)
                            }
                        }
                        _ => s,
                    };
                    q[k] = (p[3] * d * (1. - a) + a * mix(s, blend, p[3])) / q[3].max(1e-7);
                }
                if u[0] == 7. {
                    for k in 0..4 {
                        q[k] = mix(p[k], b[k], u[1])
                    }
                }
            }
            Kind::Mask => {
                let dx = (x - u[1]).abs() * 2. / u[3];
                let dy = (y - u[2]).abs() * 2. / u[4];
                let m = match u[0] as u32 {
                    2 => luma(read(aux, i)),
                    3 => read(aux, i)[3],
                    mode => clamp(
                        (1. - if mode == 1 { dx.max(dy) } else { dx.hypot(dy) })
                            / u[5].max(0.00001),
                    ),
                };
                q[3] *= if u[6] > 0. { 1. - m } else { m };
            }
            Kind::Camera => {
                let (mut dx, mut dy) = (x - u[0], y - u[1]);
                let r = dx.hypot(dy);
                if u[7] >= 2. {
                    let period = std::f32::consts::TAU / u[7];
                    let angle =
                        ((dy.atan2(dx) + period * 0.5).rem_euclid(period) - period * 0.5).abs();
                    dx = angle.cos() * r;
                    dy = angle.sin() * r;
                }
                let factor = (1. + u[4] * 0.18 * (-350. * (r - u[5]).powi(2)).exp()) / u[2];
                let mut sx = u[0]
                    + dx * factor
                    + u[8]
                    + (noise((row as u32 / 8).wrapping_add(u[10] as u32)) - 0.5) * u[3] * 0.24;
                let mut sy = u[1] + dy * factor + u[9];
                match u[6] as u32 {
                    1 => sx = 1. - sx,
                    2 => sy = 1. - sy,
                    3 => sx = 0.5 + (sx - 0.5).abs(),
                    _ => {}
                }
                q = at(sx, sy);
            }
            Kind::Finish => {
                let mut blur = [0.; 3];
                let mut glow = [0.; 3];
                let mut glints = [0.; 3];
                if u[0] + u[1] + u[6] + u[7] + u[8] > 0. {
                    let span = 0.004 * fh;
                    for j in [-2f32, -1., 0., 1., 2.] {
                        for k in [-2f32, -1., 0., 1., 2.] {
                            let v = at(x + j * span / fw, y + k * span / fh);
                            let bright = (luma(v) - u[2]).max(0.) * v[3];
                            for c in 0..3 {
                                blur[c] += v[c] * 0.04;
                                glow[c] += v[c] * bright * 0.04;
                                if j == 0. || k == 0. {
                                    glints[c] += v[c] * bright / 9.;
                                }
                            }
                        }
                    }
                }
                let d = (x - 0.5).powi(2) + (y - 0.5).powi(2);
                let grain = u[3] * (noise((i as u32).wrapping_add(u[12] as u32)) - 0.5) * 0.25;
                let scan = if row % 2 == 0 { 1. } else { 1. - u[11] * 0.7 };
                for c in 0..3 {
                    let ch = if u[5] > 0. {
                        at(x + (1. - c as f32) * u[5], y)[c]
                    } else {
                        p[c]
                    };
                    let base = mix(ch, blur[c], u[8]) + (ch - blur[c]) * u[7];
                    let light = glow[c] * (u[0] + u[1] * [1., 0.24, 0.04][c]) + u[6] * glints[c];
                    let v = clamp((base + light + grain) * scan * (1. - u[4] * d * 2.));
                    q[c] = mix(mix(v, 1. - v, u[10]), 1., u[9]);
                }
            }
            Kind::Depth => {
                let z = luma(read(aux, i));
                let d = (z - u[1]).abs();
                match u[0] as u32 {
                    0 => {
                        let mut sum = [0f32; 3];
                        for dy in -2..=2 {
                            for dx in -2..=2 {
                                let v = at(
                                    x + dx as f32 * d * u[2] * 0.009 * fh / fw,
                                    y + dy as f32 * d * u[2] * 0.009,
                                );
                                for c in 0..3 {
                                    sum[c] += v[c] * 0.04
                                }
                            }
                        }
                        q[..3].copy_from_slice(&sum);
                    }
                    k => {
                        let prev = if col == 0 { z } else { luma(read(aux, i - 1)) };
                        let strength = match k {
                            1 => 1. - z,
                            2 => clamp((prev - z).abs() * 24.),
                            3 => z * 0.65 + (prev - z) * 4.,
                            4 => clamp(1. - (z - fract(u[8])).abs() * 22.),
                            _ => {
                                let mut lit = 0.;
                                for j in 0..12 {
                                    let s = j as f32 / 12.;
                                    let ix = (mix(x, u[6], s) * fw).clamp(0., fw - 1.) as usize;
                                    let iy = (mix(y, u[7], s) * fh).clamp(0., fh - 1.) as usize;
                                    lit += (1. - luma(read(aux, iy * w as usize + ix))) / 12.;
                                }
                                lit * (1. - z)
                            }
                        } * u[2];
                        for c in 0..3 {
                            q[c] = if k == 1 {
                                mix(p[c], u[c + 3], strength)
                            } else {
                                p[c] + strength * u[c + 3]
                            };
                        }
                    }
                }
            }
            Kind::Pin => {
                let denom = u[6] * x + u[7] * y + u[8];
                let (s, t) = (
                    (u[0] * x + u[1] * y + u[2]) / denom,
                    (u[3] * x + u[4] * y + u[5]) / denom,
                );
                q = if (0.0..1.).contains(&s) && (0.0..1.).contains(&t) {
                    at(s, t)
                } else {
                    [0.; 4]
                };
            }
            Kind::Background => {
                let t = u[1];
                let k = u[2];
                let d = (x - 0.5).hypot(y - 0.5);
                let a = match u[0] as u32 {
                    1 => {
                        if fract(x * k).min(fract(y * k + t * 0.1)) < 0.055 {
                            1.
                        } else {
                            0.
                        }
                    }
                    2 => 0.5 + 0.25 * ((x * k + t).sin() + (y * k - t + d * k).cos()),
                    3 => 0.5 + 0.5 * (k * d.max(0.001).ln() + t).cos(),
                    _ => 0.,
                };
                for c in 0..4 {
                    q[c] = mix(u[c + 3], u[c + 7], a)
                }
            }
            Kind::Shader => q = expression(fx, p, x, y),
        }
        for k in 0..4 {
            px[k * 2..k * 2 + 2]
                .copy_from_slice(&((clamp(q[k]) * 65535.).round() as u16).to_le_bytes())
        }
    }
    out
}

#[cfg(feature = "wgpu-gpu")]
mod compute;

#[test]
#[cfg(feature = "wgpu-gpu")]
fn wgpu_motion_matches_reference() {
    let Some(mut kernel) = pollster::block_on(compute::Kernel::new(true)) else {
        assert!(
            std::env::var_os("OVP_REQUIRE_GPU").is_none(),
            "GPU required"
        );
        eprintln!("GPU unavailable");
        return;
    };
    let (w, h) = (31, 17);
    let src: Vec<u8> = (0..w * h * 8).map(|j| (noise(j) * 256.) as u8).collect();
    let aux: Vec<_> = src.iter().copied().rev().collect();
    let mut tests = vec![
        Pass::new(Kind::Mask, &[0., 0.45, 0.6, 0.9, 0.55, 0.32, 1.]),
        Pass::new(Kind::Mask, &[2., 0.45, 0.6, 0.9, 0.55, 0.32, 0.]),
        Pass::new(
            Kind::Finish,
            &[
                0.35, 0.15, 0.48, 0.2, 0.7, 0.035, 0.3, 0.25, 0.4, 0.1, 0.05, 0.2, 73.,
            ],
        ),
        Pass::new(
            Kind::Camera,
            &[0.5, 0.5, 1.33, 0.8, 0.1, 0.4, 1., 0., 0.024, 0.08, 67.],
        ),
        Pass::new(
            Kind::Pin,
            &[1.12, 0.04, -0.03, 0.1, 1.1, -0.03, 0.12, 0.02, 1.],
        ),
        Pass::new(
            Kind::Background,
            &[2., 0.6, 8., 0., 0.1, 0.2, 1., 0.8, 0.6, 0.4, 1.],
        ),
    ];
    for mode in 0..8 {
        tests.push(Pass::new(Kind::Blend, &[mode as f32, 0.75]));
    }
    for mode in 0..6 {
        tests.push(Pass::new(
            Kind::Depth,
            &[mode as f32, 0.4, 0.6, 0.75, 0.3, 0.45, 0.315, 0.762, 0.4],
        ));
    }
    let mut shader = Pass::new(Kind::Shader, &[1., 0.3, 0., 0., 0., 0.8]);
    shader.code = vec![[1., 0.], [2., 0.], [5., 0.], [21., 0.], [19., 0.], [9., 0.]];
    tests.push(shader);
    for fx in tests {
        let got = kernel.run(w, h, &src, Some(&aux), &fx).unwrap();
        let expected = reference(w, h, &src, &aux, &fx);
        let worst = got
            .chunks_exact(2)
            .zip(expected.chunks_exact(2))
            .map(|(a, b)| {
                u16::from_le_bytes([a[0], a[1]]).abs_diff(u16::from_le_bytes([b[0], b[1]]))
            })
            .max()
            .unwrap();
        assert!(worst < 12, "{fx:?} error {worst}");
    }
}
