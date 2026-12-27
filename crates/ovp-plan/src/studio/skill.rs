//! Read the declarative output from claude-music-video. Resolve only imported media.
use super::*;
use std::collections::BTreeSet;
pub(super) fn core(ty: &str, v: Value) -> Effect {
    Effect {
        effect_type: ty.into(),
        version: "1.0.0".into(),
        package_hash: ovp_domain::validate::studio_package(ty),
        enabled: true,
        params: serde_json::from_value(v).unwrap(),
    }
}
fn asset(p: &Project, a: &Value, code: &str, audio: bool) -> OvpResult<(ClipSource, bool)> {
    let mapping = a["assets"][code].as_str();
    let mut found = vec![];
    for (id, file) in &p.assets {
        let name = Path::new(&file.name);
        if !mapping.map_or_else(
            || {
                id == code
                    || name.file_stem() == Some(code.as_ref())
                    || name.file_name() == Path::new(code).file_name()
            },
            |m| m == id,
        ) {
            continue;
        }
        if let Some((st, s)) = file.streams.iter().find(|(_, s)| {
            if audio {
                matches!(s, Stream::Audio { .. })
            } else {
                matches!(s, Stream::Video { .. } | Stream::Still { .. })
            }
        }) {
            found.push((
                ClipSource::Asset {
                    asset_id: id.clone(),
                    stream_id: st.clone(),
                },
                matches!(s, Stream::Still { .. }),
            ));
        }
    }
    if found.len() != 1 {
        return Err(err(format!(
            "Import {code} and map its code to exactly one project asset ID"
        )));
    }
    Ok(found.remove(0))
}
// EDL numbers arrive as JSON floats. Recover a small exact fraction when it
// round-trips at float precision. Rounding 14/24 to microseconds, for example,
// moves a floor-based presentation-time lookup to frame 13.
fn rational(v: f64) -> OvpResult<Rational> {
    const LIMIT: i128 = 1_000_000;
    if !v.is_finite() || v.abs() > ovp_time::MAX_SAFE_INT as f64 {
        return Err(err("Invalid edit-list time or rate"));
    }
    let mut x = v.abs();
    let tolerance = 8.0 * f64::EPSILON * x.max(1.);
    let (mut prev, mut curr) = ((0_i128, 1_i128), (1_i128, 0_i128));
    // Continued-fraction convergents have increasing denominators. Cap both
    // the denominator and each multiplier before taking another step.
    while x <= ovp_time::MAX_SAFE_INT as f64 {
        let k = x.trunc() as i128;
        let (n, d) = (k * curr.0 + prev.0, k * curr.1 + prev.1);
        if d > LIMIT || n > ovp_time::MAX_SAFE_INT as i128 {
            break;
        }
        if (n as f64 / d as f64 - v.abs()).abs() <= tolerance {
            return Ok(Rational::new(if v < 0. { -n } else { n }, d)?);
        }
        (prev, curr) = (curr, (n, d));
        x = x.fract().recip();
    }
    Ok(Rational::new((v * LIMIT as f64).round() as i128, LIMIT)?)
}
fn num(a: &Value, k: &str, d: f64) -> f64 {
    a[k].as_f64().unwrap_or(d)
}
fn pair(a: f64, b: f64, len: i64) -> Value {
    if len < 2 || a == b {
        json!(a)
    } else {
        json!({"keys":[key(0,a),key(len-1,b)]})
    }
}
fn adapt(
    c: &mut Clip,
    s: &Value,
    rate: f64,
    over: bool,
    loss: &mut BTreeSet<String>,
) -> OvpResult<()> {
    let n = |k| num(s, k, 0.);
    let len = c.length;
    let z = &s["zoom"];
    let pan = &s["pan"];
    let scale = z[0].as_f64().or_else(|| z.as_f64()).unwrap_or(1.);
    let xy = |i: usize| {
        pair(
            pan[0][i].as_f64().unwrap_or(0.),
            pan[1][i].as_f64().unwrap_or(0.),
            len,
        )
    };
    if ["zoom", "pan", "rot", "spin"]
        .iter()
        .any(|k| s.get(k).is_some())
    {
        add(
            c,
            "pose",
            core(
                "core.transform",
                json!({"scale":pair(scale,z[1].as_f64().unwrap_or(scale),len),"x":xy(0),"y":xy(1),
            "rotation":pair(n("rot").to_degrees(),(n("rot")+n("spin")*len as f64/rate).to_degrees(),len)}),
            ),
        );
    }
    if n("expo") > 0. {
        add(
            c,
            "light",
            core(
                "color.exposure",
                json!({"stops":n("expo").log2().clamp(-8.,8.)}),
            ),
        )
    }
    if let Some(g) = s["grade"].as_str() {
        match g {
            "orig" => {}
            "mono" => add(
                c,
                "mono",
                motion::effect("motion.shader", json!({"program":"rgb luma"}))?,
            ),
            _ => {
                loss.insert(format!(
                    "Custom grade '{g}' requires its look or rendered plate"
                ));
            }
        }
    }
    if n("scan") + n("invert") > 0. {
        add(
            c,
            "finish",
            motion::effect(
                "motion.finish",
                json!({"scanlines":n("scan"),"invert":n("invert")}),
            )?,
        );
    }
    if n("glitch") + n("mirror") + n("kal") + n("shake") > 0. {
        let mirror = match n("mirror") as i32 {
            1 => "x",
            2 => "y",
            3 => "fold",
            _ => "off",
        };
        add(
            c,
            "camera",
            motion::effect(
                "motion.camera",
                json!({"glitch":n("glitch"),"mirror":mirror,"segments":n("kal").max(1.),"shake":n("shake")*0.02}),
            )?,
        );
    }
    if n("echo") + n("trail") > 0. {
        add(
            c,
            "trail",
            motion::effect(
                "motion.trail",
                json!({"mode":if n("echo")>0.{"echo"}else{"lighten"},"decay":n("trail").max(n("echo"))}),
            )?,
        );
    }
    match s["x"].as_str() {
        Some(style @ ("glitch" | "flash" | "punch" | "shockwave")) => add(
            c,
            "edge",
            motion::effect(
                "motion.transition",
                json!({"edge":"in","style":style,"strength":num(s,"flash",1.)}),
            )?,
        ),
        Some("dissolve") if !over => {}
        Some(v) => {
            loss.insert(format!("Unsupported transition {v}"));
        }
        _ => {}
    }
    if over {
        let mode = match s["blend"].as_str().unwrap_or("screen") {
            "diff" => "difference",
            other => other,
        };
        add(
            c,
            "blend",
            motion::effect("motion.blend", json!({"mode":mode,"mix":num(s,"op",1.)}))?,
        );
        let fade = ((n("fade") * rate).round() as i64).min(len / 2);
        if fade > 0 {
            c.fades = Some(ClipFades {
                head: Some(fade),
                tail: Some(fade),
            })
        }
    }
    for key in s.as_object().ok_or_else(|| err("invalid shot"))?.keys() {
        if !matches!(
            key.as_str(),
            "src"
                | "start"
                | "dur"
                | "in"
                | "speed"
                | "rev"
                | "zoom"
                | "pan"
                | "rot"
                | "spin"
                | "grade"
                | "expo"
                | "mirror"
                | "kal"
                | "shake"
                | "echo"
                | "trail"
                | "glitch"
                | "scan"
                | "invert"
                | "x"
                | "xd"
                | "flash"
                | "op"
                | "fade"
                | "blend"
                | "sync"
                | "size"
                | "motif"
                | "cuts"
        ) {
            loss.insert(format!("Check shot option '{key}' in the source edit"));
        }
    }
    Ok(())
}
pub(super) fn compile(
    p: &Project,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let edl = &a["edl"];
    let song = &a["song"];
    let main = edl["main"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| err("edl.main must contain shots"))?;
    if !seq.clips.is_empty() || !seq.markers.is_empty() {
        return Err(err("choose an empty timeline to import the edit"));
    }
    let rate = num(song, "fps", 24.);
    if !(1.0..=240.).contains(&rate) {
        return Err(err("invalid song frame rate"));
    }
    let to_frame = |s: f64| (s.clamp(0., 86400.) * rate).round() as i64;
    let fps = rational(rate)?;
    let duration = num(song, "duration", 0.);
    if !(0.0..=86400.).contains(&duration) {
        return Err(err("invalid song duration"));
    }
    let end = rational(duration)?.checked_mul(fps)?.ceil_i64()?;
    let mut loss = BTreeSet::new();
    let mut tracks = seq.tracks.clone();
    let mut lane = |name: &str, kind: TrackKind| {
        let id = fresh(&tracks, "mv");
        let tr = track(name, kind);
        tracks.insert(id.clone(), tr);
        id
    };
    let primary = lane("Main cut", TrackKind::Video);
    let mut extra = Vec::<(String, i64)>::new();
    let mut edits = vec![];
    let mut total = 0;
    let mut tail = 0;
    for (over, list) in [
        (false, main.as_slice()),
        (
            true,
            edl["over"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
        ),
    ] {
        for (i, s) in list.iter().enumerate() {
            let code = string(s, "src")?;
            let at = num(s, "start", 0.);
            let start = to_frame(at);
            let mut stop = to_frame(at + num(s, "dur", 0.));
            if end > 0 {
                stop = stop.min(end);
            }
            if stop <= start || at < 0. {
                return Err(err(format!("shot {code} has no frames")));
            }
            let tid = if !over {
                primary.clone()
            } else {
                let j = extra
                    .iter()
                    .position(|(_, e)| *e <= start)
                    .unwrap_or_else(|| {
                        extra.push((lane("Overlay", TrackKind::Video), 0));
                        extra.len() - 1
                    });
                extra[j].1 = stop;
                extra[j].0.clone()
            };
            let cid = format!("mv_{}_{i}", if over { "over" } else { "main" });
            let mut c = layer(ClipSource::Generator, code, &tid, start, stop - start);
            match code {
                "BLACK" | "GEN_GRID" | "GEN_PLASMA" | "GEN_TUNNEL" => {
                    let kind = code.strip_prefix("GEN_").unwrap_or("solid").to_lowercase();
                    let cfg = if code == "BLACK" {
                        json!({"kind":"solid","color":"#000000FF"})
                    } else {
                        json!({"kind":kind})
                    };
                    add(
                        &mut c,
                        "background",
                        motion::effect("motion.background", cfg)?,
                    );
                }
                _ => {
                    let (src, still) = asset(p, a, code, false)?;
                    c.source = src;
                    if !still {
                        let speed = num(s, "speed", 1.);
                        let reverse = s["rev"] == true;
                        let speed = rational(if reverse { -speed } else { speed })?;
                        let origin = rational(num(s, "in", 0.))?;
                        c.speed = speed.to_wire_signed()?;
                        // A reversed shot starts on its last displayed source frame.
                        let offset = if reverse { 1 - c.length } else { 0 };
                        c.source_in =
                            ovp_time::source_time(origin, offset, fps, speed)?.to_wire_signed()?;
                    }
                }
            }
            adapt(&mut c, s, rate, over, &mut loss)?;
            edits.push(Operation::ClipInsert {
                sequence_id: sid.into(),
                clip_id: cid.clone(),
                clip: c,
                mode: EditMode::Place,
            });
            if !over && i > 0 && s["x"] == "dissolve" {
                edits.push(Operation::TransitionPut {
                    sequence_id: sid.into(),
                    transition_id: format!("mv_dissolve_{i}"),
                    transition: Transition {
                        kind: TransitionKind::Dissolve,
                        left: format!("mv_main_{}", i - 1),
                        right: cid,
                        before: 0,
                        after: to_frame(num(s, "xd", 0.3)).max(1),
                    },
                });
            }
            total += 1;
            tail = tail.max(stop);
        }
    }
    if let Some(code) = song["song"].as_str().filter(|s| !s.is_empty()) {
        let (source, _) = asset(p, a, code, true)?;
        let mut c = layer(
            source,
            "Soundtrack",
            &lane("Song", TrackKind::Audio),
            0,
            if end > 0 { end } else { tail },
        );
        // Audio clips use samples in the existing OVP model.
        c.length = frame_sample(c.length, fps)?;
        if let ClipSource::Asset {
            asset_id,
            stream_id,
        } = &c.source
        {
            if let Stream::Audio { duration, .. } = &p.assets[asset_id].streams[stream_id] {
                c.length = c.length.min(
                    Rational::from_wire_positive(*duration)?
                        .checked_mul(Rational::from_i64(ovp_time::AUDIO_RATE))?
                        .floor_i64()?,
                );
            }
        }
        edits.push(Operation::ClipInsert {
            sequence_id: sid.into(),
            clip_id: "mv_song".into(),
            clip: c,
            mode: EditMode::Place,
        });
    }
    ops.push(Operation::SequenceSettings {
        sequence_id: sid.into(),
        width: a["width"].as_i64(),
        height: a["height"].as_i64(),
        fps: fps.to_wire_nonneg()?,
    });
    let mut index = seq.track_order.len();
    let mut pending: Vec<_> = tracks
        .into_iter()
        .filter(|(k, _)| !seq.tracks.contains_key(k))
        .collect();
    pending.sort_by_key(|(k, _)| k[3..].parse::<usize>().unwrap());
    for (track_id, track) in pending {
        ops.push(Operation::TrackAdd {
            sequence_id: sid.into(),
            track_id,
            track,
            index: index as i64,
        });
        index += 1;
    }
    ops.extend(edits);
    if let Some(sections) = song["sections"].as_array() {
        for (i, s) in sections.iter().enumerate() {
            ops.push(marker(
                sid,
                format!("mv_section_{i}"),
                s["name"].as_str().unwrap_or("Section").into(),
                to_frame(num(s, "start", 0.)),
                MarkerKind::Scene,
            ))
        }
    }
    let grid: Vec<i64> = if let Some(beats) = song["beats"].as_array() {
        beats
            .iter()
            .filter_map(Value::as_f64)
            .map(to_frame)
            .collect()
    } else if num(song, "bpm", 0.) > 0. {
        (0..100000)
            .map(|i| to_frame(num(song, "t0", 0.) + i as f64 * 60. / num(song, "bpm", 0.)))
            .take_while(|&f| f < tail)
            .collect()
    } else {
        vec![]
    };
    let bars = ops.len() + grid.len() > 1000;
    if bars {
        loss.insert("Long edit. Placed bars only to fit the transaction limit".into());
    }
    ops.extend(beats(sid, &grid, 4, 0, bars));
    Ok(
        json!({"shots":total,"fps":rate,"beats":grid.len(),"warnings":loss,"note":"Native approximations of skill effects. Supply custom Python/GL artwork as rendered overlays."}),
    )
}
