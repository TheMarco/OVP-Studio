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

fn numeric_range(effect_type: &str, param: &str) -> Option<(f64, f64)> {
    if motion::definition(effect_type).is_some() {
        motion::range(effect_type, param)
    } else {
        ovp_domain::param_spec(effect_type, param)
    }
}

fn numeric_params(effect_type: &str) -> Vec<(&'static str, f64, f64)> {
    if motion::definition(effect_type).is_some() {
        return motion::definition(effect_type).unwrap()["params"]
            .as_object()
            .map(|params| {
                params
                    .iter()
                    .filter(|(_, v)| v["type"] == "number")
                    .filter_map(|(k, _)| {
                        motion::range(effect_type, k).map(|(lo, hi)| (k.as_str(), lo, hi))
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
    ovp_domain::builtin_param_keys(effect_type)
        .map(|keys| {
            keys.iter()
                .filter_map(|k| ovp_domain::param_spec(effect_type, k).map(|(lo, hi)| (*k, lo, hi)))
                .collect()
        })
        .unwrap_or_default()
}

fn ease_fn(curve: &str, u: f64) -> OvpResult<f64> {
    match curve {
        "linear" => Ok(u),
        "in" => Ok(u * u),
        "out" => Ok(1. - (1. - u) * (1. - u)),
        "both" => Ok(u * u * (3. - 2. * u)),
        _ => Err(err("curve must be in, out, both or linear")),
    }
}

fn ease(seq: &Sequence, sid: &str, a: &Value, ops: &mut Vec<Operation>) -> OvpResult<Value> {
    let cid = string(a, "clipId")?;
    let c = seq.clips.get(cid).ok_or_else(|| err("unknown clipId"))?;
    let eid = string(a, "effectId")?;
    let fx = c.effects.get(eid).ok_or_else(|| err("unknown effectId"))?;
    let param = string(a, "param")?.to_owned();
    let curve = a["curve"].as_str().unwrap_or("linear");
    numeric_range(&fx.effect_type, &param)
        .ok_or_else(|| err("param is not an animatable number"))?;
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
        let v = k0.value + (k1.value - k0.value) * ease_fn(curve, u.clamp(0., 1.))?;
        if t == last {
            points.push(key(t, k1.value))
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

fn animation_info(seq: &Sequence, a: &Value) -> OvpResult<Value> {
    let cid = string(a, "clipId")?;
    let c = seq.clips.get(cid).ok_or_else(|| err("unknown clipId"))?;
    let effects: Vec<Value> = c
        .effect_order
        .iter()
        .filter_map(|id| c.effects.get(id).map(|fx| (id, fx)))
        .map(|(id, fx)| {
            let params: Vec<Value> = numeric_params(&fx.effect_type)
                .into_iter()
                .filter_map(|(name, lo, hi)| {
                    let raw = fx.params.get(name)?;
                    let mut info = json!({"param":name,"range":[lo,hi]});
                    match ovp_domain::parse_param_value(raw).ok()? {
                        ovp_format::ParamValue::Scalar(v) => {
                            info["kind"] = json!("scalar");
                            info["value"] = json!(v);
                        }
                        ovp_format::ParamValue::Curve(curve) => {
                            info["kind"] = json!("curve");
                            info["keyCount"] = json!(curve.keys.len());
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
    Ok(json!({"clipId":cid,"effects":effects}))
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
