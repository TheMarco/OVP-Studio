//! Editable motion/title presets and keyframe easing.
//!
//! Presets compose existing motion layer primitives (text source plus
//! `motion.type` and `motion.graphic`) so every result stays editable in the
//! inspector. Easing rewrites an existing numeric animation span into sampled
//! linear keys without moving its endpoints.
use super::*;

const MAX_TITLE_CHARS: usize = 280;
const MAX_TEMPLATE_LEN: i64 = 86400;
const MAX_EASE_KEYS: usize = 721;

fn brand(a: &Value) -> OvpResult<String> {
    let raw = string(a, "brand")?;
    let hex = if raw.len() == 7 {
        format!("{raw}FF")
    } else {
        raw.into()
    };
    if !ovp_format::is_valid_rgba_hex(&hex) {
        return Err(err("brand must be #RRGGBB or #RRGGBBAA hex"));
    }
    Ok(hex)
}

fn video_track(
    seq: &Sequence,
    a: &Value,
    ops: &mut Vec<Operation>,
    sid: &str,
) -> OvpResult<String> {
    if let Some(tid) = a["trackId"].as_str() {
        let t = seq.tracks.get(tid).ok_or_else(|| err("unknown trackId"))?;
        if t.kind != TrackKind::Video {
            return Err(err("template needs a video track"));
        }
        return Ok(tid.into());
    }
    let tid = fresh(&seq.tracks, "layer");
    ops.push(Operation::TrackAdd {
        sequence_id: sid.into(),
        track_id: tid.clone(),
        track: track("Title", TrackKind::Video),
        index: seq.track_order.len() as i64,
    });
    Ok(tid)
}

fn template(
    p: &Project,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let preset = string(a, "preset")?;
    let (kind, mode) = match preset {
        "lowerThird" => ("lowerThird", "reveal"),
        "intro" => ("badge", "rise"),
        "endCard" => ("endCard", "plain"),
        _ => return Err(err("preset must be lowerThird, intro or endCard")),
    };
    let text = string(a, "text")?;
    if text.chars().count() > MAX_TITLE_CHARS {
        return Err(err("text must be at most 280 characters"));
    }
    let color = brand(a)?;
    let start = a["start"].as_i64().unwrap_or(0);
    let end = a["end"].as_i64().ok_or_else(|| err("missing end"))?;
    if start < 0 || end <= start || end - start > MAX_TEMPLATE_LEN {
        return Err(err("template needs 0 <= start < end within 86400 frames"));
    }
    let family = a["family"].as_str().unwrap_or("OVP Manrope");
    let mut style = title_style(a)?;
    style.family = family.into();
    style.font_hash = pin_font(family)?;
    style.rgba = color.clone();
    let style_id = fresh(&p.styles, "type");
    ops.push(Operation::StylePut {
        style_id: style_id.clone(),
        style,
    });
    let tid = video_track(seq, a, ops, sid)?;
    let cid = fresh(&seq.clips, "design");
    let mut clip = layer(
        ClipSource::Text {
            text: text.into(),
            style_id: style_id.clone(),
        },
        preset,
        &tid,
        start,
        end - start,
    );
    add(
        &mut clip,
        "title",
        motion::effect("motion.type", json!({"mode": mode, "accent": color}))?,
    );
    add(
        &mut clip,
        "frame",
        motion::effect(
            "motion.graphic",
            json!({"kind": kind, "color": color, "accent": "#FFFFFFFF"}),
        )?,
    );
    ops.push(Operation::ClipInsert {
        sequence_id: sid.into(),
        clip_id: cid.clone(),
        clip,
        mode: EditMode::Place,
    });
    Ok(json!({"clipId":cid,"trackId":tid,"styleId":style_id,
        "effectIds":["title","frame"],"preset":preset,"start":start,"end":end}))
}

pub fn numeric_range(fx: &Effect, param: &str) -> Option<(f64, f64)> {
    if fx.effect_type == ovp_domain::shader::KIND {
        ovp_domain::shader::slider_range(fx, param)
    } else {
        ovp_domain::param_spec(&fx.effect_type, param)
    }
}

// Handles are normalized in both axes. Time is x, not the cubic parameter.
// Bisection also works with vertical tangents and crossed handles.
fn bezier([x1, y1, x2, y2]: [f64; 4], u: f64) -> f64 {
    if u == 0. || u == 1. {
        return u;
    }
    let cubic = |a: f64, b: f64, t: f64| {
        let r = 1. - t;
        t * (3. * r * (r * a + t * b) + t * t)
    };
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..40 {
        let t = (lo + hi) / 2.;
        if cubic(x1, x2, t) < u {
            lo = t
        } else {
            hi = t
        }
    }
    cubic(y1, y2, (lo + hi) / 2.).clamp(0., 1.)
}

fn ease_fn(curve: &str, points: Option<[f64; 4]>, u: f64) -> OvpResult<f64> {
    match curve {
        "linear" => Ok(u),
        "in" => Ok(u * u),
        "out" => Ok(1. - (1. - u) * (1. - u)),
        "both" => Ok(u * u * (3. - 2. * u)),
        "bezier" => Ok(bezier(
            points.ok_or_else(|| err("Missing controlPoints"))?,
            u,
        )),
        _ => Err(err("curve must be in, out, both, linear or bezier")),
    }
}

fn ease(seq: &Sequence, sid: &str, a: &Value, ops: &mut Vec<Operation>) -> OvpResult<Value> {
    let cid = string(a, "clipId")?;
    let c = seq.clips.get(cid).ok_or_else(|| err("unknown clipId"))?;
    let eid = string(a, "effectId")?;
    let fx = c.effects.get(eid).ok_or_else(|| err("unknown effectId"))?;
    let param = string(a, "param")?.to_owned();
    let curve = a["curve"].as_str().unwrap_or("linear");
    let controls = if curve == "bezier" {
        Some(
            serde_json::from_value::<[f64; 4]>(a["controlPoints"].clone())
                .ok()
                .filter(|p| p.iter().all(|v| (0.0..=1.0).contains(v)))
                .ok_or_else(|| err("Choose four controlPoints between 0 and 1"))?,
        )
    } else {
        None
    };
    numeric_range(fx, &param).ok_or_else(|| err("param is not an animatable number"))?;
    let keys = match ovp_domain::parse_param_value(fx.params.get(&param).unwrap_or(&Value::Null))? {
        ovp_format::ParamValue::Curve(curve) => curve.keys,
        ovp_format::ParamValue::Scalar(_) => {
            return Err(err("param has no animation span to ease"))
        }
    };
    if keys.len() < 2 || keys.windows(2).any(|w| w[0].at >= w[1].at) || keys.first().unwrap().at < 0
    {
        return Err(err("animation keys must be ordered at non-negative times"));
    }
    // Resample from authored knots, never from the last easing pass.
    // Trimmed spans can begin or end on an interior sample.
    let last_index = keys.len() - 1;
    let keys: Vec<_> = keys
        .into_iter()
        .enumerate()
        .filter_map(|(i, k)| (i == 0 || i == last_index || !k.generated).then_some(k))
        .collect();
    let (first, last) = (keys.first().unwrap().at, keys.last().unwrap().at);
    let span = last - first;
    if keys.len() > MAX_EASE_KEYS {
        return Err(err("Select a shorter curve with at most 721 keys"));
    }
    let extras = (MAX_EASE_KEYS - keys.len()) as i64;
    let mut times = keys
        .iter()
        .map(|k| k.at)
        .collect::<std::collections::BTreeSet<_>>();
    for i in 1..=extras {
        times.insert(first + ((span as i128 * i as i128) / (extras + 1) as i128) as i64);
    }
    let mut seg = 0;
    let mut points = vec![];
    for t in times {
        while seg + 1 < keys.len() - 1 && keys[seg + 1].at <= t {
            seg += 1;
        }
        let (k0, k1) = (&keys[seg], &keys[seg + 1]);
        let u = if k1.at == k0.at {
            1.
        } else {
            (t - k0.at) as f64 / (k1.at - k0.at) as f64
        };
        let v = k0.value + (k1.value - k0.value) * ease_fn(curve, controls, u.clamp(0., 1.))?;
        if t == last {
            points.push(json!(k1))
        } else if k0.to_next == Interpolation::Hold {
            if t == k0.at {
                points.push(json!(k0))
            }
        } else {
            let mut point = key(t, v);
            if t != k0.at {
                point["generated"] = json!(true);
            }
            points.push(point)
        }
    }
    let graph: Vec<Value> = points
        .iter()
        .map(|k| json!([k["at"], k["value"]]))
        .collect();
    let mut fx = fx.clone();
    fx.params.insert(param.clone(), json!({"keys": points}));
    ops.push(put(sid, cid, c, eid, fx));
    Ok(
        json!({"clipId":cid,"effectId":eid,"param":param,"curve":curve,
        "span":[first,last],"keyCount":points.len(),"graph":graph}),
    )
}

// Rate conversion is monotonic, so collisions are contiguous. An authored
// key wins over all samples. Otherwise keep the nearest sample, earlier on ties.
fn retime_keys(keys: Vec<Keyframe>, ratio: Rational) -> OvpResult<Vec<Keyframe>> {
    let mut out: Vec<Keyframe> = Vec::with_capacity(keys.len());
    let mut previous_distance = Rational::ZERO;
    for mut key in keys {
        let time = Rational::from_i64(key.at).checked_mul(ratio)?;
        key.at = time.checked_add(Rational::new(1, 2)?)?.floor_i64()?;
        let frame = Rational::from_i64(key.at);
        let distance = time.max(frame).checked_sub(time.min(frame))?;
        if let Some(last) = out.last_mut().filter(|k| k.at == key.at) {
            if !last.generated && !key.generated {
                return Err(err("Two authored keys land on the same destination frame"));
            }
            if !last.generated || (key.generated && distance >= previous_distance) {
                continue;
            }
            *last = key;
        } else {
            out.push(key);
        }
        previous_distance = distance;
    }
    Ok(out)
}

// A clipboard is a value snapshot, so changing the source afterwards cannot
// change a paste. Copy one key or an inclusive range in clip-local frames.
fn clipboard(seq: &Sequence, sid: &str, a: &Value, ops: &mut Vec<Operation>) -> OvpResult<Value> {
    let cid = string(a, "clipId")?;
    let clip = seq.clips.get(cid).ok_or_else(|| err("unknown clipId"))?;
    let eid = string(a, "effectId")?;
    let fx = clip
        .effects
        .get(eid)
        .ok_or_else(|| err("unknown effectId"))?;
    let name = string(a, "param")?;
    let (lo, hi) =
        numeric_range(fx, name).ok_or_else(|| err("Choose an animatable numeric control"))?;
    let mut keys = match ovp_domain::parse_param_value(
        fx.params.get(name).ok_or_else(|| err("unknown param"))?,
    )? {
        ParamValue::Curve(c) => c.keys,
        ParamValue::Scalar(_) => Vec::new(),
    };
    let key_rate = ovp_domain::track_rate(seq, clip)?;
    if a["action"] == "copyKeyframes" {
        let start = a["firstKey"]
            .as_i64()
            .ok_or_else(|| err("Choose the first key"))?;
        let end = match a.get("lastKey") {
            Some(v) => v.as_i64().ok_or_else(|| err("Choose the last key"))?,
            None => start,
        };
        keys.retain(|k| (start..=end).contains(&k.at));
        if start < 0
            || keys.first().map(|k| k.at) != Some(start)
            || keys.last().map(|k| k.at) != Some(end)
        {
            return Err(err("Select existing keyframes in time order"));
        }
        for key in &mut keys {
            if key.at == start || key.at == end {
                key.generated = false;
            }
            key.at -= start;
        }
        return Ok(json!({"keyframes":keys,"keyRate":key_rate.to_wire_nonneg()?,"param":name}));
    }
    let frame = a["at"]
        .as_i64()
        .ok_or_else(|| err("Choose a timeline frame"))?;
    let position = if seq.tracks[&clip.track_id].kind == TrackKind::Audio {
        frame_sample(frame, Rational::from_wire_positive(seq.fps)?)?
    } else {
        frame
    };
    let at = position
        .checked_sub(clip.start)
        .filter(|t| (0..clip.length).contains(t))
        .ok_or_else(|| err("Move the playhead inside the destination clip"))?;
    let mut incoming: Vec<Keyframe> = serde_json::from_value(a["keyframes"].clone())
        .map_err(|_| err("Invalid keyframe clipboard"))?;
    // Validate the source first. Rounding must not hide bad clipboard data.
    if incoming.first().is_none_or(|k| k.at != 0 || k.generated)
        || incoming.last().is_some_and(|k| k.generated)
        || incoming.windows(2).any(|k| k[0].at >= k[1].at)
    {
        return Err(err(
            "Keys must start at zero, be ordered and have authored endpoints",
        ));
    }
    if incoming.iter().any(|k| !(lo..=hi).contains(&k.value)) {
        return Err(err(format!(
            "Values for {name} must be between {lo} and {hi}"
        )));
    }
    if let Some(rate) = a.get("keyRate") {
        let from = Rational::from_wire_positive(
            serde_json::from_value(rate.clone()).map_err(|_| err("Invalid keyRate"))?,
        )?;
        if from != key_rate {
            incoming = retime_keys(incoming, key_rate.checked_div(from)?)?;
        }
    }
    if incoming.last().is_some_and(|k| k.at >= clip.length - at) {
        return Err(err("Pasted keys must fit inside the destination clip"));
    }
    for k in &mut incoming {
        k.at += at;
    }
    // Drop stale easing samples on touched segments only. Keep authored
    // keys between pasted times, even if the source had a sample there.
    let end = incoming.last().unwrap().at;
    let prev = keys
        .iter()
        .rev()
        .find(|k| !k.generated && k.at < at)
        .map(|k| k.at);
    let next = keys
        .iter()
        .find(|k| !k.generated && k.at > end)
        .map(|k| k.at);
    keys.retain(|k| {
        !k.generated || prev.is_some_and(|t| k.at < t) || next.is_some_and(|t| k.at > t)
    });
    let mut result: BTreeMap<_, _> = keys.into_iter().map(|k| (k.at, k)).collect();
    for k in incoming {
        if k.generated {
            result.entry(k.at).or_insert(k);
        } else {
            result.insert(k.at, k);
        }
    }
    let mut updated = fx.clone();
    updated.params.insert(
        name.into(),
        json!({"keys":result.into_values().collect::<Vec<_>>()}),
    );
    ops.push(put(sid, cid, clip, eid, updated));
    Ok(json!({"clipId":cid,"effectId":eid,"param":name,"span":[at,end]}))
}

fn animation_info(seq: &Sequence, a: &Value) -> OvpResult<Value> {
    let cid = string(a, "clipId")?;
    let c = seq.clips.get(cid).ok_or_else(|| err("unknown clipId"))?;
    let effects: Vec<Value> = c
        .effect_order
        .iter()
        .filter_map(|id| c.effects.get(id).map(|fx| (id, fx)))
        .map(|(id, fx)| {
            let params: Vec<Value> = fx
                .params
                .iter()
                .filter_map(|(name, raw)| {
                    let (lo, hi) = numeric_range(fx, name)?;
                    let mut info = json!({"param":name,"range":[lo,hi]});
                    match ovp_domain::parse_param_value(raw).ok()? {
                        ovp_format::ParamValue::Scalar(v) => {
                            info["kind"] = json!("scalar");
                            info["value"] = json!(v);
                        }
                        ovp_format::ParamValue::Curve(curve) => {
                            info["kind"] = json!("curve");
                            info["keyCount"] = json!(curve.keys.len());
                            info["anchors"] = json!(curve
                                .keys
                                .iter()
                                .filter(|k| !k.generated)
                                .map(|k| k.at)
                                .collect::<Vec<_>>());
                            if let (Some(f), Some(l)) = (curve.keys.first(), curve.keys.last()) {
                                info["span"] = json!([f.at, l.at]);
                            }
                        }
                    }
                    Some(info)
                })
                .collect();
            json!({"effectId":id,"type":fx.effect_type,"enabled":fx.enabled,"params":params})
        })
        .collect();
    Ok(
        json!({"clipId":cid,"keyRate":ovp_domain::track_rate(seq,c)?.to_wire_nonneg()?,"effects":effects}),
    )
}

/// A template carries only declarative layer data. Fonts and shader packages
/// are resolved locally by hash. An image slot is always bound by the editor.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Template {
    format: String,
    name: String,
    length: i64,
    text: Option<String>,
    style: Option<TextStyle>,
    image: bool,
    effects: BTreeMap<String, Effect>,
    effect_order: Vec<String>,
}
impl Template {
    fn check(&self) -> OvpResult<()> {
        if self.format != "ovp.layer.1"
            || !(1..=MAX_TEMPLATE_LEN).contains(&self.length)
            || self.text.is_some() != self.style.is_some()
            || (self.image && self.style.is_some())
        {
            return Err(err("Choose a valid OVP layer template"));
        }
        for fx in self.effects.values() {
            if fx.effect_type == ovp_domain::shader::KIND {
                let hash = fx
                    .package_hash
                    .as_deref()
                    .ok_or_else(|| err("Missing shader hash"))?;
                if !ovp_format::is_valid_hash(hash) {
                    return Err(err("Invalid shader dependency"));
                }
                crate::shaders::installed(hash)?;
            } else if motion::definition(&fx.effect_type).is_some() {
                motion::validate(fx, TrackKind::Video)?;
                if fx
                    .params
                    .get("assetId")
                    .and_then(Value::as_str)
                    .is_some_and(|v| !v.is_empty())
                {
                    return Err(err("A matte asset is tied to this project. Remove its reference to save this template."));
                }
            } else if !matches!(
                fx.effect_type.as_str(),
                "core.opacity"
                    | "core.transform"
                    | "core.crop"
                    | "color.exposure"
                    | "color.saturation"
            ) {
                return Err(err(format!(
                    "Remove {} before saving or loading this layer",
                    fx.effect_type
                )));
            }
        }
        Ok(())
    }
}
fn export_template(p: &Project, s: &Sequence, a: &Value) -> OvpResult<Value> {
    let c = s
        .clips
        .get(string(a, "clipId")?)
        .ok_or_else(|| err("Select a title, generator or image"))?;
    let (text, style, image) = match &c.source {
        ClipSource::Text { text, style_id } => {
            (Some(text.clone()), Some(p.styles[style_id].clone()), false)
        }
        ClipSource::Generator => (None, None, false),
        ClipSource::Asset {
            asset_id,
            stream_id,
        } if matches!(p.assets[asset_id].streams[stream_id], Stream::Still { .. }) => {
            (None, None, true)
        }
        _ => {
            return Err(err(
                "Select a title, generator or still image to save as a layer",
            ))
        }
    };
    let preset = Template {
        format: "ovp.layer.1".into(),
        name: c.name.clone(),
        length: c.length,
        text,
        style,
        image,
        effects: c.effects.clone(),
        effect_order: c.effect_order.clone(),
    };
    preset.check()?;
    Ok(json!({"text":serde_json::to_string_pretty(&preset).map_err(|e|err(e.to_string()))?}))
}
fn import_template(
    p: &Project,
    s: &Sequence,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let preset: Template = ovp_format::parse_dto(string(a, "text")?)?;
    preset.check()?;
    let at = a["at"]
        .as_i64()
        .filter(|v| (0..=ovp_time::MAX_SAFE_INT - MAX_TEMPLATE_LEN).contains(v))
        .ok_or_else(|| err("Select a valid start frame"))?;
    let source = if let (Some(style), Some(text)) = (preset.style, preset.text) {
        if pin_font(&style.family)? != style.font_hash {
            return Err(err(format!(
                "Install the matching {} font to use this template",
                style.family
            )));
        }
        let style_id = fresh(&p.styles, "preset");
        ops.push(Operation::StylePut {
            style_id: style_id.clone(),
            style,
        });
        ClipSource::Text {
            text: a["label"]
                .as_str()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(&text)
                .to_owned(),
            style_id,
        }
    } else if preset.image {
        let asset_id = a["assetId"].as_str().unwrap_or("");
        let (stream_id, _) = p
            .assets
            .get(asset_id)
            .and_then(|v| {
                v.streams
                    .iter()
                    .find(|(_, st)| matches!(st, Stream::Still { .. }))
            })
            .ok_or_else(|| err("Select a still image on your timeline to fill this template"))?;
        ClipSource::Asset {
            asset_id: asset_id.into(),
            stream_id: stream_id.clone(),
        }
    } else {
        ClipSource::Generator
    };
    let tid = video_track(s, a, ops, sid)?;
    let cid = fresh(&s.clips, "preset");
    let mut c = layer(source, &preset.name, &tid, at, preset.length);
    c.effects = preset.effects;
    c.effect_order = preset.effect_order;
    ops.push(Operation::ClipInsert {
        sequence_id: sid.into(),
        clip_id: cid.clone(),
        clip: c,
        mode: EditMode::Place,
    });
    Ok(json!({"clipId":cid,"trackId":tid,"length":preset.length}))
}

pub(super) fn compile(
    p: &Project,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let seq = p
        .sequences
        .get(sid)
        .ok_or_else(|| err("unknown sequence"))?;
    match string(a, "action")? {
        "template" => template(p, sid, seq, a, ops),
        "exportTemplate" => export_template(p, seq, a),
        "importTemplate" => import_template(p, seq, sid, a, ops),
        "ease" => ease(seq, sid, a, ops),
        "copyKeyframes" | "pasteKeyframes" => clipboard(seq, sid, a, ops),
        "animationInfo" => animation_info(seq, a),
        other => Err(err(format!("unknown studio action {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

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
    fn layer_template_reuses_design_and_rejects_font_mismatch() {
        let mut p = fixture();
        let r = apply(
            &mut p,
            json!({"action":"template","preset":"intro","text":"Title","brand":"#0088aa","start":5,"end":53}),
        );
        let file = request(
            &p,
            Path::new("."),
            "main",
            &json!({"action":"exportTemplate","clipId":r["clipId"]}),
        )
        .unwrap();
        let mut q = fixture();
        let reused = apply(
            &mut q,
            json!({"action":"importTemplate","text":file["report"]["text"],"label":"Next film","at":10}),
        );
        let c = &q.sequences["main"].clips[reused["clipId"].as_str().unwrap()];
        assert!(matches!(&c.source, ClipSource::Text{text,..} if text=="Next film"));
        assert_eq!(c.length, 48);
        assert_eq!(c.effects.len(), 2);
        let mut invalid: Value =
            serde_json::from_str(file["report"]["text"].as_str().unwrap()).unwrap();
        invalid["style"]["fontHash"] = json!("0".repeat(64));
        assert!(request(
            &q,
            Path::new("."),
            "main",
            &json!({"action":"importTemplate","text":invalid.to_string(),"at":0})
        )
        .is_err());
    }
    #[test]
    fn template_builds_editable_title() {
        let mut p = fixture();
        let r = apply(
            &mut p,
            json!({"action":"template","preset":"lowerThird","text":"Hello","brand":"#FF0000","start":0,"end":48}),
        );
        assert_eq!(r["preset"], "lowerThird");
        let cid = r["clipId"].as_str().unwrap();
        let seq = &p.sequences[&p.main_sequence_id];
        let c = &seq.clips[cid];
        assert!(matches!(c.source, ClipSource::Text { .. }));
        assert_eq!(
            c.effects["title"].params["accent"], "#FF0000FF",
            "six-digit brand gains full alpha"
        );
        assert!(
            super::animation_info(seq, &json!({"clipId": cid})).unwrap()["effects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["type"] == "motion.type")
        );
        assert!(request(
            &p,
            std::path::Path::new("."),
            "main",
            &json!({
            "action":"template","preset":"nope","text":"x","brand":"#FF0000FF","start":0,"end":1})
        )
        .is_err());
        assert!(request(
            &p,
            std::path::Path::new("."),
            "main",
            &json!({
            "action":"template","preset":"intro","text":"x","brand":"red","start":0,"end":1})
        )
        .is_err());
    }

    #[test]
    fn eased_audio_pastes_at_picture_rate_and_preserves_authored_keys() {
        for seconds in [1, 2, 4] {
            let mut p = fixture();
            let samples = seconds * 48_000;
            let frames = seconds * 24;
            let seq = p.sequences.get_mut(&p.main_sequence_id).unwrap();
            seq.fps = WireRational::from_reduced(24, 1);
            seq.tracks
                .insert("audio".into(), track("Audio", TrackKind::Audio));
            seq.track_order.push("audio".into());
            p.assets.get_mut("roll").unwrap().streams.insert(
                "audio".into(),
                Stream::Audio {
                    index: 1,
                    time_base: WireRational::from_reduced(1, 48000),
                    duration: WireRational::from_reduced(5, 1),
                    sample_rate: 48000,
                    channels: 2,
                    layout: "stereo".into(),
                    start_offset: None,
                    sample_count: Some(240000),
                },
            );
            let mut clip = layer(
                ClipSource::Asset {
                    asset_id: "roll".into(),
                    stream_id: "audio".into(),
                },
                "Sound",
                "audio",
                0,
                samples + 1,
            );
            add(
                &mut clip,
                "gain",
                serde_json::from_value(json!({
                    "type":"audio.gain","version":"1.0.0","enabled":true,
                    "params":{"db":{"keys":[key(0,0.),key(samples/2,0.75),
                        {"at":samples,"value":1.0,"toNext":"hold"}]}}
                }))
                .unwrap(),
            );
            seq.clips.insert("sound".into(), clip);
            let dst = apply(
                &mut p,
                json!({"action":"layer","length":frames+1,"effects":[{"type":"motion.finish"}]}),
            );
            apply(
                &mut p,
                json!({"action":"ease","clipId":"sound","effectId":"gain","param":"db","curve":"both"}),
            );
            let copy = request(
                &p,
                Path::new("."),
                "main",
                &json!({"action":"copyKeyframes","clipId":"sound",
                "effectId":"gain","param":"db","firstKey":0,"lastKey":samples}),
            )
            .unwrap();
            let mut paste = json!({"action":"pasteKeyframes","clipId":dst["clipId"],"effectId":"fx_1",
                "param":"threshold","at":0,"keyRate":copy["report"]["keyRate"],"keyframes":copy["report"]["keyframes"]});
            apply(&mut p, paste.clone());
            let keys = &p.sequences[&p.main_sequence_id].clips[dst["clipId"].as_str().unwrap()]
                .effects["fx_1"]
                .params["threshold"]["keys"];
            assert_eq!(keys.as_array().unwrap().len(), frames as usize + 1);
            assert_eq!(keys[0], key(0, 0.));
            assert_eq!(keys[frames as usize / 2], key(frames / 2, 0.75));
            assert_eq!(keys[frames as usize]["toNext"], "hold");
            assert_eq!(keys[1]["generated"], true);
            assert!((keys[frames as usize / 4]["value"].as_f64().unwrap() - 0.375).abs() < 0.002);
            // A real edit near the first anchor cannot be silently discarded.
            paste["keyframes"][1]["generated"] = json!(false);
            assert!(request(&p, Path::new("."), "main", &paste).is_err());
        }
    }

    #[test]
    fn custom_timing_and_keyframe_clipboard() {
        let mut p = fixture();
        let src = apply(
            &mut p,
            json!({"action":"layer","length":12,"effects":[
            {"type":"motion.finish","params":{"bloom":{"keys":[
                {"at":1,"value":0.0,"toNext":"linear"},
                {"at":9,"value":1.0,"toNext":"hold"},
                {"at":11,"value":0.0,"toNext":"linear"}]}}}]}),
        );
        let mut action = json!({"action":"ease","clipId":src["clipId"],"effectId":"fx_1","param":"bloom",
            "curve":"bezier","controlPoints":[0,0,0,1]});
        let result = apply(&mut p, action.clone());
        // x(t)=t^3, so the first eighth of the time is halfway up the curve.
        assert!((result["graph"][1][1].as_f64().unwrap() - 0.5).abs() < 1e-9);
        action["controlPoints"][0] = json!(-1);
        assert!(request(&p, Path::new("."), "main", &action).is_err());
        let copied = request(
            &p,
            Path::new("."),
            "main",
            &json!({"action":"copyKeyframes",
            "clipId":src["clipId"],"effectId":"fx_1","param":"bloom","firstKey":1,"lastKey":9}),
        )
        .unwrap();
        assert!(copied.get("transaction").is_none());
        let dst = apply(
            &mut p,
            json!({"action":"layer","start":20,"length":12,"effects":[{"type":"motion.finish"}]}),
        );
        let mut paste = json!({"action":"pasteKeyframes","clipId":dst["clipId"],"effectId":"fx_1",
            "param":"threshold","at":22,"keyRate":copied["report"]["keyRate"],"keyframes":copied["report"]["keyframes"]});
        let report = apply(&mut p, paste.clone());
        assert_eq!(report["span"], json!([2, 10]));
        let saved = &p.sequences[&p.main_sequence_id].clips[dst["clipId"].as_str().unwrap()]
            .effects["fx_1"]
            .params["threshold"]["keys"];
        assert_eq!(saved[8]["toNext"], "hold");
        assert_eq!(saved[1]["generated"], true);
        let mut single = paste.clone();
        single["keyframes"] = json!([{"at":0,"value":0.375,"toNext":"linear"}]);
        single["at"] = json!(21);
        assert_eq!(apply(&mut p, single)["span"], json!([1, 1]));
        let mut timed = paste.clone();
        timed["keyRate"] = json!({"n":48000,"d":1});
        timed["keyframes"] = json!([{"at":0,"value":0.0,"toNext":"linear"},{"at":12012,"value":1.0,"toNext":"hold"}]);
        assert_eq!(apply(&mut p, timed)["span"], json!([2, 8]));
        paste["at"] = json!(24);
        assert!(request(&p, Path::new("."), "main", &paste).is_err());
        paste["at"] = json!(22);
        paste["keyframes"][1]["value"] = json!(9000);
        assert!(request(&p, Path::new("."), "main", &paste).is_err());
    }

    #[test]
    fn ease_resamples_span_keeping_endpoints() {
        let mut p = fixture();
        let r = apply(
            &mut p,
            json!({"action":"layer","length":12,"effects":[
                {"type":"motion.finish","params":{"bloom":{"keys":[
                    {"at":0,"value":0.0,"toNext":"linear"},
                    {"at":10,"value":2.0,"toNext":"linear"}]}}}]}),
        );
        let cid = r["clipId"].as_str().unwrap();
        let eid = "fx_1";
        let before = apply(
            &mut p,
            json!({"action":"ease","clipId":cid,"effectId":eid,"param":"bloom","curve":"both"}),
        );
        assert_eq!(before["keyCount"], 11);
        assert_eq!(before["span"], json!([0, 10]));
        let pts = before["graph"].as_array().unwrap();
        assert_eq!(pts[0], json!([0, 0.0]));
        assert_eq!(pts[10], json!([10, 2.0]));
        let again = apply(
            &mut p,
            json!({"action":"ease","clipId":cid,"effectId":eid,"param":"bloom","curve":"linear"}),
        );
        assert_eq!(again["span"], json!([0, 10]));
        assert_ne!(again["graph"][2], before["graph"][2]);
        assert_eq!(again["graph"][2], json!([2, 0.4]));
        let ease_in = apply(
            &mut p,
            json!({"action":"ease","clipId":cid,"effectId":eid,"param":"bloom","curve":"in"}),
        );
        assert!(ease_in["graph"][2][1].as_f64().unwrap() < 0.2);
        let scalar = apply(
            &mut p,
            json!({"action":"layer","length":4,"effects":[{"type":"motion.finish"}]}),
        );
        assert!(request(
            &p,
            std::path::Path::new("."),
            "main",
            &json!({
            "action":"ease","clipId":scalar["clipId"],"effectId":"fx_1",
            "param":"bloom","curve":"in"})
        )
        .is_err());
    }
}
