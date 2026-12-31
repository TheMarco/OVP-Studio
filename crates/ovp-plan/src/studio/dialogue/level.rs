//! Compile clip-local leveling into the same gain effect used by the mixer.
use super::*;

const ID: &str = "ovp_level";

pub(super) fn compile_level(
    p: &Project,
    dir: &Path,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let id = req_str(a, "clipId")?;
    let clip = clip_of(seq, id, "audio")?;
    require_audio(seq, clip, "Selected")?;
    if clip
        .effects
        .get(ID)
        .is_some_and(|fx| fx.effect_type != "audio.gain")
    {
        return Err(err("Leveling effect ID in use"));
    }
    let apply = a["apply"] == true;
    if a["remove"] == true {
        if !clip.effects.contains_key(ID) {
            return Err(err("This clip has no dynamic leveling"));
        }
        if apply {
            ops.push(Operation::EffectRemove {
                sequence_id: sid.into(),
                clip_id: id.into(),
                effect_id: ID.into(),
            });
        }
        return Ok(json!({"effectId":ID,"remove":true}));
    }
    if !matches!(clip.source, ClipSource::Asset { .. }) || clip.length > DUCK_CAP_SAMPLES {
        return Err(err("Choose a recorded audio clip up to ten minutes long"));
    }
    let setting = |name: &str, default: f64, lo: f64, hi: f64| -> OvpResult<f64> {
        let Some(v) = a.get(name) else {
            return Ok(default);
        };
        v.as_f64()
            .filter(|n| (lo..=hi).contains(n))
            .ok_or_else(|| err(format!("{name} must be between {lo} and {hi}")))
    };
    let target = setting("targetLufs", -18., -36., -10.)?;
    let limit = setting("maxGainDb", 9., 1., 18.)?;
    // Measure only the trimmed, retimed take. Preserve fades, deliberate
    // automation, ducking and bus levels downstream, even on a second pass.
    let mut isolated = p.clone();
    let s = isolated.sequences.get_mut(sid).unwrap();
    s.clips.retain(|cid, _| cid == id);
    s.transitions.clear();
    let c = s.clips.get_mut(id).unwrap();
    c.enabled = true;
    c.effects.clear();
    c.effect_order.clear();
    c.fades = None;
    let track = s.tracks.get_mut(&c.track_id).unwrap();
    track.enabled = true;
    track.mix = None;
    s.track_order = vec![c.track_id.clone()];
    if let Some(ext) = &mut s.extensions {
        ext.remove("ovp.routing");
    }
    let mut meter = ovp_audio::leveling::LevelMeter::default();
    for chunk in ovp_media::mix_chunks(&isolated, sid, clip.start, clip.start + clip.length, dir)? {
        meter.push(&chunk?.0);
    }
    let curve = meter
        .finish(target, limit)
        .ok_or_else(|| err("No audio above the leveling gate (−50 LUFS)"))?;
    let (min, max) = curve
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &(_, g)| {
            (lo.min(g), hi.max(g))
        });
    let report = json!({"clipId":id, "effectId":ID,"targetLufs":target,"maxGainDb":limit,
        "minDb":min,"maxDb":max,"keyCount":curve.len(),"replaces":clip.effects.contains_key(ID)});
    if apply {
        let keys: Vec<_> = curve
            .into_iter()
            .map(|(at, value)| Keyframe {
                at,
                value,
                generated: false,
                to_next: Interpolation::Linear,
            })
            .collect();
        let effect = Effect {
            effect_type: "audio.gain".into(),
            version: "1.0.0".into(),
            enabled: true,
            package_hash: None,
            params: BTreeMap::from([("db".into(), json!({"keys":keys}))]),
        };
        ops.push(super::super::put(sid, id, clip, ID, effect));
    }
    Ok(report)
}
