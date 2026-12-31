//! Motion layers use the same decoded pictures and ordered stack in preview and export.
use super::*;
mod shader;
use ovp_domain::motion::{definition, number, option, program, value};
use ovp_format::Effect;
use ovp_metal::motion::{Kind, Pass};

fn color(fx: &Effect, key: &str) -> [u8; 4] {
    parse_rgba_hex(option(fx, key)).into()
}
fn linear(fx: &Effect, key: &str) -> [f32; 4] {
    let mut a = color(fx, key).map(|v| v as f32 / 255.);
    for v in &mut a[..3] {
        *v = if *v <= 0.04045 {
            *v / 12.92
        } else {
            ((*v + 0.055) / 1.055).powf(2.4)
        }
    }
    a
}
fn choice(fx: &Effect, key: &str) -> f32 {
    definition(&fx.effect_type).unwrap()["params"][key]["values"]
        .as_array()
        .unwrap()
        .iter()
        .position(|x| x == option(fx, key))
        .unwrap_or(0) as f32
}
fn find<'a>(clip: &'a Clip, kind: &str) -> Option<&'a Effect> {
    clip.effects
        .values()
        .find(|fx| fx.enabled && fx.effect_type == kind)
}
pub(super) fn resolve(clip: &Clip, at: i64) -> Clip {
    let mut out = clip.clone();
    for fx in clip
        .effects
        .values()
        .filter(|f| f.enabled && f.effect_type == "motion.link")
    {
        let lo = number(fx, "low", at);
        let v = lo + (number(fx, "high", at) - lo) * number(fx, "envelope", at).clamp(0., 1.);
        if let Some(dst) = out.effects.get_mut(option(fx, "target")) {
            dst.params
                .insert(option(fx, "param").into(), serde_json::json!(v));
        }
    }
    out
}

/// Read the resolved effect at the tap's local time, including audio links.
pub(super) fn trail_taps(fx: &Effect, at: i64) -> impl Iterator<Item = (i64, i64)> {
    let step = number(fx, "step", at).round() as i64;
    let count = number(fx, "count", at).round() as i64;
    (1..=count).rev().filter_map(move |offset| {
        let delta = offset * step;
        (delta <= at).then_some((offset, delta))
    })
}

pub(super) fn title(clip: &Clip, at: i64) -> Option<titles::Motion<'_>> {
    let f = find(clip, "motion.type")?;
    let n = |k| number(f, k, at);
    let word = value(f, "words")
        .as_array()?
        .iter()
        .position(|p| p[0].as_i64().unwrap_or(0) <= at && at < p[1].as_i64().unwrap_or(0));
    Some(titles::Motion {
        mode: option(f, "mode"),
        progress: n("progress"),
        phase: n("phase"),
        amount: n("amount"),
        tracking: n("tracking"),
        weight: n("weight"),
        width: n("width"),
        accent: color(f, "accent"),
        word,
        center: [n("x"), n("y")],
        max_width: n("maxWidth"),
    })
}
fn item(w: u32, h: u32, pixels: Vec<u8>, transfer: TransferMode) -> SceneItem {
    SceneItem {
        sw: w,
        sh: h,
        src: SceneSource::Pixels(pixels),
        transfer_in: transfer,
        ..SceneItem::transparent(0, 0)
    }
}
fn inverse(pin: [f32; 8]) -> OvpResult<[f32; 9]> {
    let [x, y, b, c, d, e, f, g] = pin;
    let (dx, dy) = (x - b + d - f, y - c + e - g);
    let det = (b - d) * (g - e) - (f - d) * (c - e);
    let h = (dx * (g - e) - (f - d) * dy) / det;
    let k = ((b - d) * dy - dx * (c - e)) / det;
    let (a, b, c, d) = (b - x + h * b, f - x + k * f, c - y + h * c, g - y + k * g);
    let m = [
        d - y * k,
        x * k - b,
        b * y - x * d,
        y * h - c,
        a - x * h,
        x * c - a * y,
        c * k - d * h,
        b * h - a * k,
        a * d - b * c,
    ];
    if !m.iter().all(|n| n.is_finite()) || (a * m[0] + b * m[3] + x * m[6]).abs() < 1e-10 {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "corner pin points collapse the image",
        ));
    }
    Ok(m)
}

fn pass(fx: &Effect, at: i64, length: i64, t: f32) -> OvpResult<Pass> {
    let n = |key| number(fx, key, at);
    let seed = ((at as u32).wrapping_mul(2891336453) & 0xffffff) as f32;
    Ok(match fx.effect_type.as_str() {
        "motion.mask" => Pass::new(
            Kind::Mask,
            &[
                choice(fx, "shape"),
                n("x"),
                n("y"),
                n("width"),
                n("height"),
                n("feather"),
                choice(fx, "invert"),
            ],
        ),
        "motion.finish" => Pass::new(
            Kind::Finish,
            &[
                n("bloom"),
                n("halation"),
                n("threshold"),
                n("grain"),
                n("vignette"),
                n("aberration"),
                n("glints"),
                n("sharpen"),
                n("glass"),
                n("flash"),
                n("invert"),
                n("scanlines"),
                seed,
            ],
        ),
        "motion.camera" => Pass::new(
            Kind::Camera,
            &[
                n("x"),
                n("y"),
                n("punch"),
                n("glitch"),
                n("shockwave"),
                n("radius"),
                choice(fx, "mirror"),
                n("segments"),
                seed.sin() * n("shake"),
                (seed * 0.71).cos() * n("shake"),
                seed,
            ],
        ),
        "motion.transition" => {
            let distance = match option(fx, "edge") {
                "in" => at,
                "out" => length - 1 - at,
                _ => at.min(length - 1 - at),
            };
            let v = (1. - distance as f32 / n("frames")).clamp(0., 1.);
            let a = v * n("strength");
            match option(fx, "style") {
                "flash" => Pass::new(Kind::Finish, &[0., 0., 1., 0., 0., 0., 0., 0., 0., a]),
                "glitch" => Pass::new(
                    Kind::Camera,
                    &[0.5, 0.5, 1., a, 0., 0., 0., 0., 0., 0., seed],
                ),
                "punch" => Pass::new(Kind::Camera, &[0.5, 0.5, 1. + a * 0.7]),
                _ => Pass::new(Kind::Camera, &[0.5, 0.5, 1., 0., a, 0.7 * (1. - v)]),
            }
        }
        "motion.depth" => {
            let [r, g, b, _] = linear(fx, "color");
            Pass::new(
                Kind::Depth,
                &[
                    choice(fx, "mode"),
                    n("focus"),
                    n("amount"),
                    r,
                    g,
                    b,
                    n("x"),
                    n("y"),
                    t,
                ],
            )
        }
        "motion.pin" => Pass::new(
            Kind::Pin,
            &inverse([
                n("x0"),
                n("y0"),
                n("x1"),
                n("y1"),
                n("x2"),
                n("y2"),
                n("x3"),
                n("y3"),
            ])?,
        ),
        "motion.background" => {
            let [r, g, b, a] = linear(fx, "color");
            let [r2, g2, b2, a2] = linear(fx, "accent");
            Pass::new(
                Kind::Background,
                &[
                    choice(fx, "kind"),
                    t * n("speed"),
                    n("scale"),
                    r,
                    g,
                    b,
                    a,
                    r2,
                    g2,
                    b2,
                    a2,
                ],
            )
        }
        "motion.shader" => {
            let mut p = Pass::new(
                Kind::Shader,
                &[t, n("a"), n("b"), n("c"), n("d"), n("amount")],
            );
            p.code = program(option(fx, "program"))?;
            p
        }
        _ => return Err(OvpError::new(ErrorCode::EffectUnavailable, &fx.effect_type)),
    })
}

impl SceneRenderer {
    fn flatten(&mut self, item: &SceneItem, w: u32, h: u32) -> OvpResult<Vec<u8>> {
        self.gpu.composite_encoded(
            w,
            h,
            &[build_layer(item, false)],
            None,
            TransferMode::Linear,
            false,
            true,
        )
    }

    fn stack_pixels(&mut self, project: &Project, plan: ScenePlan) -> OvpResult<Vec<u8>> {
        if plan.contributions.is_empty() {
            Ok(vec![0; plan.canvas_w as usize * plan.canvas_h as usize * 8])
        } else {
            self.composite_plan(project, &plan, TransferMode::Linear, false, true, false)
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn motion_layer(
        &mut self,
        project: &Project,
        dir: &Path,
        clip: &Clip,
        frame: i64,
        fps: Rational,
        w: u32,
        h: u32,
        depth: usize,
        visited: &mut Vec<String>,
        warnings: &mut Vec<String>,
        stack: &mut Vec<Contribution>,
    ) -> OvpResult<SceneItem> {
        let at = frame - clip.start;
        let adj = find(clip, "motion.adjustment").is_some();
        if !adj && find(clip, "motion.blend").is_none() {
            return self.decode_item(
                project, dir, clip, frame, fps, w, h, depth, visited, warnings,
            );
        }
        let plan = ScenePlan {
            contributions: std::mem::take(stack),
            captions: vec![],
            canvas_w: w,
            canvas_h: h,
        };
        let base = self.stack_pixels(project, plan)?;
        let img = if adj {
            self.motion_item(
                project,
                dir,
                clip,
                frame,
                fps,
                w,
                h,
                depth,
                visited,
                warnings,
                Some(&base),
            )?
        } else {
            self.decode_item(
                project, dir, clip, frame, fps, w, h, depth, visited, warnings,
            )?
        };
        let resolved = resolve(clip, at);
        let (mode, mix) = if let Some(f) = find(&resolved, "motion.adjustment") {
            (7., number(f, "mix", at) * img.params.fade)
        } else {
            let f = find(&resolved, "motion.blend").unwrap();
            (choice(f, "mode"), number(f, "mix", at))
        };
        let mut img = img;
        if adj {
            img.params.fade = 1.;
        }
        let top = self.flatten(&img, w, h)?;
        let output = self.motion.run(
            w,
            h,
            &base,
            Some(&top),
            &Pass::new(Kind::Blend, &[mode, mix]),
        )?;
        Ok(item(w, h, output, TransferMode::Linear))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn motion_item(
        &mut self,
        project: &Project,
        dir: &Path,
        original: &Clip,
        frame: i64,
        fps: Rational,
        w: u32,
        h: u32,
        depth: usize,
        visited: &mut Vec<String>,
        warnings: &mut Vec<String>,
        base: Option<&[u8]>,
    ) -> OvpResult<SceneItem> {
        let at = frame - original.start;
        let time = at as f32 / fps.to_f64() as f32;
        let clip = resolve(original, at);
        let mut step = clip.clone();
        step.effect_order.clear();
        step.fades = None;
        let mut img = if let Some(buf) = base {
            item(w, h, buf.to_vec(), TransferMode::Linear)
        } else if find(original, "motion.adjustment").is_some() {
            // Shader Studio and history taps evaluate the prefix independently
            // of motion_layer. A generator alone would be transparent here.
            let sid = visited
                .last()
                .cloned()
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "Missing sequence"))?;
            let (plan, mut lower_warnings) = self.plan_scene_until(
                project,
                &sid,
                frame,
                dir,
                depth,
                visited,
                Some((&original.track_id, w, h)),
            )?;
            warnings.append(&mut lower_warnings);
            item(
                w,
                h,
                self.stack_pixels(project, plan)?,
                TransferMode::Linear,
            )
        } else {
            self.decode_source(
                project, dir, &step, frame, fps, w, h, depth, visited, warnings,
            )?
        };
        for (index, id) in clip.effect_order.iter().enumerate() {
            let fx = &clip.effects[id];
            let kind = fx.effect_type.as_str();
            if !fx.enabled
                || matches!(
                    kind,
                    "motion.link"
                        | "motion.type"
                        | "motion.adjustment"
                        | "motion.blend"
                        | "core.timewarp"
                )
            {
                continue;
            }
            let n = |key| number(fx, key, at);
            if kind == ovp_domain::shader::KIND {
                let package = shaders::installed(fx.package_hash.as_deref().unwrap_or(""))?;
                let mut prefix = original.clone();
                prefix.effect_order.truncate(index);
                prefix.fades = None;
                let pixels = self.shader_pixels(
                    project, dir, &prefix, &package, &fx.params, &img, frame, fps, w, h, depth,
                    visited, warnings,
                )?;
                img = item(w, h, pixels, TransferMode::Srgb);
                continue;
            }
            if definition(kind).is_none() {
                step.effect_order = vec![id.clone()];
                img.params = eval_clip_video_params(&step, at);
                img.lut = img
                    .params
                    .lut_path
                    .as_deref()
                    .and_then(|p| self.load_lut_cached(dir, p));
                if img.params.lut_path.is_some() && img.lut.is_none() {
                    return Err(OvpError::new(
                        ErrorCode::EffectUnavailable,
                        "missing or unapproved LUT",
                    ));
                }
                if let Some(hash) = fx
                    .package_hash
                    .as_ref()
                    .filter(|_| ovp_domain::validate::studio_package(kind).is_none())
                {
                    let worker = plugins::installed(hash)?;
                    if worker.manifest.id != kind || worker.manifest.version != fx.version {
                        return Err(OvpError::new(
                            ErrorCode::EffectUnavailable,
                            "plugin identity mismatch",
                        ));
                    }
                    let wide = worker.wide_frames();
                    let tf = if wide {
                        TransferMode::Linear
                    } else {
                        TransferMode::Srgb
                    };
                    let p = self.gpu.composite_encoded(
                        w,
                        h,
                        &[build_layer(&img, false)],
                        None,
                        tf,
                        false,
                        wide,
                    )?;
                    img = item(
                        w,
                        h,
                        self.workers.process(&worker, w, h, &p, &fx.params, 2500)?,
                        tf,
                    );
                } else {
                    img = item(w, h, self.flatten(&img, w, h)?, TransferMode::Linear);
                }
                step.effect_order.clear();
                continue;
            }
            let mut pixels = self.flatten(&img, w, h)?;
            match kind {
                "motion.graphic" => {
                    let g = graphics::Graphic {
                        kind: option(fx, "kind").into(),
                        x: n("x"),
                        y: n("y"),
                        w: n("width"),
                        h: n("height"),
                        color: color(fx, "color"),
                        accent: color(fx, "accent"),
                        progress: n("progress"),
                        seed: n("seed") as u32,
                        count: n("count") as u32,
                        time,
                        points: serde_json::from_value(value(fx, "points").clone())
                            .unwrap_or_default(),
                    };
                    let mut plate = vec![0; w as usize * h as usize * 4];
                    graphics::draw(&mut plate, w, h, &g);
                    let top = self.flatten(&item(w, h, plate, TransferMode::Srgb), w, h)?;
                    pixels = self.motion.run(
                        w,
                        h,
                        &pixels,
                        Some(&top),
                        &Pass::new(Kind::Blend, &[0., 1.]),
                    )?;
                }
                "motion.window" => {
                    let points = (0..(n("count") as usize).clamp(3, 24))
                        .map(|i| {
                            [
                                number(fx, &format!("x{i}"), at),
                                number(fx, &format!("y{i}"), at),
                            ]
                        })
                        .collect();
                    let coords = crate::window::outline(points, option(fx, "shape") == "spline");
                    crate::window::Window {
                        coords,
                        feather: n("feather"),
                        invert: option(fx, "invert") == "on",
                        hue: n("hue"),
                        width: n("width"),
                        softness: n("softness"),
                        gain: n("exposure").exp2(),
                        saturation: n("saturation"),
                        curve: [0., n("shadows"), n("midtones"), n("highlights"), 1.],
                    }
                    .apply(&mut pixels, w, h, option(fx, "mode"));
                }
                "motion.chroma" => {
                    let [r, g, b, _] = linear(fx, "color");
                    crate::chroma::apply(
                        &mut pixels,
                        [r, g, b],
                        n("tolerance"),
                        n("softness"),
                        n("spill"),
                        option(fx, "view") == "matte",
                    );
                }
                "motion.trail" => {
                    let mut before = original.clone();
                    before.fades = None;
                    before.effect_order.truncate(index);
                    let mode = match option(fx, "mode") {
                        "screen" => 1.,
                        "lighten" => 3.,
                        _ => 7.,
                    };
                    for (offset, delta) in trail_taps(fx, at) {
                        let older = self.motion_item(
                            project,
                            dir,
                            &before,
                            frame - delta,
                            fps,
                            w,
                            h,
                            depth,
                            visited,
                            warnings,
                            None,
                        )?;
                        let aux = self.flatten(&older, w, h)?;
                        pixels = self.motion.run(
                            w,
                            h,
                            &pixels,
                            Some(&aux),
                            &Pass::new(Kind::Blend, &[mode, n("decay").powi(offset as i32)]),
                        )?;
                    }
                }
                _ => {
                    let map = if matches!(kind, "motion.depth" | "motion.mask")
                        && value(fx, "maps").as_array().is_some_and(|v| !v.is_empty())
                    {
                        Some(crate::studio::map_frame(value(fx, "maps"), at, w, h)?)
                    } else if kind == "motion.depth"
                        || (kind == "motion.mask"
                            && matches!(option(fx, "shape"), "luma" | "alpha"))
                    {
                        let mut map = step.clone();
                        map.source = ClipSource::Asset {
                            asset_id: option(fx, "assetId").into(),
                            stream_id: option(fx, "streamId").into(),
                        };
                        let decoded = self.decode_source(
                            project, dir, &map, frame, fps, w, h, depth, visited, warnings,
                        )?;
                        Some(self.flatten(&decoded, w, h)?)
                    } else {
                        None
                    };
                    pixels = self.motion.run(
                        w,
                        h,
                        &pixels,
                        map.as_deref(),
                        &pass(fx, at, clip.length, time)?,
                    )?;
                }
            }
            img = item(w, h, pixels, TransferMode::Linear);
        }
        step.fades = clip.fades.clone();
        img.params.fade = eval_clip_video_params(&step, at).fade;
        Ok(img)
    }
}
