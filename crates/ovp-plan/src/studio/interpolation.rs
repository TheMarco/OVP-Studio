//! Frame-interpolation switch for retimed picture clips.
//!
//! Storage is the clip-scoped `ovp.interpolation` extension, written only by
//! the typed `clip.interpolation` operation. Absence means `sample`, so old
//! projects render exactly as before. The shared renderer reads the same flag
//! for preview and export.
use super::*;
use ovp_time::Rational;

/// True when the clip requests blended retiming.
pub(crate) fn blend_enabled(clip: &Clip) -> bool {
    matches!(mode(clip), "blend" | "flow")
}
pub(crate) fn mode(clip: &Clip) -> &str {
    clip.extensions
        .as_ref()
        .and_then(|e| e.get("ovp.interpolation"))
        .and_then(|m| m.get("mode"))
        .and_then(|v| v.as_str())
        .unwrap_or("sample")
}

/// Blend weight of the later frame for exact tick position `x` in `[a, b]`.
/// Endpoints collapse to a single frame; out-of-range clamps.
#[cfg(test)]
pub(crate) fn blend_weight(x: f64, a: i64, b: i64) -> f32 {
    if b <= a {
        return 0.;
    }
    ((x - a as f64) / (b - a) as f64).clamp(0., 1.) as f32
}

/// Integer frame step in timebase ticks, or `None` when the grid does not
/// land on whole ticks (fall back to sampling).
pub(crate) fn frame_step_ticks(fps: Rational, tb: Rational) -> Option<i64> {
    let step = Rational::ONE.checked_div(fps).ok()?.checked_div(tb).ok()?;
    let d = step.floor_i64().ok()?;
    if d >= 1 && Rational::from_i64(d) == step {
        Some(d)
    } else {
        None
    }
}

/// Per-byte linear mix of two equal-length RGBA8 frames.
pub(crate) fn mix_rgba8(a: &[u8], b: &[u8], weight_b: f32) -> OvpResult<Vec<u8>> {
    if a.len() != b.len() || a.is_empty() || !a.len().is_multiple_of(4) {
        return Err(err("blend frames must be equal non-empty RGBA8"));
    }
    let w = weight_b.clamp(0., 1.);
    Ok(a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| (x as f32 + (y as f32 - x as f32) * w).round() as u8)
        .collect())
}

fn is_retimed(clip: &Clip) -> bool {
    clip.speed.n != clip.speed.d
        || clip
            .effects
            .values()
            .any(|fx| fx.enabled && fx.effect_type == "core.timewarp")
}

pub(super) fn compile(
    p: &Project,
    dir: &Path,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let _ = dir;
    let seq = p
        .sequences
        .get(sid)
        .ok_or_else(|| err("unknown sequence"))?;
    match string(a, "action")? {
        "interpolation" => {
            let cid = string(a, "clipId")?;
            let c = seq.clips.get(cid).ok_or_else(|| err("unknown clipId"))?;
            if seq.tracks.get(&c.track_id).map(|t| t.kind) != Some(TrackKind::Video) {
                return Err(err("choose a picture clip"));
            }
            let mode = match a["mode"].as_str().unwrap_or("sample") {
                "blend" => FrameInterpolation::Blend,
                "flow" => FrameInterpolation::Flow,
                "sample" => FrameInterpolation::Sample,
                other => return Err(err(format!("unknown interpolation mode '{other}'"))),
            };
            ops.push(Operation::ClipInterpolation {
                sequence_id: sid.into(),
                clip_id: cid.into(),
                mode,
            });
            Ok(json!({"clipId":cid,
                "mode": mode,
                "retimed":is_retimed(c)}))
        }
        other => Err(err(format!("unknown studio action {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{blend_enabled, blend_weight, frame_step_ticks, mix_rgba8};

    fn fixture() -> Project {
        let mut p: Project = serde_json::from_str(include_str!(
            "../../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let s = p.sequences.get_mut(&p.main_sequence_id).unwrap();
        s.clips.clear();
        s.transitions.clear();
        s.markers.clear();
        p
    }

    fn apply(p: &mut Project, a: Value) -> Value {
        let dir = tempfile::tempdir().unwrap();
        let v = request(p, dir.path(), "main", &a).unwrap();
        let t = serde_json::from_value(v["transaction"].clone()).unwrap();
        let q = ovp_domain::ProjectReducer::reduce_snapshot(p, "main", &t, "editor", false, None)
            .unwrap()
            .0;
        *p = ovp_format::parse_dto(&serde_json::to_string(&q).unwrap()).unwrap();
        ovp_domain::validate_project(p).unwrap();
        v["report"].clone()
    }

    #[test]
    fn blend_weights_and_mixing() {
        assert_eq!(blend_weight(4.0, 4, 6), 0.);
        assert_eq!(blend_weight(5.0, 4, 6), 0.5);
        assert_eq!(blend_weight(6.0, 4, 6), 1.);
        assert_eq!(blend_weight(9.0, 4, 6), 1.);
        assert_eq!(blend_weight(5.0, 6, 6), 0.);
        let a = vec![0u8, 0, 0, 0, 255, 255, 255, 255];
        let b = vec![255u8, 255, 255, 255, 0, 0, 0, 0];
        assert_eq!(mix_rgba8(&a, &b, 0.).unwrap(), a);
        assert_eq!(mix_rgba8(&a, &b, 1.).unwrap(), b);
        assert_eq!(
            mix_rgba8(&a, &b, 0.25).unwrap(),
            vec![64u8, 64, 64, 64, 191, 191, 191, 191]
        );
        assert!(mix_rgba8(&a, &b[..4], 0.5).is_err());
        assert!(mix_rgba8(&[], &[], 0.5).is_err());
    }

    #[test]
    fn frame_step_ticks_math() {
        let fps = Rational::new(24, 1).unwrap();
        let tb = Rational::new(1, 90000).unwrap();
        assert_eq!(frame_step_ticks(fps, tb), Some(3750));
        let ntsc = Rational::new(30000, 1001).unwrap();
        assert_eq!(frame_step_ticks(ntsc, tb), Some(3003));
        assert_eq!(frame_step_ticks(fps, Rational::new(1, 1000).unwrap()), None);
    }

    #[test]
    fn interpolation_switch_round_trip() {
        let mut p = fixture();
        let r = apply(
            &mut p,
            json!({"action":"layer","length":12,"effects":[{"type":"motion.background"}]}),
        );
        let cid = r["clipId"].as_str().unwrap().to_owned();
        let on = apply(
            &mut p,
            json!({"action":"interpolation","clipId":cid,"mode":"blend"}),
        );
        assert_eq!(on["mode"], "blend");
        assert_eq!(on["retimed"], false);
        let seq = &p.sequences[&p.main_sequence_id];
        assert!(blend_enabled(&seq.clips[&cid]));
        let off = apply(
            &mut p,
            json!({"action":"interpolation","clipId":cid,"mode":"sample"}),
        );
        assert_eq!(off["mode"], "sample");
        let seq = &p.sequences[&p.main_sequence_id];
        assert!(!blend_enabled(&seq.clips[&cid]));
        assert!(seq.clips[&cid].extensions.is_none());
        assert!(request(
            &p,
            std::path::Path::new("."),
            "main",
            &json!({"action":"interpolation","clipId":cid,"mode":"morph"})
        )
        .is_err());
        assert!(request(
            &p,
            std::path::Path::new("."),
            "main",
            &json!({"action":"interpolation","clipId":"nope","mode":"blend"})
        )
        .is_err());
    }

    #[test]
    fn interpolation_rejects_audio() {
        let mut p = fixture();
        let sid = p.main_sequence_id.clone();
        let seq = p.sequences.get_mut(&sid).unwrap();
        seq.tracks.insert(
            "a1".into(),
            Track {
                name: "Audio".into(),
                kind: TrackKind::Audio,
                enabled: true,
                locked: false,
                mix: Some(TrackMix {
                    gain_db: 0.,
                    pan: 0.,
                }),
                extensions: None,
            },
        );
        seq.clips.insert(
            "snd".into(),
            Clip {
                name: "snd".into(),
                track_id: "a1".into(),
                source: ClipSource::Generator,
                start: 0,
                length: 8,
                source_in: WireRational { n: 0, d: 1 },
                speed: WireRational { n: 1, d: 1 },
                enabled: true,
                effects: std::collections::BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        assert!(request(
            &p,
            std::path::Path::new("."),
            "main",
            &json!({"action":"interpolation","clipId":"snd","mode":"blend"})
        )
        .is_err());
    }
}
