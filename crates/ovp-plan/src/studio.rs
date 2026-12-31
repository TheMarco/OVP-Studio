//! Human and agent requests share these compilers. A request never writes the project.
use crate::{visual_qc, SceneRenderer};
use ovp_audio::music::{MusicAnalyzer, MusicReport};
use ovp_domain::{motion, sequence_duration};
use ovp_format::*;
use ovp_time::{frame_sample, Rational, WireRational};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};
mod design;
pub use design::numeric_range;
mod dialogue;
pub use dialogue::music_fit_source;
mod editor;
mod finish;
pub(crate) mod interpolation;
mod review;
mod shader;
mod shots;
mod skill;
mod vision;
pub(crate) use vision::map_frame;

fn err(s: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, s.into())
}
fn string<'a>(args: &'a Value, key: &str) -> OvpResult<&'a str> {
    args[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(format!("missing {key}")))
}
fn frame_of(sample: u64, fps: f64) -> i64 {
    (sample as f64 * fps / 48000.).round() as i64
}
fn key(at: i64, v: f64) -> Value {
    json!({"at":at,"value":v,"toNext":"linear"})
}
fn marker(sid: &str, id: String, label: String, frame: i64, kind: MarkerKind) -> Operation {
    Operation::MarkerPut {
        sequence_id: sid.into(),
        marker_id: id,
        marker: Marker {
            label,
            kind,
            frame,
            length: 0,
        },
    }
}
fn beat_marker(sid: &str, index: usize, frame: i64, meter: usize) -> Operation {
    let name = if index % meter == 0 {
        format!("Bar {}", 1 + index / meter)
    } else {
        format!("Beat {}", index + 1)
    };
    marker(
        sid,
        format!("music_beat_{index}"),
        name,
        frame,
        MarkerKind::Note,
    )
}

fn beats(sid: &str, values: &[i64], meter: usize, offset: usize, bars: bool) -> Vec<Operation> {
    values
        .iter()
        .enumerate()
        .filter(|(i, _)| !bars || (i + offset) % meter == 0)
        .map(|(i, &at)| beat_marker(sid, i + offset, at, meter))
        .collect()
}

fn music(p: &Project, dir: &Path, sid: &str, start: i64, end: i64) -> OvpResult<MusicReport> {
    if end <= start || end - start > 48000 * 60 * 60 {
        return Err(err("select a nonempty music range of at most one hour"));
    }
    let mut analyzer = MusicAnalyzer::new();
    for part in ovp_media::mix_chunks(p, sid, start, end, dir)? {
        let audio = part?.0;
        analyzer.push(&audio.left, &audio.right);
    }
    Ok(analyzer.finish())
}
fn envelope(
    m: &MusicReport,
    source: &str,
    band: usize,
    clip: &Clip,
    fps: Rational,
) -> OvpResult<Value> {
    if band >= 48 || clip.length > 100000 || m.frames.is_empty() {
        return Err(err("use band 0–47 and a clip up to 100000 frames"));
    }
    let mut keys = Vec::new();
    let mut peak = 0f32;
    // The mix starts on B(clip.start). At fractional rates the local
    // boundary is B(clip.start + i) - B(clip.start), which can differ from
    // B(i) by a sample and put a transient on the wrong picture.
    let origin = frame_sample(clip.start, fps)?;
    let mut boundary = 0;
    for i in 0..clip.length {
        let a = boundary;
        let b = (frame_sample(clip.start + i + 1, fps)? - origin) as u64;
        boundary = b;
        let v = if source == "beat" {
            let j = m.beats.partition_point(|&t| t < b);
            if j == 0 {
                0.
            } else {
                (1. - (a.saturating_sub(m.beats[j - 1]) as f32 / 9600.)).max(0.)
            }
        } else {
            let range = (a / 960) as usize..(b.div_ceil(960) as usize).min(m.frames.len());
            m.frames
                .get(range)
                .unwrap_or_default()
                .iter()
                .map(|f| match source {
                    "kick" => f.kick,
                    "snare" => f.snare,
                    "hat" => f.hat,
                    "band" => f.bands[band],
                    _ => f.rms,
                })
                .fold(0., f32::max)
        };
        peak = peak.max(v);
        keys.push(key(i, v as f64));
    }
    if peak < 0.00001 {
        return Err(err("no signal in the selected range or band"));
    }
    for k in &mut keys {
        k["value"] = json!((k["value"].as_f64().unwrap() / peak as f64).min(1.));
    }
    Ok(json!({"keys":keys}))
}
fn fresh<T>(map: &BTreeMap<String, T>, prefix: &str) -> String {
    (1..)
        .map(|i| format!("{prefix}_{i}"))
        .find(|k| !map.contains_key(k))
        .unwrap()
}
fn track(name: &str, kind: TrackKind) -> Track {
    Track {
        name: name.into(),
        kind,
        enabled: true,
        locked: false,
        mix: (kind == TrackKind::Audio).then_some(TrackMix {
            gain_db: 0.,
            pan: 0.,
        }),
        extensions: None,
    }
}
pub(super) fn layer(source: ClipSource, name: &str, tid: &str, start: i64, length: i64) -> Clip {
    Clip {
        name: name.into(),
        track_id: tid.into(),
        source,
        start,
        length,
        source_in: WireRational { n: 0, d: 1 },
        speed: WireRational { n: 1, d: 1 },
        enabled: true,
        effects: BTreeMap::new(),
        effect_order: vec![],
        link_group: None,
        extensions: None,
        fades: None,
    }
}
fn add(c: &mut Clip, id: &str, fx: Effect) {
    if !c.effects.contains_key(id) {
        c.effect_order.push(id.into())
    }
    c.effects.insert(id.into(), fx);
}
fn put(sid: &str, cid: &str, c: &Clip, id: &str, fx: Effect) -> Operation {
    let index = c
        .effect_order
        .iter()
        .position(|k| k == id)
        .unwrap_or(c.effect_order.len()) as i64;
    Operation::EffectPut {
        sequence_id: sid.into(),
        clip_id: cid.into(),
        effect_id: id.into(),
        effect: fx,
        index,
    }
}
fn pin_font(family: &str) -> OvpResult<String> {
    let hash = crate::titles::fingerprint(family);
    if hash.is_empty() {
        return Err(err(format!(
            "Font {family} is unavailable. Choose OVP Manrope or install the font."
        )));
    }
    Ok(hash)
}

fn title_style(a: &Value) -> OvpResult<TextStyle> {
    let family = a["family"].as_str().unwrap_or("OVP Manrope");
    Ok(TextStyle {
        family: family.into(),
        font_hash: pin_font(family)?,
        size_px: a["size"].as_f64().unwrap_or(72.),
        rgba: a["color"].as_str().unwrap_or("#FFFFFFFF").into(),
        align: TextAlign::Center,
    })
}
fn make_layer(
    p: &Project,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    start: i64,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let tid = fresh(&seq.tracks, "layer");
    let cid = fresh(&seq.clips, "motion");
    let name = a["name"].as_str().unwrap_or("Graphics");
    let source = if let Some(text) = a["text"].as_str() {
        let style_id = fresh(&p.styles, "type");
        ops.push(Operation::StylePut {
            style_id: style_id.clone(),
            style: title_style(a)?,
        });
        ClipSource::Text {
            text: text.into(),
            style_id,
        }
    } else {
        ClipSource::Generator
    };
    let mut clip = layer(
        source,
        name,
        &tid,
        start,
        a["length"].as_i64().unwrap_or(96),
    );
    if let Some(fxs) = a["effects"].as_array() {
        for f in fxs {
            let id = fresh(&clip.effects, "fx");
            add(
                &mut clip,
                &id,
                motion::effect(
                    string(f, "type")?,
                    f.get("params").cloned().unwrap_or(json!({})),
                )?,
            );
        }
    }
    if clip.effects.is_empty() {
        let ty = if matches!(clip.source, ClipSource::Text { .. }) {
            "motion.type"
        } else {
            "motion.background"
        };
        add(&mut clip, "fx_1", motion::effect(ty, json!({}))?);
    }
    ops.push(Operation::TrackAdd {
        sequence_id: sid.into(),
        track_id: tid.clone(),
        track: track(name, TrackKind::Video),
        index: seq.track_order.len() as i64,
    });
    ops.push(Operation::ClipInsert {
        sequence_id: sid.into(),
        clip_id: cid.clone(),
        clip,
        mode: EditMode::Place,
    });
    Ok(json!({"clipId":cid,"trackId":tid}))
}
fn inspect(
    p: &Project,
    dir: &Path,
    sid: &str,
    seq: &Sequence,
    fps: f64,
    start: i64,
    end: i64,
) -> OvpResult<Value> {
    if end <= start || end - start > 3600 {
        return Err(err("inspect 1–3600 frames per request"));
    }
    let mut renderer = SceneRenderer::new(true)?;
    let mut qc = visual_qc::VisualQc::new(fps);
    let mut issues = vec![];
    let mut titles = vec![];
    for (id, c) in &seq.clips {
        if !c.enabled
            || !seq.tracks[&c.track_id].enabled
            || c.start >= end
            || c.start + c.length <= start
        {
            continue;
        }
        if let ClipSource::Text { text, style_id } = &c.source {
            if let Some(detail) = visual_qc::reading_issue(text, c.length as f64 / fps) {
                issues.push(json!({"kind":"reading","clipId":id,"start":c.start,"end":c.start+c.length,"detail":detail}));
            }
            titles.push((
                c,
                p.styles[style_id].size_px as f32 * 1.5 * text.lines().count() as f32
                    / seq.height as f32,
            ));
        }
    }
    let mut warnings = std::collections::BTreeSet::new();
    for frame in start..end {
        let (rgba, w, h, warn) = renderer.render_monitor_rgba(p, sid, frame, dir)?;
        warnings.extend(warn);
        let rects: Vec<_> = titles
            .iter()
            .filter(|(c, _)| c.start <= frame && frame < c.start + c.length)
            .map(|(c, hh)| {
                let m = crate::motion::title(c, frame - c.start).unwrap_or_default();
                [
                    m.center[0] - m.max_width * 0.5,
                    m.center[1] - hh * 0.5,
                    m.max_width,
                    *hh,
                ]
            })
            .collect();
        qc.push(frame, w, h, &rgba, &rects);
    }
    issues.extend(
        qc.finish()
            .into_iter()
            .map(|f| json!({"kind":f.kind,"start":f.start,"end":f.end,"detail":f.detail})),
    );
    Ok(json!({"findings":issues,"start":start,"end":end,"warnings":warnings}))
}

/// Execute analysis or compile an ordinary V5 transaction for the caller's existing review path.
pub fn request(p: &Project, dir: &Path, branch: &str, a: &Value) -> OvpResult<Value> {
    request_with_clipboard(p, dir, branch, a, None)
}

/// The UI resolves its clipboard against the saved revision of this cut.
/// No pasted project data is taken from untrusted tool arguments.
pub fn request_with_clipboard(
    p: &Project,
    dir: &Path,
    branch: &str,
    a: &Value,
    clipboard: Option<&Project>,
) -> OvpResult<Value> {
    let action = string(a, "action")?;
    if action == "catalog" {
        let family = a["family"].as_str().unwrap_or("OVP Manrope");
        let mut report = json!(motion::catalog());
        report["font"] = json!({"family":family, "fontHash":pin_font(family)?, "bundled":family == "OVP Manrope"});
        return Ok(json!({"report":report}));
    }
    let sid = a["sequenceId"].as_str().unwrap_or(&p.main_sequence_id);
    let seq = p
        .sequences
        .get(sid)
        .ok_or_else(|| err("unknown sequence"))?;
    let fps = Rational::from_wire_positive(seq.fps)?;
    let rate = fps.to_f64();
    let start = a["start"].as_i64().unwrap_or(0);
    let duration = sequence_duration(seq)?.checked_mul(fps)?.ceil_i64()?;
    let end = a["end"].as_i64().unwrap_or(duration);
    if start < 0 || start > ovp_time::MAX_SAFE_INT || end > ovp_time::MAX_SAFE_INT {
        return Err(err("frame out of range"));
    }
    let mut ops = vec![];
    let report = match action {
        action if action.starts_with("shader_") => shader::command(p, dir, sid, a, &mut ops)?,
        "layer" => make_layer(p, sid, seq, a, start, &mut ops)?,
        "karaoke" => {
            let cid = string(a, "clipId")?;
            let c = seq.clips.get(cid).ok_or_else(|| err("select a lyric"))?;
            let ClipSource::Text { text, .. } = &c.source else {
                return Err(err("choose a text layer"));
            };
            let count = text.split_whitespace().count() as i64;
            if count < 1 || count > c.length || count > 4096 {
                return Err(err("leave at least one frame per word, up to 4096 words"));
            }
            let mut boundaries = vec![0, c.length];
            for (id, m) in &seq.markers {
                if id.starts_with("music_beat_")
                    && m.frame > c.start
                    && m.frame < c.start + c.length
                {
                    boundaries.push(m.frame - c.start);
                }
            }
            boundaries.sort_unstable();
            boundaries.dedup();
            let available = boundaries.len() as i64 - 1;
            let on_grid = available >= count;
            let cue = |i: i64| {
                if on_grid {
                    boundaries[(i * available / count) as usize]
                } else {
                    i * c.length / count
                }
            };
            let words: Vec<_> = (0..count).map(|i| [cue(i), cue(i + 1)]).collect();
            let (id, mut f) = if let Some((id, fx)) = c
                .effects
                .iter()
                .find(|(_, f)| f.effect_type == "motion.type")
            {
                (id.clone(), fx.clone())
            } else {
                (
                    fresh(&c.effects, "fx"),
                    motion::effect("motion.type", json!({}))?,
                )
            };
            f.enabled = true;
            f.params.insert("mode".into(), json!("karaoke"));
            f.params.insert("words".into(), json!(words));
            ops.push(put(sid, cid, c, &id, f));
            json!({"clipId":cid,"effectId":id,"wordCount":count,"onGrid":on_grid})
        }
        "title" => {
            let cid = string(a, "clipId")?;
            let c = seq.clips.get(cid).ok_or_else(|| err("choose a title"))?;
            let ClipSource::Text { text, style_id } = &c.source else {
                return Err(err("choose a title"));
            };
            let mut style = p.styles[style_id].clone();
            if let Some(family) = a["family"].as_str() {
                style.family = family.into();
                style.font_hash = pin_font(family)?;
            }
            if let Some(size) = a["size"].as_f64() {
                style.size_px = size
            }
            if let Some(color) = a["color"].as_str() {
                style.rgba = color.into()
            }
            let mut id = style_id.clone();
            if style != p.styles[style_id] {
                if p.sequences.values().flat_map(|s|s.clips.values()).filter(|clip|matches!(&clip.source,ClipSource::Text{style_id:s,..} if s==style_id)).count()>1{
                    id=fresh(&p.styles,"type");
                }
                ops.push(Operation::StylePut {
                    style_id: id.clone(),
                    style,
                });
            }
            let content = a["text"].as_str().unwrap_or(text);
            ops.push(Operation::ClipReplace {
                sequence_id: sid.into(),
                clip_id: cid.into(),
                source: ClipSource::Text {
                    text: content.into(),
                    style_id: id,
                },
                source_in: c.source_in,
            });
            json!({"clipId":cid})
        }
        "effect" | "remove" | "link" => {
            let cid = string(a, "clipId")?;
            let c = seq
                .clips
                .get(cid)
                .ok_or_else(|| err("choose a picture clip"))?;
            let existing_link = if action == "link" {
                c.effects
                    .iter()
                    .find(|(_, f)| {
                        f.effect_type == "motion.link"
                            && motion::value(f, "target") == &a["target"]
                            && motion::value(f, "param") == &a["param"]
                    })
                    .map(|(k, _)| k.as_str())
            } else {
                None
            };
            let id = a["effectId"]
                .as_str()
                .or(existing_link)
                .map(String::from)
                .unwrap_or_else(|| fresh(&c.effects, "fx"));
            if action == "remove" {
                for (key, link) in &c.effects {
                    if link.effect_type == "motion.link" && motion::option(link, "target") == id {
                        ops.push(Operation::EffectRemove {
                            sequence_id: sid.into(),
                            clip_id: cid.into(),
                            effect_id: key.clone(),
                        });
                    }
                }
                ops.push(Operation::EffectRemove {
                    sequence_id: sid.into(),
                    clip_id: cid.into(),
                    effect_id: id.clone(),
                });
            } else {
                let mut fx = if action == "link" {
                    let target = string(a, "target")?;
                    let param = string(a, "param")?;
                    let dst = c
                        .effects
                        .get(target)
                        .ok_or_else(|| err("choose an existing effect"))?;
                    let (lo, hi) = ovp_domain::param_spec(&dst.effect_type, param)
                        .ok_or_else(|| err("select a numeric parameter"))?;
                    let source = a["source"].as_str().unwrap_or("kick");
                    let band = a["band"].as_u64().unwrap_or(0) as usize;
                    let m = music(
                        p,
                        dir,
                        sid,
                        frame_sample(c.start, fps)?,
                        frame_sample(c.start + c.length, fps)?,
                    )?;
                    let envelope = envelope(&m, source, band, c, fps)?;
                    motion::effect(
                        "motion.link",
                        json!({"target":target,"param":param,"source":source,"band":band,
                        "low":a["low"].as_f64().unwrap_or(0f64.clamp(lo,hi)),"high":a["high"].as_f64().unwrap_or(1f64.clamp(lo,hi)),"envelope":envelope}),
                    )?
                } else {
                    let params = a.get("params").cloned().unwrap_or(json!({}));
                    let ty = string(a, "type")?;
                    let mut fx = motion::effect(ty, params.clone())?;
                    if let Some(old) = c.effects.get(&id).filter(|old| old.effect_type == ty) {
                        fx = old.clone();
                        for (k, v) in params.as_object().unwrap() {
                            fx.params.insert(k.clone(), v.clone());
                        }
                    }
                    fx
                };
                if action == "effect"
                    && fx.effect_type == "motion.link"
                    && (a["params"].get("source").is_some() || a["params"].get("band").is_some())
                {
                    let m = music(
                        p,
                        dir,
                        sid,
                        frame_sample(c.start, fps)?,
                        frame_sample(c.start + c.length, fps)?,
                    )?;
                    let curve = envelope(
                        &m,
                        motion::option(&fx, "source"),
                        motion::number(&fx, "band", 0) as usize,
                        c,
                        fps,
                    )?;
                    fx.params.insert("envelope".into(), curve);
                }
                if let Some(enabled) = a["enabled"].as_bool() {
                    fx.enabled = enabled
                }
                ops.push(put(sid, cid, c, &id, fx));
            }
            json!({"clipId":cid,"effectId":id})
        }
        "music" | "markers" => {
            if start >= end || end > duration {
                return Err(err("choose a range inside the timeline"));
            }
            let from = frame_sample(start, fps)?;
            let m = music(p, dir, sid, from, frame_sample(end, fps)?)?;
            // The last few samples of a selection can round up to its
            // exclusive end. Keep detected events on a frame we analyzed.
            let in_range = |sample| frame_of(sample + from as u64, rate).clamp(start, end - 1);
            let grid: Vec<_> = m.beats.iter().copied().map(in_range).collect();
            let meter = a["meter"].as_u64().unwrap_or(4).clamp(1, 16) as usize;
            if action == "markers" {
                if grid.is_empty() {
                    return Err(err(
                        "No beats found. Check the audio track and selected range.",
                    ));
                }
                ops.extend(beats(
                    sid,
                    &grid,
                    meter,
                    a["offset"]
                        .as_u64()
                        .map(|n| n.min(1000000) as usize)
                        .unwrap_or_else(|| {
                            seq.markers
                                .iter()
                                .filter(|(id, m)| id.starts_with("music_beat_") && m.frame < start)
                                .count()
                        }),
                    a["barsOnly"] == true,
                ));
            }
            let sections: Vec<_> = m
                .sections
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let f = in_range(s.sample);
                    if action == "markers" {
                        ops.push(marker(
                            sid,
                            format!("music_section_{f}_{i}"),
                            s.kind.clone(),
                            f,
                            MarkerKind::Scene,
                        ))
                    }
                    json!({"frame":f,"kind":s.kind})
                })
                .collect();
            if action == "markers" {
                // MarkerPut is an upsert. A denser pass (or an explicit offset)
                // can reuse an ID belonging to a beat outside this selection.
                // Reserve those IDs and reuse in-range IDs on repeat analysis.
                let mut new_ids = std::collections::BTreeSet::new();
                for op in &mut ops {
                    if let Operation::MarkerPut { marker_id, .. } = op {
                        let reserved = |id: &str| {
                            new_ids.contains(id)
                                || seq
                                    .markers
                                    .get(id)
                                    .is_some_and(|m| !(start..end).contains(&m.frame))
                        };
                        if reserved(marker_id) {
                            *marker_id = (1..)
                                .map(|n| format!("{marker_id}_{n}"))
                                .find(|id| !reserved(id))
                                .unwrap();
                        }
                        new_ids.insert(marker_id.clone());
                    }
                }
                for (id, marker) in &seq.markers {
                    if (id.starts_with("music_beat_") || id.starts_with("music_section_"))
                        && marker.frame >= start
                        && marker.frame < end
                        && !new_ids.contains(id)
                    {
                        ops.push(Operation::MarkerRemove {
                            sequence_id: sid.into(),
                            marker_id: id.clone(),
                        });
                    }
                }
            }
            let offset = a["featureOffset"].as_u64().unwrap_or(0) as usize;
            let frames:Vec<_>=m.frames.iter().skip(offset).take(a["featureCount"].as_u64().unwrap_or(0).min(500) as usize)
              .map(|f|json!({"sample":f.sample+from as u64,"kick":f.kick,"hat":f.hat,"snare":f.snare,"rms":f.rms,"bands":&f.bands[..]})).collect();
            json!({"bpm":m.bpm,"beats":grid,"sections":sections,"features":frames,"featureTotal":m.frames.len(),"sampleRate":48000})
        }
        "qc" => inspect(p, dir, sid, seq, rate, start, end.min(duration))?,
        "import" => skill::compile(p, sid, seq, a, &mut ops)?,
        "track" | "reframe" | "avoid" | "segment" | "depth" => {
            vision::compile(p, dir, sid, seq, a, &mut ops)?
        }
        "interchangeCheck" => finish::interchange(p, sid, a)?,
        "portrait" => finish::portrait(p, dir, sid, branch, a, &mut ops)?,
        "transition" => finish::transition(seq, sid, a, &mut ops)?,
        "detectScenes" | "stabilize" => shots::compile(p, dir, sid, a, &mut ops)?,
        "template" | "exportTemplate" | "importTemplate" | "ease" | "copyKeyframes"
        | "pasteKeyframes" | "animationInfo" => design::compile(p, sid, a, &mut ops)?,
        "reviewExport" | "reviewImport" | "resolveNote" | "exportChapters" | "transcriptSearch" => {
            let (edits, report) = review::compile(p, a)?;
            ops.extend(edits);
            report
        }
        "syncAudio" | "duckMusic" | "remixMusic" | "levelAudio" => {
            dialogue::compile(p, dir, sid, a, &mut ops)?
        }
        "interpolation" => interpolation::compile(p, dir, sid, a, &mut ops)?,
        _ => editor::compile(p, dir, sid, branch, a, &mut ops, clipboard)?,
    };
    let mut result = json!({"report":report,"revision":p.revision});
    if !ops.is_empty() {
        if p.schema_version == V5_SCHEMA_VERSION {
            let reference = match action {
                "syncAudio" => Some(string(a, "referenceId")?),
                "duckMusic" => Some(string(a, "voiceId")?),
                _ => None,
            };
            if let Some(id) = reference {
                ops.push(Operation::ClipRequire {
                    sequence_id: sid.into(),
                    clip_id: id.into(),
                });
            }
        }
        ovp_domain::reducer::pack_timeline_edits(p, &mut ops);
        if ops.len() > ovp_domain::reducer::MAX_OPERATIONS {
            return Err(err(
                "This edit exceeds 1,000 operations. Select a shorter range.",
            ));
        }
        let hash = digest_json(a)?;
        let tx = Transaction {
            api_version: p.schema_version.clone(),
            project_id: p.project_id.clone(),
            branch_id: branch.into(),
            base_revision: p.revision,
            transaction_id: format!(
                "{}_{}_{}",
                if action.starts_with("shader_") {
                    "shader"
                } else {
                    "music"
                },
                p.revision,
                &hash[..20]
            ),
            description: format!("Studio • {action}"),
            operations: ops,
        };
        let (after, _) =
            ovp_domain::ProjectReducer::reduce_snapshot(p, branch, &tx, "studio", true, None)?;
        if a["previewEdit"] == true {
            result["preview"] = editor::preview_edge(
                p,
                &after,
                dir,
                sid,
                a,
                &result["report"],
                tx.operations.len(),
            )?;
        }
        result["transaction"] = json!(tx);
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
