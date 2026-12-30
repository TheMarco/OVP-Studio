//! Source ranges and timeline tools. Compile ordinary V5 operations so the editor
//! and a reviewed proposal use exactly the same trim, linking and lock rules.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::collections::BTreeSet;
#[path = "visual.rs"]
mod visual;

fn number(a: &Value, k: &str) -> OvpResult<i64> {
    a[k].as_i64()
        .filter(|v| (0..=ovp_time::MAX_SAFE_INT).contains(v))
        .ok_or_else(|| err(format!("Choose a valid {k}")))
}
fn delta(a: &Value) -> OvpResult<i64> {
    a["delta"]
        .as_i64()
        .filter(|v| *v != 0 && v.unsigned_abs() <= 1_000_000_000)
        .ok_or_else(|| err("Choose a nonzero frame change"))
}
fn clip<'a>(s: &'a Sequence, id: &str) -> OvpResult<&'a Clip> {
    s.clips
        .get(id)
        .ok_or_else(|| err("Select a clip in the current cut"))
}
fn offset(stream: &Stream) -> OvpResult<Rational> {
    Ok(match stream {
        Stream::Video { start_offset, .. } | Stream::Audio { start_offset, .. } => start_offset
            .map(Rational::from_wire_nonneg)
            .transpose()?
            .unwrap_or(Rational::ZERO),
        _ => Rational::ZERO,
    })
}
fn stream_length(stream: &Stream, fps: Rational) -> OvpResult<i64> {
    let duration = match stream {
        Stream::Video { duration, .. } | Stream::Audio { duration, .. } => {
            Rational::from_wire_positive(*duration)?
        }
        Stream::Still { .. } => Rational::from_i64(5),
    };
    Ok(duration.checked_mul(fps)?.floor_i64()?)
}
fn frame_time(frame: i64, fps: Rational) -> OvpResult<Rational> {
    Ok(Rational::from_i64(frame).checked_div(fps)?)
}
fn audio(seq: &Sequence, c: &Clip) -> bool {
    seq.tracks[&c.track_id].kind == TrackKind::Audio
}
fn units(seq: &Sequence, c: &Clip, f: i64, fps: Rational) -> OvpResult<i64> {
    Ok(if audio(seq, c) {
        frame_sample(f, fps)?
    } else {
        f
    })
}
fn frame_start(seq: &Sequence, c: &Clip, fps: Rational) -> OvpResult<i64> {
    Ok(if audio(seq, c) {
        Rational::from_i64(c.start)
            .checked_div(Rational::from_i64(48000))?
            .checked_mul(fps)?
            .ceil_i64()?
    } else {
        c.start
    })
}
fn source<'a>(p: &'a Project, id: &str) -> OvpResult<&'a Asset> {
    p.assets
        .get(id)
        .ok_or_else(|| err("Select a source in Media"))
}
type SelectedStream<'a> = Option<(&'a String, &'a Stream)>;
fn streams(asset: &Asset) -> (SelectedStream<'_>, SelectedStream<'_>) {
    (
        asset
            .streams
            .iter()
            .find(|(_, s)| !matches!(s, Stream::Audio { .. })),
        asset
            .streams
            .iter()
            .find(|(_, s)| matches!(s, Stream::Audio { .. })),
    )
}

fn audition_wav(pcm: &ovp_audio::AudioBuffer48k) -> String {
    let count = pcm.left.len().min(pcm.right.len());
    let mut wav = b"RIFF".to_vec();
    let bytes = (count * 4) as u32;
    wav.extend((bytes + 36).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    for n in [16u32, 0x20001, 48000, 192000, 0x100004] {
        wav.extend(n.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    for (&l, &r) in pcm.left.iter().zip(pcm.right.iter()) {
        for v in [l, r] {
            wav.extend(((v.clamp(-1., 1.) * 32767.) as i16).to_le_bytes());
        }
    }
    STANDARD.encode(wav)
}

fn camera_grid(p: &Project, d: &Path, sid: &str, a: &Value) -> OvpResult<Value> {
    let angles = a["angles"]
        .as_array()
        .filter(|v| (1..=4).contains(&v.len()))
        .ok_or_else(|| err("Choose up to four cameras"))?;
    let mut images = BTreeMap::new();
    let mut renderer = SceneRenderer::new(true)?;
    for angle in angles {
        let id = string(angle, "assetId")?;
        let Some(frame) = angle["frame"].as_i64().filter(|v| *v >= 0) else {
            continue;
        };
        if let Ok(tile) = preview(
            p,
            d,
            sid,
            &json!({"assetId":id,"frame":frame}),
            Some(&mut renderer),
        ) {
            if tile["frame"] == frame && tile["png"].is_string() {
                images.insert(id, tile["png"].clone());
            }
        }
    }
    Ok(json!({"images":images}))
}

fn preview(
    p: &Project,
    d: &Path,
    sid: &str,
    a: &Value,
    renderer: Option<&mut SceneRenderer>,
) -> OvpResult<Value> {
    let id = string(a, "assetId")?;
    let asset = source(p, id)?;
    let fps = Rational::from_wire_positive(p.sequences[sid].fps)?;
    let (video, sound) = streams(asset);
    let (stream_id, stream) = video.or(sound).ok_or_else(|| err("No playable streams"))?;
    let len = stream_length(stream, fps)?;
    if len == 0 {
        return Err(err("Source shorter than a frame"));
    }
    let at = number(a, "frame")?.min(len - 1);
    let mut report = json!({"assetId":id,"frame":at,"length":len,"audio":sound.is_some(),"video":video.is_some()});
    if a["listen"] == true {
        let (_, Stream::Audio { index, .. }) = sound.ok_or_else(|| err("No audio to audition"))?
        else {
            return Err(err("No sound"));
        };
        let path = ovp_format::media_path::verified(d, &asset.uri, &asset.sha256)?;
        let position = offset(stream)?.checked_add(frame_time(at, fps)?)?;
        let start = offset(sound.unwrap().1)?;
        let delta = position
            .checked_sub(start)?
            .checked_mul(Rational::from_i64(48000))?
            .floor_i64()?;
        let delay = (-delta).clamp(0, 240000) as usize;
        if delay == 240000 {
            return Err(err("No audio in the next five seconds"));
        }
        let mut pcm = ovp_media::decode_audio_48k_window(
            path,
            *index as i32,
            delta.max(0),
            (240000 - delay) as i64,
        )?;
        if delay > 0 {
            pcm.left.splice(..0, std::iter::repeat_n(0., delay));
            pcm.right.splice(..0, std::iter::repeat_n(0., delay));
        }
        report["wav"] = json!(audition_wav(&pcm));
    } else if video.is_some() {
        let mut tmp = p.clone();
        let seq = tmp.sequences.get_mut(sid).unwrap();
        seq.clips.clear();
        seq.transitions.clear();
        seq.tracks = BTreeMap::from([("viewer".into(), track("Source", TrackKind::Video))]);
        seq.track_order = vec!["viewer".into()];
        seq.extensions = None;
        let mut shot = layer(
            ClipSource::Asset {
                asset_id: id.into(),
                stream_id: stream_id.clone(),
            },
            &asset.name,
            "viewer",
            0,
            len,
        );
        shot.source_in = offset(stream)?.to_wire_nonneg()?;
        seq.clips.insert("view".into(), shot);
        let (width, height) = if renderer.is_some() {
            (240., 160.)
        } else {
            (720., 480.)
        };
        let scale = (seq.width as f64 / width)
            .max(seq.height as f64 / height)
            .max(1.);
        seq.width = (seq.width as f64 / scale).round().max(1.) as i64;
        seq.height = (seq.height as f64 / scale).round().max(1.) as i64;
        let mut single;
        let scene = match renderer {
            Some(r) => r,
            None => {
                single = SceneRenderer::new(true)?;
                &mut single
            }
        };
        let (png, _, _, _) = scene.render_frame_png_bytes(&tmp, sid, at, d)?;
        report["png"] = json!(STANDARD.encode(png));
    }
    Ok(report)
}

pub(super) fn preview_edge(
    p: &Project,
    after: &Project,
    d: &Path,
    sid: &str,
    a: &Value,
    report: &Value,
    count: usize,
) -> OvpResult<Value> {
    let mut renderer = SceneRenderer::new(true)?;
    let action = string(a, "action")?;
    let mut rows = vec![];
    let mut durations = vec![];
    for (doc, label) in [(p, "Before"), (after, "After")] {
        let mut tmp = doc.clone();
        let seq = tmp
            .sequences
            .get_mut(sid)
            .ok_or_else(|| err("No timeline to preview"))?;
        let fps = Rational::from_wire_positive(seq.fps)?;
        let frames = sequence_duration(seq)?.checked_mul(fps)?.ceil_i64()?;
        durations.push(frames);
        let scale = (seq.width as f64 / 320.)
            .max(seq.height as f64 / 180.)
            .max(1.);
        seq.width = (seq.width as f64 / scale).round().max(1.) as i64;
        seq.height = (seq.height as f64 / scale).round().max(1.) as i64;
        let c = seq.clips.get(a["clipId"].as_str().unwrap_or(""));
        let pos = report["at"]
            .as_i64()
            .or_else(|| a["at"].as_i64())
            .unwrap_or(0);
        let mut times = [
            pos,
            pos.saturating_add(report["frames"].as_i64().unwrap_or(1))
                .saturating_sub(1),
        ];
        if action == "extractRange" {
            times = [
                pos - 1,
                if label == "Before" {
                    number(a, "end")?
                } else {
                    pos
                },
            ];
        } else if action == "transition" {
            let cut = report["cut"].as_i64().unwrap_or(pos);
            times = [cut - 1, cut];
        } else if let Some(c) = c.filter(|c| !audio(seq, c)) {
            if action == "roll" || action == "closeGap" {
                let cut = if action == "roll" {
                    c.start + c.length
                } else {
                    c.start
                };
                times = [cut - 1, cut];
            } else if action != "sourceEdit" || a["mode"] == "replace" {
                times = [c.start, c.start + c.length - 1];
            }
        }
        for at in times {
            let png = if at >= 0 && at < frames {
                let (bytes, _, _, _) = renderer.render_frame_png_bytes(&tmp, sid, at, d)?;
                Some(STANDARD.encode(bytes))
            } else {
                None
            };
            rows.push(json!({"label":label,"frame":at,"png":png}));
        }
    }
    Ok(
        json!({"images":rows,"summary":format!("{} changes · {} → {} frames · {} shortened curves · {}",count,durations[0],durations[1],report["trimmedCurves"].as_i64().unwrap_or(0),report["affected"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))}),
    )
}

fn lane<'s>(s: &'s Sequence, a: &Value, k: &str, kind: TrackKind) -> OvpResult<&'s str> {
    let choice = a[k].as_str().filter(|v| !v.is_empty());
    let id = s
        .track_order
        .iter()
        .find(|id| s.tracks[*id].kind == kind && choice.is_none_or(|v| v == id.as_str()))
        .ok_or_else(|| err(format!("Choose a matching {k}")))?;
    if s.tracks[id].locked {
        return Err(err(format!("{} is locked", s.tracks[id].name)));
    }
    Ok(id.as_str())
}

// Split at both boundaries for overwrite. Preserve the outside curve windows
// with the regular split reducer and separate the right-side linked pair.
fn make_space(
    seq: &Sequence,
    sid: &str,
    new: &Clip,
    insert: bool,
    token: &str,
    ops: &mut Vec<Operation>,
) -> OvpResult<()> {
    let start = new.start;
    let end = start
        .checked_add(new.length)
        .ok_or_else(|| err("Range overflow"))?;
    let tail_start = if insert { start } else { end };
    for (id, c) in &seq.clips {
        if c.track_id != new.track_id || c.start + c.length <= start || c.start >= tail_start {
            continue;
        }
        let mut current = id.clone();
        let prior_edits = ops.len();
        let split = |point: i64, part: &str, ops: &mut Vec<Operation>| -> OvpResult<String> {
            let right = format!("split_{token}_{}", ops.len());
            ops.push(Operation::ClipSplit {
                sequence_id: sid.into(),
                clip_id: part.into(),
                at: point,
                right_id: right.clone(),
            });
            if let Some(group) = &c.link_group {
                let suffix = &digest_json(&json!(group))?[..12];
                let link = |clip_id: &str| Operation::ClipLink {
                    sequence_id: sid.into(),
                    clip_id: clip_id.into(),
                    link_group: Some(format!("tail_{token}_{suffix}")),
                };
                ops.push(link(&right));
                if seq.tracks[&c.track_id].kind == TrackKind::Video && point == tail_start {
                    // A delayed mic needs no split of its own. Carry it with
                    // the surviving tail. Earlier passes through make_space
                    // may already have shortened this picture from the right.
                    let stop = ops[..prior_edits]
                        .iter()
                        .filter_map(|op| match op {
                            Operation::ClipSplit {
                                sequence_id,
                                clip_id,
                                at,
                                ..
                            } if sequence_id == sid && clip_id == id => Some(*at),
                            _ => None,
                        })
                        .min()
                        .unwrap_or(c.start + c.length);
                    let fps = Rational::from_wire_positive(seq.fps)?;
                    let window = frame_sample(point, fps)?..frame_sample(stop, fps)?;
                    for (name, mic) in &seq.clips {
                        if mic.link_group.as_ref() == Some(group)
                            && audio(seq, mic)
                            && window.contains(&mic.start)
                        {
                            ops.push(link(name));
                        }
                    }
                }
            }
            Ok(right)
        };
        if c.start < start {
            current = split(start, &current, ops)?;
        }
        if insert {
            continue;
        }
        if c.start + c.length > end {
            split(end, &current, ops)?;
        }
        ops.push(Operation::ClipRemove {
            sequence_id: sid.into(),
            clip_id: current,
            mode: RemoveMode::Lift,
        });
    }
    Ok(())
}
fn place(
    p: &Project,
    sid: &str,
    a: &Value,
    token: &str,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let s = &p.sequences[sid];
    let fps = Rational::from_wire_positive(s.fps)?;
    let id = string(a, "assetId")?;
    let asset = source(p, id)?;
    let (visual, sound) = streams(asset);
    let mode = string(a, "mode")?;
    let kind = a["media"].as_str().unwrap_or("both");
    if !matches!(kind, "audio" | "video" | "both")
        || !matches!(mode, "insert" | "overwrite" | "replace" | "place")
    {
        return Err(err("Unknown placement mode"));
    }
    let from = number(a, "sourceIn")?;
    let to = number(a, "sourceOut")?;
    let at = number(a, "at")?;
    if to <= from
        || at
            .checked_add(to - from)
            .is_none_or(|n| n > ovp_time::MAX_SAFE_INT)
    {
        return Err(err("Set Out after In"));
    }
    let origin = offset(visual.or(sound).ok_or_else(|| err("No streams"))?.1)?;
    let start_time = origin.checked_add(frame_time(from, fps)?)?;
    let end_time = origin.checked_add(frame_time(to, fps)?)?;
    let group = kind == "both" && visual.is_some() && sound.is_some();
    let mut first = None;
    let mut affected = vec![];
    for (stream, is_audio) in [(visual, false), (sound, true)] {
        if kind == if is_audio { "video" } else { "audio" } {
            continue;
        }
        let Some((stream_id, stream)) = stream else {
            continue;
        };
        let cid = format!("edit_{token}_{}", ops.len());
        let src = ClipSource::Asset {
            asset_id: id.into(),
            stream_id: stream_id.clone(),
        };
        let lo = offset(stream)?;
        let start = start_time.max(lo);
        if mode == "replace" {
            let selected = string(a, "clipId")?;
            let target = clip(s, selected)?;
            let (target_id, _) = if audio(s, target) == is_audio {
                (selected, target)
            } else {
                let mut matches = s.clips.iter().filter(|(_, c)| {
                    audio(s, c) == is_audio
                        && c.link_group.is_some()
                        && c.link_group == target.link_group
                });
                let Some((id, c)) = matches.next() else {
                    return Err(err("Choose only the media type of the selected clip"));
                };
                if matches.next().is_some() {
                    return Err(err("Choose a single track to replace"));
                }
                (id.as_str(), c)
            };
            ops.push(Operation::ClipReplace {
                sequence_id: sid.into(),
                clip_id: target_id.into(),
                source: src,
                source_in: start.to_wire_nonneg()?,
            });
            ops.push(Operation::ClipRename {
                sequence_id: sid.into(),
                clip_id: target_id.into(),
                name: asset.name.clone(),
            });
            first.get_or_insert(target_id.to_owned());
            affected.push(target_id.to_owned());
            continue;
        }
        let tid = if is_audio {
            lane(s, a, "audioTrack", TrackKind::Audio)?
        } else {
            lane(s, a, "videoTrack", TrackKind::Video)?
        };
        let (pos, len) = if let Stream::Audio { duration, .. } = stream {
            let rate = Rational::from_i64(48000);
            let until = lo
                .checked_add(Rational::from_wire_positive(*duration)?)?
                .min(end_time);
            let delay = start
                .checked_sub(start_time)?
                .checked_mul(rate)?
                .floor_i64()?;
            let pos = frame_sample(at, fps)?
                .checked_add(delay)
                .ok_or_else(|| err("Audio offset overflow"))?;
            let window = frame_sample(at + to - from, fps)? - pos;
            let available = lo
                .checked_add(Rational::from_wire_positive(*duration)?)?
                .checked_sub(start)?
                .checked_mul(rate)?
                .floor_i64()?;
            if until <= start {
                return Err(err("No sound in this range. Choose picture only."));
            }
            (pos, window.min(available))
        } else {
            if !matches!(stream, Stream::Still { .. }) && to > stream_length(stream, fps)? {
                return Err(err("Out is beyond this source"));
            }
            (at, to - from)
        };
        if len <= 0 {
            return Err(err("Empty source interval"));
        }
        let mut shot = layer(src, &asset.name, tid, pos, len);
        if !matches!(stream, Stream::Still { .. }) {
            shot.source_in = start.to_wire_nonneg()?
        }
        if group {
            shot.link_group = Some(format!("link_{token}"));
        }
        // Ripple the complete selected interval on both lanes. Short or late
        // audio leaves silence inside it, without moving the next sync point.
        let insert = mode == "insert";
        let mut ripple = insert;
        if insert && group && is_audio {
            let boundary = frame_sample(at, fps)?;
            let span = frame_sample(at + (to - from), fps)? - boundary;
            if pos != boundary || len != span {
                let mut window = shot.clone();
                window.start = boundary;
                window.length = span;
                let split_at = ops.len();
                make_space(s, sid, &window, true, token, ops)?;
                // Newly split tails start at the window boundary. Include
                // them in the same sample-clock shift as the later audio.
                let tails: Vec<_> = ops[split_at..]
                    .iter()
                    .filter_map(|op| match op {
                        Operation::ClipSplit { right_id, .. } => Some(right_id.clone()),
                        _ => None,
                    })
                    .collect();
                let moving = tails
                    .iter()
                    .map(|id| (id, &window, span))
                    .chain(
                        s.clips
                            .iter()
                            .filter(|(_, c)| c.track_id == tid && c.start >= boundary)
                            .map(|(id, c)| (id, c, span)),
                    )
                    .collect();
                append_shifts(sid, moving, p.schema_version == V5_SCHEMA_VERSION, ops);
                ripple = false;
            }
        }
        if mode != "place" && (!insert || ripple) {
            make_space(s, sid, &shot, insert, token, ops)?;
        }
        ops.push(Operation::ClipInsert {
            sequence_id: sid.into(),
            clip_id: cid.clone(),
            clip: shot,
            mode: if ripple {
                EditMode::Ripple
            } else {
                EditMode::Place
            },
        });
        first.get_or_insert(cid);
        affected.push(tid.to_string());
    }
    Ok(
        json!({"clipId":first.ok_or_else(||err("No matching source stream"))?,"affected":affected,"at":at,"frames":to-from}),
    )
}
fn selection<'s>(s: &'s Sequence, a: &Value) -> OvpResult<Vec<(&'s String, &'s Clip)>> {
    let mut ids = BTreeSet::new();
    if let Some(values) = a["clipIds"].as_array() {
        for id in values {
            ids.insert(id.as_str().ok_or_else(|| err("Bad clip ID"))?);
        }
    }
    if ids.is_empty() {
        ids.insert(string(a, "clipId")?);
    }
    let mut groups = BTreeSet::new();
    for id in &ids {
        if let Some(group) = clip(s, id)?.link_group.as_ref() {
            groups.insert(group);
        }
    }
    let out: Vec<_> = s
        .clips
        .iter()
        .filter(|(id, c)| {
            ids.contains(id.as_str())
                || (a["linked"] != false
                    && c.link_group.as_ref().is_some_and(|g| groups.contains(g)))
        })
        .collect();
    if out.len() > 500 {
        return Err(err("Choose at most 500 clips"));
    }
    Ok(out)
}
// Keep small edits readable and group large ripples by lane. Explicit IDs
// preserve the selection and linked partners across validation and replay.
fn append_shifts(
    sid: &str,
    shifts: Vec<(&String, &Clip, i64)>,
    v5: bool,
    ops: &mut Vec<Operation>,
) {
    if !v5 || shifts.len() < 500 {
        for (id, c, delta) in shifts {
            ops.push(Operation::ClipMove {
                sequence_id: sid.into(),
                clip_id: id.clone(),
                track_id: c.track_id.clone(),
                start: c.start + delta,
            });
        }
        return;
    }
    let mut groups = BTreeMap::new();
    for (id, c, delta) in shifts {
        if delta != 0 {
            groups
                .entry((&c.track_id, delta))
                .or_insert_with(Vec::new)
                .push(id.clone());
        }
    }
    for ((track, delta), ids) in groups {
        for chunk in ids.chunks(500) {
            ops.push(Operation::ClipShift {
                sequence_id: sid.into(),
                track_id: track.clone(),
                clip_ids: chunk.to_vec(),
                delta,
            });
        }
    }
}

fn paste(
    seq: &Sequence,
    v5: bool,
    sid: &str,
    a: &Value,
    token: &str,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let fps = Rational::from_wire_positive(seq.fps)?;
    let selected = selection(seq, a)?;
    let is_copy = a["action"] == "duplicate";
    let mut first = i64::MAX;
    let mut last = 0;
    for (_, c) in &selected {
        let mut start = frame_start(seq, c, fps)?;
        // A sample-accurate selection may start and end within one frame.
        // Round outward, while preserving frame-aligned audio at NTSC rates.
        if is_copy && audio(seq, c) && frame_sample(start, fps)? > c.start {
            start -= 1;
        }
        first = first.min(start);
        last = last.max(if audio(seq, c) {
            Rational::from_i64(c.start + c.length)
                .checked_div(Rational::from_i64(48000))?
                .checked_mul(fps)?
                .ceil_i64()?
        } else {
            c.start + c.length
        });
    }
    let at = if is_copy { last } else { number(a, "at")? };
    let mut moved = BTreeSet::new();
    if is_copy {
        // Reserve the whole selection as one block. A separate ripple for
        // each copy would close intentional gaps and desync shorter audio.
        let frames = last - first;
        let samples = frame_sample(last, fps)? - frame_sample(first, fps)?;
        let delta = |c: &Clip| if audio(seq, c) { samples } else { frames };
        let mut lanes = BTreeMap::new();
        for (_, c) in &selected {
            let start = c.start + delta(c);
            let end = start + c.length;
            let bounds = lanes.entry(&c.track_id).or_insert((start, end));
            bounds.0 = bounds.0.min(start);
            bounds.1 = bounds.1.max(end);
        }
        let follows = |c: &Clip| {
            lanes
                .get(&c.track_id)
                .is_some_and(|(start, _)| c.start + c.length > *start)
        };
        if seq
            .clips
            .values()
            .any(|c| follows(c) && c.start < lanes[&c.track_id].1)
        {
            let groups: BTreeSet<_> = seq
                .clips
                .values()
                .filter(|c| follows(c))
                .filter_map(|c| c.link_group.as_ref())
                .collect();
            let mut shifts = vec![];
            for (id, c) in &seq.clips {
                if follows(c) || c.link_group.as_ref().is_some_and(|g| groups.contains(g)) {
                    moved.insert(id);
                    shifts.push((id, c, delta(c)));
                }
            }
            append_shifts(sid, shifts, v5, ops);
        }
    }
    let mut id_map = BTreeMap::new();
    for (idx, (id, c)) in selected.iter().enumerate() {
        let mut pasted = (*c).clone();
        pasted.start += units(seq, c, at, fps)? - units(seq, c, first, fps)?;
        if pasted.start < 0 || pasted.start > ovp_time::MAX_SAFE_INT {
            return Err(err("Clip outside the timeline"));
        }
        if let Some(link) = &c.link_group {
            pasted.link_group = Some(format!("lg_{token}_{}", &digest_json(&json!(link))?[..12]))
        }
        let new_id = format!("copy_{token}_{idx}");
        id_map.insert(id.to_string(), new_id.clone());
        ops.push(Operation::ClipInsert {
            sequence_id: sid.into(),
            clip_id: new_id,
            clip: pasted,
            mode: EditMode::Place,
        });
    }
    for (tid, t) in &seq.transitions {
        if let (Some(l), Some(r)) = (id_map.get(&t.left), id_map.get(&t.right)) {
            let mut transition = t.clone();
            transition.left = l.clone();
            transition.right = r.clone();
            ops.push(Operation::TransitionPut {
                sequence_id: sid.into(),
                transition_id: format!("copy_tx_{token}_{}", ops.len()),
                transition,
            });
        } else if moved.contains(&t.right) {
            // An outgoing dissolve belongs at the cut to the next shot.
            if let Some(left) = id_map.get(&t.left) {
                let mut transition = t.clone();
                transition.left = left.clone();
                ops.push(Operation::TransitionPut {
                    sequence_id: sid.into(),
                    transition_id: tid.clone(),
                    transition,
                });
            }
        }
    }
    Ok(json!({"at":at,"copies":id_map,"clipId":id_map.values().next()}))
}
/// Extract a half-open timeline range in a single transaction. Each lane
/// loses exactly the same clock interval, including gaps.
fn extract(
    seq: &Sequence,
    v5: bool,
    sid: &str,
    a: &Value,
    token: &str,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let (start, end) = (number(a, "start")?, number(a, "end")?);
    let fps = Rational::from_wire_positive(seq.fps)?;
    if start >= end || end > sequence_duration(seq)?.checked_mul(fps)?.ceil_i64()? {
        return Err(err("Mark a range inside the timeline"));
    }
    let mut affected = Vec::new();
    for tid in &seq.track_order {
        let t = &seq.tracks[tid];
        let (lo, hi) = if t.kind == TrackKind::Audio {
            (frame_sample(start, fps)?, frame_sample(end, fps)?)
        } else {
            (start, end)
        };
        if !seq
            .clips
            .values()
            .any(|c| c.track_id == *tid && c.start + c.length > lo)
        {
            continue;
        }
        if t.locked {
            return Err(err(format!(
                "Unlock {} before removing a passage across all tracks",
                t.name
            )));
        }
        affected.push(t.name.clone());
        for transition in seq.transitions.values() {
            let right = &seq.clips[&transition.right];
            if right.track_id == *tid
                && right.start - transition.before < hi
                && right.start + transition.after > lo
            {
                return Err(err(
                    "Remove the transition inside this passage before cutting it",
                ));
            }
        }
        // Split the two boundary clips from right to left. sequence.time
        // then drops the interior and moves all later clips in one operation.
        for boundary in [hi, lo] {
            let cut = layer(ClipSource::Generator, "Range", tid, boundary, 1);
            make_space(seq, sid, &cut, true, token, ops)?;
        }
    }
    ops.push(Operation::SequenceTime {
        sequence_id: sid.into(),
        mode: if v5 {
            TimeMode::Extract
        } else {
            TimeMode::Remove
        },
        at_frame: start,
        frame_count: end - start,
    });
    if !v5 {
        let mut adjusted = seq.markers.clone();
        ovp_domain::reducer::extract_markers(&mut adjusted, start, end);
        for (id, m) in &seq.markers {
            match adjusted.get(id) {
                None => ops.push(Operation::MarkerRemove {
                    sequence_id: sid.into(),
                    marker_id: id.clone(),
                }),
                Some(marker) if marker != m => ops.push(Operation::MarkerPut {
                    sequence_id: sid.into(),
                    marker_id: id.clone(),
                    marker: marker.clone(),
                }),
                _ => {}
            }
        }
    }
    Ok(json!({"affected":affected,"at":start,"frames":end-start}))
}

fn caption_style(
    seq: &Sequence,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let tid = string(a, "trackId")?;
    let mode = string(a, "mode")?;
    let accent = a["brand"].as_str().unwrap_or("#FFDA34FF");
    let mut cues = 0;
    let mut skipped = 0;
    if !seq
        .tracks
        .get(tid)
        .is_some_and(|track| track.kind == TrackKind::Caption)
    {
        return Err(err("Choose a caption track"));
    }
    for c in seq.clips.values().filter(|c| c.track_id == tid) {
        if let ClipSource::Text { text, .. } = &c.source {
            if mode == "classic" && !c.effects.values().any(|f| f.effect_type == "motion.type") {
                continue;
            }
            let count = text.split_whitespace().count() as i64;
            if mode == "highlight" && !(1..=4096.min(c.length)).contains(&count) {
                skipped += 1;
            }
            cues += 1;
        }
    }
    if cues > 0 {
        ops.push(Operation::CaptionStyle {
            sequence_id: sid.into(),
            track_id: tid.into(),
            mode: mode.into(),
            accent: accent.into(),
        });
    }
    Ok(json!({"cues":cues,"estimated":mode=="highlight","tooShort":skipped}))
}

fn attributes(
    src: &Sequence,
    s: &Sequence,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let origin = clip(src, string(a, "fromClipId")?)?;
    let mut shortened = 0;
    let choice = a["category"].as_str().unwrap_or("all");
    let mut count = 0;
    for (id, c) in selection(s, a)? {
        if s.tracks[&c.track_id].kind != src.tracks[&origin.track_id].kind
            || std::ptr::eq(c, origin)
        {
            continue;
        }
        let mut dst = c.clone();
        for name in &origin.effect_order {
            let fx = &origin.effects[name];
            let ty = fx.effect_type.as_str();
            if !match choice {
                "all" => true,
                "color" => ty.starts_with("color."),
                "transform" => matches!(ty, "core.transform" | "core.crop"),
                "audio" => ty.starts_with("audio."),
                _ => false,
            } {
                continue;
            }
            let eid = if dst
                .effects
                .get(name)
                .is_some_and(|other| other.effect_type != ty)
            {
                fresh(&dst.effects, "copy_fx")
            } else {
                name.clone()
            };
            let mut fx = fx.clone();
            for value in fx.params.values_mut() {
                let Ok(parsed @ ParamValue::Curve(_)) = ovp_domain::parse_param_value(value) else {
                    continue;
                };
                let ParamValue::Curve(mut curve) = parsed.clone() else {
                    unreachable!()
                };
                let end = c.length - 1;
                if curve.keys.last().is_some_and(|k| k.at > end) {
                    curve.keys.retain(|k| k.at < end);
                    curve.keys.push(Keyframe {
                        at: end,
                        value: ovp_domain::eval_param(&parsed, end),
                        generated: false,
                        to_next: Interpolation::Linear,
                    });
                    *value = json!(curve);
                    shortened += 1;
                }
            }
            ops.push(put(sid, id, &dst, &eid, fx.clone()));
            add(&mut dst, &eid, fx);
            count += 1;
        }
    }
    if count == 0 {
        return Err(err("No matching effects to paste"));
    }
    Ok(json!({"effects":count,"trimmedCurves":shortened}))
}
fn trim(
    p: &Project,
    sid: &str,
    branch: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let s = &p.sequences[sid];
    let id = string(a, "clipId")?;
    let c = clip(s, id)?;
    let d = delta(a)?;
    let fps = Rational::from_wire_positive(s.fps)?;
    let linked = a["linked"] != false;
    let start = frame_start(s, c, fps)?;
    match string(a, "action")? {
        "slip" => {
            for (cid, part) in selection(s, a)? {
                if !matches!(
                    part.source,
                    ClipSource::Asset { .. } | ClipSource::Sequence { .. }
                ) {
                    return Err(err("Choose a source clip"));
                }
                let change = units(s, part, start + d, fps)? - units(s, part, start, fps)?;
                let source = Rational::from_wire_nonneg(part.source_in)?.checked_add(
                    Rational::from_i64(change).checked_div(if audio(s, part) {
                        Rational::from_i64(48000)
                    } else {
                        fps
                    })?,
                )?;
                ops.push(Operation::ClipSlip {
                    sequence_id: sid.into(),
                    clip_id: cid.clone(),
                    source_in: source.to_wire_nonneg()?,
                });
            }
        }
        "roll" => {
            let end = c.start + c.length;
            let right = s
                .clips
                .iter()
                .find(|(_, r)| r.track_id == c.track_id && r.start == end)
                .ok_or_else(|| err("Choose the outgoing picture at a cut"))?;
            let intent = EditorialIntent::RollCut {
                sequence_id: sid.into(),
                left_clip_id: id.into(),
                right_clip_id: right.0.clone(),
                to_frame: end + d,
                include_linked: Some(linked),
            };
            ops.extend(
                ovp_domain::compile_intent(p, "studio_roll", &intent, branch)?
                    .transaction
                    .operations,
            );
        }
        "slide" => {
            for (cid, part) in selection(s, a)? {
                let shift = units(s, part, start + d, fps)? - units(s, part, start, fps)?;
                let neighbor = |before: bool| {
                    s.clips
                        .iter()
                        .find(|(_, other)| {
                            other.track_id == part.track_id
                                && if before {
                                    other.start + other.length == part.start
                                } else {
                                    other.start == part.start + part.length
                                }
                        })
                        .map(|(id, _)| id.clone())
                        .ok_or_else(|| {
                            err("Slide needs an adjacent clip on both sides of each selected track")
                        })
                };
                for (before, edge) in [(true, EditEdge::Tail), (false, EditEdge::Head)] {
                    ops.push(Operation::ClipTrim {
                        sequence_id: sid.into(),
                        clip_id: neighbor(before)?,
                        edge,
                        to: None,
                        delta: Some(shift),
                        mode: EditMode::Place,
                    });
                }
                ops.push(Operation::ClipMove {
                    sequence_id: sid.into(),
                    clip_id: cid.clone(),
                    track_id: part.track_id.clone(),
                    start: part.start + shift,
                });
            }
        }
        _ => return Err(err("Unknown trim")),
    }
    Ok(json!({"clipId":id,"frames":d}))
}
fn close_gap(
    s: &Sequence,
    v5: bool,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let fps = Rational::from_wire_positive(s.fps)?;
    let id = string(a, "clipId")?;
    let target = clip(s, id)?;
    let before = |first: &Clip| {
        s.clips
            .values()
            .filter(|c| c.track_id == first.track_id && c.start < first.start)
            .map(|c| c.start + c.length)
            .max()
            .unwrap_or(0)
    };
    let previous = before(target);
    let gap = target.start - previous;
    if gap <= 0 {
        return Err(err("Select the first clip after a gap"));
    }
    let (frames, samples) = if audio(s, target) {
        let f = Rational::from_i64(gap)
            .checked_div(Rational::from_i64(48000))?
            .checked_mul(fps)?;
        (f.checked_add(Rational::new(1, 2)?)?.floor_i64()?, gap)
    } else {
        (
            gap,
            frame_sample(target.start, fps)? - frame_sample(previous, fps)?,
        )
    };
    let shift = |c: &Clip| if audio(s, c) { samples } else { frames };
    let mut lanes = BTreeMap::new();
    for (_, first) in selection(s, a)? {
        lanes
            .entry(&first.track_id)
            .and_modify(|v: &mut i64| *v = (*v).min(first.start))
            .or_insert(first.start);
    }
    let follows = |c: &Clip| {
        lanes
            .get(&c.track_id)
            .is_some_and(|start| c.start >= *start)
    };
    let groups: BTreeSet<_> = s
        .clips
        .values()
        .filter(|c| follows(c))
        .filter_map(|c| c.link_group.as_ref())
        .collect();
    let mut shifts = vec![];
    for (cid, c) in &s.clips {
        if !follows(c)
            && !(a["linked"] != false && c.link_group.as_ref().is_some_and(|g| groups.contains(g)))
        {
            continue;
        }
        if audio(s, target) && !audio(s, c) && (frame_sample(frames, fps)? - samples).abs() > 1 {
            return Err(err("The audio gap does not align with a picture frame"));
        }
        if c.start < shift(c) {
            return Err(err(
                "Closing this gap would move a linked clip before the start",
            ));
        }
        shifts.push((cid, c, -shift(c)));
    }
    let count = shifts.len();
    append_shifts(sid, shifts, v5, ops);
    Ok(json!({"moved":count}))
}
fn match_frame(p: &Project, s: &Sequence, a: &Value) -> OvpResult<Value> {
    let c = clip(s, string(a, "clipId")?)?;
    let fps = Rational::from_wire_positive(s.fps)?;
    let at = units(s, c, number(a, "at")?, fps)?;
    if !(c.start..c.start + c.length).contains(&at) {
        return Err(err("Park the playhead inside the selected shot"));
    }
    let ClipSource::Asset {
        asset_id,
        stream_id,
    } = &c.source
    else {
        return Err(err("Choose an imported clip"));
    };
    let asset = source(p, asset_id)?;
    let origin = offset(
        streams(asset)
            .0
            .map(|v| v.1)
            .unwrap_or(&asset.streams[stream_id]),
    )?;
    let t = ovp_domain::clip_handle(s, c, at - c.start)?;
    Ok(
        json!({"assetId":asset_id,"time":t.to_wire_nonneg()?,"frame":t.checked_sub(origin)?.checked_mul(fps)?.floor_i64()?.max(0)}),
    )
}
// Beat edits use ordinary picture clips. The soundtrack stays sample-identical.
fn assemble(
    p: &Project,
    sid: &str,
    a: &Value,
    token: &str,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let s = &p.sequences[sid];
    let at = number(a, "at")?;
    let tid = lane(s, a, "videoTrack", TrackKind::Video)?;
    if a["action"] == "angleTake" {
        let end = number(a, "end")?;
        let punches = a["switches"]
            .as_array()
            .filter(|v| (1..=500).contains(&v.len()))
            .ok_or_else(|| err("Record 1 to 500 camera choices"))?;
        if number(&punches[0], "at")? != at || end <= at {
            return Err(err("Check the recorded range"));
        }
        // A camera may run out between punches. Only overwrite covered
        // frames, keeping the existing picture (or gap) until the next cut.
        let fps = Rational::from_wire_positive(s.fps)?;
        let mut covered: Vec<(i64, i64)> = vec![];
        let mut uncovered = vec![];
        let mut shots = vec![];
        for (i, row) in punches.iter().enumerate() {
            let t = number(row, "at")?;
            let next = match punches.get(i + 1) {
                Some(n) => number(n, "at")?,
                None => end,
            };
            if next <= t || next > end {
                return Err(err("Camera changes must increase within the take"));
            }
            let from = number(row, "sourceIn")?;
            let id = string(row, "assetId")?;
            let (_, stream) = streams(source(p, id)?)
                .0
                .ok_or_else(|| err("Choose a camera with a picture stream"))?;
            let length = match stream {
                Stream::Still { .. } => next - t,
                _ => (stream_length(stream, fps)? - from).clamp(0, next - t),
            };
            if length < next - t {
                uncovered.push(json!({"assetId":id,"start":t+length,"end":next}));
            }
            if length == 0 {
                continue;
            }
            let request = json!({"assetId":id,"at":t,"sourceIn":from,"sourceOut":from+length,"videoTrack":tid,"mode":"place","media":"video"});
            place(p, sid, &request, &format!("{token}_{i}"), &mut shots)?;
            if let Some((_, stop)) = covered.last_mut().filter(|(_, stop)| *stop == t) {
                *stop = t + length;
            } else {
                covered.push((t, t + length));
            }
        }
        if shots.is_empty() {
            return Err(err(
                "No camera covers the recorded frames. Choose another camera in Review switches.",
            ));
        }
        // Split from right to left so each earlier cut still targets the
        // original clip ID, even when one clip spans several camera gaps.
        for (i, (start, stop)) in covered.into_iter().rev().enumerate() {
            let span = layer(ClipSource::Generator, "Pass", tid, start, stop - start);
            make_space(s, sid, &span, false, &format!("{token}_{i}"), ops)?;
        }
        let count = shots.len();
        ops.extend(shots);
        let mut warnings = vec![];
        if let Some(first) = uncovered.first() {
            warnings.push(format!("A camera ran out of footage at frame {}. Kept the existing picture or gap wherever footage was missing.",first["start"]));
        }
        return Ok(
            json!({"at":at,"end":end,"count":count,"videoTrack":tid,"uncovered":uncovered,"warnings":warnings}),
        );
    }
    if a["action"] == "angleCut" {
        let end = number(a, "end")?;
        let start = a["sourceIn"].as_i64().unwrap_or(at);
        if !(0..=ovp_time::MAX_SAFE_INT).contains(&start) || end <= at {
            return Err(err("Choose a valid camera range"));
        }
        return place(
            p,
            sid,
            &json!({"assetId":a["assetId"],"at":at,"sourceIn":start,"sourceOut":start+end-at,"videoTrack":tid,"mode":"overwrite","media":"video"}),
            token,
            ops,
        );
    }
    let fps = Rational::from_wire_positive(s.fps)?;
    let every = a["every"].as_u64().unwrap_or(4);
    if !(1..=64).contains(&every) {
        return Err(err("Choose a spacing between 1 and 64 beats"));
    }
    let mut grid: Vec<i64> = s
        .markers
        .iter()
        .filter(|(id, m)| id.starts_with("music_beat_") && m.frame >= at)
        .map(|(_, m)| m.frame)
        .collect();
    grid.sort_unstable();
    grid.dedup();
    let mut points: Vec<i64> = grid.iter().step_by(every as usize).copied().collect();
    if let Some(end) = a["end"].as_i64() {
        points.retain(|&f| f < end);
        points.push(end);
    }
    if points.len() < 2 || points.len() > 501 {
        return Err(err(
            "Analyze the music and add beats first. Choose a range of 1–500 shots.",
        ));
    }
    let ids = a["assetIds"]
        .as_array()
        .ok_or_else(|| err("Pick source shots"))?;
    if ids.is_empty() || ids.len() > 500 {
        return Err(err("Pick 1–500 source assets"));
    }
    let mut sources = vec![];
    for id in ids {
        let key = id.as_str().ok_or_else(|| err("Unknown asset"))?;
        let asset = source(p, key)?;
        let (_, v) = streams(asset)
            .0
            .ok_or_else(|| err("Choose video sources"))?;
        let max = stream_length(v, fps)?;
        let favorites = asset
            .extensions
            .as_ref()
            .and_then(|e| e.get("ovp.library"))
            .and_then(|e| e.get("favorites"))
            .and_then(Value::as_array);
        let frame = |value: &Value| -> OvpResult<i64> {
            Rational::from_wire(
                serde_json::from_value(value.clone()).map_err(|_| err("Invalid favorite"))?,
            )?
            .checked_mul(fps)?
            .floor_i64()
            .map_err(Into::into)
        };
        if let Some(ranges) = favorites.filter(|f| !f.is_empty()) {
            for range in ranges {
                sources.push((key, frame(&range["start"])?, frame(&range["end"])?.min(max)));
            }
        } else {
            sources.push((key, 0, max))
        }
    }
    let mut cursor = 0;
    let mut shots = vec![];
    let mut last_asset = None;
    for pair in points.windows(2) {
        let n = pair[1] - pair[0];
        let mut choices = (0..sources.len())
            .map(|i| (i + cursor) % sources.len())
            .filter(|i| sources[*i].2 - sources[*i].1 >= n);
        let i = choices
            .clone()
            .find(|i| Some(sources[*i].0) != last_asset)
            .or_else(|| choices.next())
            .ok_or_else(|| {
                err(format!(
                    "No select has {n} frames for the beat at {}",
                    pair[0]
                ))
            })?;
        let (key, from, _) = sources[i];
        last_asset = Some(key);
        let shot = place(
            p,
            sid,
            &json!({"assetId":key,"at":pair[0],"sourceIn":from,"sourceOut":from+n,"videoTrack":tid,"mode":"place","media":"video"}),
            token,
            ops,
        )?;
        shots.push(shot);
        cursor = (i + 1) % sources.len();
    }
    Ok(json!({"count":shots.len(),"shots":shots,"videoTrack":tid}))
}

fn edit_compound(
    p: &Project,
    sid: &str,
    branch: &str,
    a: &Value,
    token: &str,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let parent = string(a, "clipId")?;
    let item = clip(&p.sequences[sid], parent)?;
    let ClipSource::Sequence { sequence_id: child } = &item.source else {
        return Err(err("Select a picture group"));
    };
    let seq = &p.sequences[child];
    let mode = string(a, "mode")?;
    if mode == "independent" {
        let id = format!("compound_{token}");
        let mut copy = seq.clone();
        copy.name = format!("{} copy", copy.name);
        ops.push(Operation::SequenceAdd {
            sequence_id: id.clone(),
            sequence: copy,
        });
        ops.push(Operation::ClipReplace {
            sequence_id: sid.into(),
            clip_id: parent.into(),
            source: ClipSource::Sequence {
                sequence_id: id.clone(),
            },
            source_in: item.source_in,
        });
        return Ok(json!({"clipId":parent,"sequenceId":id}));
    }
    let mut uses = 0;
    for s in p.sequences.values() {
        for c in s.clips.values().filter(|c| c.source == item.source) {
            if s.tracks[&c.track_id].locked {
                return Err(err(
                    "A parent track is locked. Make an independent copy first.",
                ));
            }
            uses += 1;
        }
    }
    if uses > 1 && a["linked"] != true {
        return Err(err(
            "This group is shared. Confirm editing linked instances or make it independent.",
        ));
    }
    let part = string(a, "partId")?;
    let member = clip(seq, part)?;
    match mode {
        "enable" => ops.push(Operation::ClipEnable {
            sequence_id: child.clone(),
            clip_id: part.into(),
            enabled: a["enabled"]
                .as_bool()
                .ok_or_else(|| err("Specify enabled"))?,
        }),
        "slip" | "roll" | "slide" => {
            trim(
                p,
                child,
                branch,
                &json!({"action":mode,"clipId":part,"delta":delta(a)?,"linked":false}),
                ops,
            )?;
        }
        "title" => {
            let ClipSource::Text { style_id, .. } = &member.source else {
                return Err(err("Select a title"));
            };
            ops.push(Operation::ClipReplace {
                sequence_id: child.clone(),
                clip_id: part.into(),
                source: ClipSource::Text {
                    text: string(a, "text")?.to_owned(),
                    style_id: style_id.clone(),
                },
                source_in: member.source_in,
            });
        }
        _ => return Err(err("Choose a child edit")),
    }
    Ok(json!({"clipId":parent,"instances":uses,"partId":part}))
}

fn compound(
    p: &Project,
    sid: &str,
    a: &Value,
    token: &str,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let s = &p.sequences[sid];
    if a["action"] == "unpack" {
        let id = string(a, "clipId")?;
        let c = clip(s, id)?;
        let ClipSource::Sequence {
            sequence_id: child_id,
        } = &c.source
        else {
            return Err(err("Select a compound clip"));
        };
        let child = p
            .sequences
            .get(child_id)
            .ok_or_else(|| err("Missing child sequence"))?;
        if c.source_in.n != 0
            || c.speed.n != c.speed.d
            || c.fades.is_some()
            || !c.effects.is_empty()
            || !c.enabled
            || !child_id.starts_with("compound_")
            || child.fps != s.fps
            || child.clips.values().any(|item| {
                item.start + item.length > c.length
                    || child.tracks[&item.track_id].kind != TrackKind::Video
                    || !s
                        .tracks
                        .get(&item.track_id)
                        .is_some_and(|t| t.kind == TrackKind::Video)
            })
        {
            return Err(err(
                "Unpack an untrimmed, unmodified picture compound with its original tracks",
            ));
        }
        ops.push(Operation::ClipRemove {
            sequence_id: sid.into(),
            clip_id: id.into(),
            mode: RemoveMode::Lift,
        });
        let links = c
            .extensions
            .as_ref()
            .and_then(|ext| ext.get("ovp.compound-links"));
        let mut restored = false;
        if let Some(links) = links.filter(|_| c.link_group.is_some()) {
            for (partner, group) in links {
                if s.clips
                    .get(partner)
                    .is_some_and(|other| other.link_group == c.link_group)
                {
                    ops.push(Operation::ClipLink {
                        sequence_id: sid.into(),
                        clip_id: partner.clone(),
                        link_group: Some(
                            group
                                .as_str()
                                .ok_or_else(|| err("Invalid compound link"))?
                                .into(),
                        ),
                    });
                    restored = true;
                }
            }
        }
        let mut remap = BTreeMap::new();
        for (old, sub) in &child.clips {
            let key = format!("piece_{token}_{}", ops.len());
            remap.insert(old.clone(), key.clone());
            let mut piece = sub.clone();
            piece.start += c.start;
            // Duplicates have fresh link IDs. Never join them to the original take.
            if !restored
                && piece.link_group.is_some()
                && (links.is_some() || c.link_group.is_some())
            {
                piece.link_group = c.link_group.clone();
            }
            ops.push(Operation::ClipInsert {
                sequence_id: sid.into(),
                clip_id: key,
                clip: piece,
                mode: EditMode::Place,
            });
        }
        for tr in child.transitions.values() {
            let mut t = tr.clone();
            t.left = remap[&tr.left].clone();
            t.right = remap[&tr.right].clone();
            ops.push(Operation::TransitionPut {
                sequence_id: sid.into(),
                transition_id: format!("join_{token}_{}", ops.len()),
                transition: t,
            });
        }
        if p.sequences
            .values()
            .flat_map(|s| s.clips.values())
            .filter(|item| item.source == c.source)
            .count()
            == 1
        {
            ops.push(Operation::SequenceRemove {
                sequence_id: child_id.clone(),
            });
        }
        return Ok(json!({"clipId":remap.values().next(),"count":remap.len()}));
    }
    let members = selection(s, a)?
        .into_iter()
        .filter(|(_, c)| s.tracks[&c.track_id].kind == TrackKind::Video)
        .collect::<Vec<_>>();
    if members.is_empty() {
        return Err(err(
            "Select picture clips to group. Audio stays on the timeline.",
        ));
    }
    let first = members.iter().map(|(_, c)| c.start).min().unwrap();
    let end = members
        .iter()
        .map(|(_, c)| c.start + c.length)
        .max()
        .unwrap();
    let mut child = s.clone();
    child.name = a["name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .unwrap_or("Compound")
        .into();
    child.extensions = None;
    child.markers.clear();
    child.transitions.clear();
    child.clips.clear();
    for (id, c) in &members {
        let mut sub = (*c).clone();
        sub.start -= first;
        child.clips.insert((*id).clone(), sub);
    }
    let used = |t: &str| child.clips.values().any(|c| c.track_id == t);
    child.track_order.retain(|t| used(t));
    child.tracks.retain(|t, _| used(t));
    let tid = child
        .track_order
        .first()
        .ok_or_else(|| err("Missing track"))?;
    for (id, t) in &s.transitions {
        let left = child.clips.contains_key(&t.left);
        if left != child.clips.contains_key(&t.right) {
            return Err(err("Select both sides of each transition"));
        }
        if left {
            child.transitions.insert(id.clone(), t.clone());
            ops.push(Operation::TransitionRemove {
                sequence_id: sid.into(),
                transition_id: id.clone(),
            });
        }
    }
    let nested = format!("compound_{token}");
    let mut parent = layer(
        ClipSource::Sequence {
            sequence_id: nested.clone(),
        },
        &child.name,
        tid,
        first,
        end - first,
    );
    // A compound has one link slot. Reuse the original for a single
    // group, or unite external partners and remember their links for unpack.
    let groups: BTreeSet<_> = members
        .iter()
        .filter_map(|(_, c)| c.link_group.as_ref())
        .collect();
    if groups.len() == 1 {
        parent.link_group = groups.first().map(|g| (*g).clone());
    } else if !groups.is_empty() {
        let group = format!("nestlink_{token}");
        let mut restored = BTreeMap::new();
        for (id, c) in &s.clips {
            if !child.clips.contains_key(id)
                && c.link_group.as_ref().is_some_and(|g| groups.contains(g))
            {
                restored.insert(id.clone(), json!(&c.link_group));
                ops.push(Operation::ClipLink {
                    sequence_id: sid.into(),
                    clip_id: id.clone(),
                    link_group: Some(group.clone()),
                });
            }
        }
        if !restored.is_empty() {
            parent.link_group = Some(group);
            parent
                .extensions
                .get_or_insert_with(Default::default)
                .insert("ovp.compound-links".into(), restored);
        }
    }
    for (id, _) in members {
        ops.push(Operation::ClipRemove {
            sequence_id: sid.into(),
            clip_id: id.clone(),
            mode: RemoveMode::Lift,
        });
    }
    let id = format!("nest_{token}");
    ops.push(Operation::SequenceAdd {
        sequence_id: nested.clone(),
        sequence: child,
    });
    ops.push(Operation::ClipInsert {
        sequence_id: sid.into(),
        clip_id: id.clone(),
        clip: parent,
        mode: EditMode::Place,
    });
    Ok(json!({"clipId":id,"sequenceId":nested}))
}

fn route_audio(seq: &Sequence, sid: &str, a: &Value, ops: &mut Vec<Operation>) -> OvpResult<Value> {
    let mut graph = seq
        .extensions
        .as_ref()
        .and_then(|e| e.get("ovp.routing"))
        .cloned()
        .unwrap_or_default();
    let track = a["trackId"].as_str();
    let id = track
        .or_else(|| a["busId"].as_str())
        .ok_or_else(|| err("Choose a track or bus"))?;
    if !ovp_format::is_valid_id(id) {
        return Err(err(
            "Use a short bus name with letters, numbers or underscores",
        ));
    }
    let section = if track.is_some() { "tracks" } else { "buses" };
    if a["remove"] == true {
        if track.is_some() || id == "master" {
            return Err(err("Only a mixer bus can be removed"));
        }
        if graph
            .get_mut("buses")
            .and_then(Value::as_object_mut)
            .and_then(|b| b.remove(id))
            .is_none()
        {
            return Err(err("Choose an existing bus"));
        }
        for key in ["buses", "tracks"] {
            if let Some(nodes) = graph.get_mut(key).and_then(Value::as_object_mut) {
                for node in nodes.values_mut() {
                    if node["output"] == id {
                        node["output"] = json!("master")
                    }
                }
            }
        }
    } else {
        let node = if track.is_none() && id == "master" {
            graph.entry("master".into()).or_insert(json!({}))
        } else {
            graph
                .entry(section.into())
                .or_insert(json!({}))
                .as_object_mut()
                .ok_or_else(|| err("Invalid routing"))?
                .entry(id)
                .or_insert(json!({}))
        };
        for key in ["output", "layout", "matrix", "gainDb"] {
            if let Some(v) = a.get(key) {
                node[key] = v.clone()
            }
        }
    }
    let mut check = seq.clone();
    check
        .extensions
        .get_or_insert_with(Default::default)
        .insert("ovp.routing".into(), graph.clone());
    ovp_domain::routing::validate(&check)?;
    ops.push(Operation::SequenceRouting {
        sequence_id: sid.into(),
        routing: graph,
    });
    Ok(json!({"target":id}))
}

pub(super) fn compile(
    p: &Project,
    dir: &Path,
    sid: &str,
    branch: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
    clipboard: Option<&Project>,
) -> OvpResult<Value> {
    let seq = &p.sequences[sid];
    let v5 = p.schema_version == V5_SCHEMA_VERSION;
    let from = if let Some(r) = a["copyRevision"].as_i64() {
        let saved = clipboard.unwrap_or(p);
        if saved.project_id != p.project_id || saved.revision != r {
            return Err(err("Copy the selection again on this cut"));
        }
        let source = saved
            .sequences
            .get(sid)
            .ok_or_else(|| err("Copied sequence is unavailable"))?;
        if source.fps != seq.fps {
            return Err(err("Frame rate changed. Copy again at this rate."));
        }
        source
    } else {
        seq
    };
    let token = &digest_json(&json!([p.revision, a]))?[..16];
    match string(a, "action")? {
        "importCaptions" | "captions" | "editCaption" | "splitCaption" | "mergeCaption"
        | "exportCaptions" => {
            if sid != p.main_sequence_id {
                return Err(err("Open the main timeline to edit captions"));
            }
            let mut report = ovp_io::caption_exchange::compile(p, a)?;
            if let Some(actions) = report.as_object_mut().and_then(|r| r.remove("operations")) {
                let mut changes: Vec<Operation> =
                    serde_json::from_value(actions).map_err(|e| err(e.to_string()))?;
                for op in &mut changes {
                    if let Operation::StylePut { style, .. } = op {
                        style.family = "OVP Manrope".into();
                        style.font_hash = pin_font(&style.family)?;
                    }
                }
                ops.extend(changes);
            }
            Ok(report)
        }
        "extractRange" => extract(seq, v5, sid, a, token, ops),
        "captionStyle" => caption_style(seq, sid, a, ops),
        "captionVisibility" => {
            let id = string(a, "trackId")?;
            if !seq
                .tracks
                .get(id)
                .is_some_and(|t| t.kind == TrackKind::Caption)
            {
                return Err(err("Choose a subtitle track"));
            }
            ops.push(Operation::TrackEnable {
                sequence_id: sid.into(),
                track_id: id.into(),
                enabled: a["enabled"]
                    .as_bool()
                    .ok_or_else(|| err("Missing enabled"))?,
            });
            Ok(json!({}))
        }
        "organize" => {
            let id = string(a, "assetId")?;
            let asset = source(p, id)?;
            let mut library = asset
                .extensions
                .as_ref()
                .and_then(|e| e.get("ovp.library"))
                .cloned()
                .unwrap_or_default();
            for k in ["bin", "tags"] {
                if let Some(v) = a.get(k) {
                    library.insert(k.into(), v.clone());
                }
            }
            if let Some(name) = a["favorite"].as_str().filter(|n| !n.is_empty()) {
                let fps = Rational::from_wire_positive(seq.fps)?;
                let from = number(a, "sourceIn")?;
                let end = number(a, "sourceOut")?;
                let (v, u) = streams(asset);
                let (_, stream) = v.or(u).ok_or_else(|| err("No source"))?;
                if end > stream_length(stream, fps)? || end <= from {
                    return Err(err("Choose a range within the asset"));
                }
                let ranges = library
                    .entry("favorites".into())
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .ok_or_else(|| err("Invalid favorite list"))?;
                ranges.retain(|v| v["label"] != name);
                ranges.push(json!({"label":name,"start":frame_time(from,fps)?.to_wire_nonneg()?,"end":frame_time(end,fps)?.to_wire_nonneg()?}));
            }
            if let Some(name) = a["removeFavorite"].as_str() {
                if let Some(ranges) = library.get_mut("favorites").and_then(|v| v.as_array_mut()) {
                    ranges.retain(|v| v["label"] != name);
                }
            }
            ops.push(Operation::AssetOrganize {
                asset_id: id.into(),
                library,
            });
            Ok(json!({"assetId":id}))
        }
        "beatCut" | "angleCut" | "angleTake" => assemble(p, sid, a, token, ops),
        "editCompound" => edit_compound(p, sid, branch, a, token, ops),
        "compound" | "unpack" => compound(p, sid, a, token, ops),
        "mixTrack" => {
            let id = string(a, "trackId")?;
            let t = seq
                .tracks
                .get(id)
                .filter(|x| x.kind == TrackKind::Audio)
                .ok_or_else(|| err("Choose an audio track"))?;
            if a["solo"] == true {
                for (tid, tr) in &seq.tracks {
                    if tr.kind == TrackKind::Audio && tr.enabled != (tid == id) {
                        ops.push(Operation::TrackEnable {
                            sequence_id: sid.into(),
                            track_id: tid.clone(),
                            enabled: tid == id,
                        });
                    }
                }
                return Ok(json!({"trackId":id,"solo":true}));
            }
            if let Some(on) = a["enabled"].as_bool() {
                ops.push(Operation::TrackEnable {
                    sequence_id: sid.into(),
                    track_id: id.into(),
                    enabled: on,
                });
            }
            if a.get("gainDb").is_some() || a.get("pan").is_some() {
                let mix = t.mix.as_ref().ok_or_else(|| err("Missing mix"))?;
                ops.push(Operation::TrackMix {
                    sequence_id: sid.into(),
                    track_id: id.into(),
                    gain_db: a["gainDb"].as_f64().unwrap_or(mix.gain_db),
                    pan: a["pan"].as_f64().unwrap_or(mix.pan),
                });
            }
            Ok(json!({"trackId":id}))
        }
        "voicePlace" => {
            let aid = string(a, "assetId")?;
            let asset = source(p, aid)?;
            let (stream_id, stream) = streams(asset)
                .1
                .ok_or_else(|| err("Recording has no sound"))?;
            let Stream::Audio { duration, .. } = stream else {
                return Err(err("Expected sound"));
            };
            let fps = Rational::from_wire_positive(seq.fps)?;
            let at = frame_sample(number(a, "at")?, fps)?;
            let n = Rational::from_wire_positive(*duration)?
                .checked_mul(Rational::from_i64(48000))?
                .floor_i64()?;
            let track_id = fresh(&seq.tracks, "voice");
            let cid = format!("take_{token}");
            let mut take = layer(
                ClipSource::Asset {
                    asset_id: aid.into(),
                    stream_id: stream_id.clone(),
                },
                &asset.name,
                &track_id,
                at,
                n,
            );
            take.source_in = offset(stream)?.to_wire_nonneg()?;
            ops.push(Operation::TrackAdd {
                sequence_id: sid.into(),
                track_id: track_id.clone(),
                index: seq.track_order.len() as i64,
                track: track("Voiceover", TrackKind::Audio),
            });
            ops.push(Operation::ClipInsert {
                sequence_id: sid.into(),
                clip_id: cid.clone(),
                clip: take,
                mode: EditMode::Place,
            });
            Ok(json!({"clipId":cid,"trackId":track_id,"samples":n}))
        }
        "sourcePreview" => preview(p, dir, sid, a, None),
        "routeAudio" => route_audio(seq, sid, a, ops),
        "audioMeter" | "voicePreview" => {
            let at = frame_sample(number(a, "at")?, Rational::from_wire_positive(seq.fps)?)?;
            if a["action"] == "audioMeter" {
                let (kind, id) = if let Some(t) = a["trackId"].as_str() {
                    ("track", t)
                } else if let Some(b) = a["busId"].as_str().filter(|v| *v != "master") {
                    ("bus", b)
                } else {
                    ("mix", "")
                };
                ovp_media::print_audio::meter(p, sid, dir, kind, id, at)
            } else {
                let pcm = ovp_media::print_audio::audition(
                    p,
                    sid,
                    dir,
                    string(a, "clipId")?,
                    at,
                    a["clean"] == true,
                )?;
                Ok(json!({"wav":audition_wav(&pcm)}))
            }
        }
        "visualSearch" => visual::search(p, dir, sid, a),
        "cameraGrid" => camera_grid(p, dir, sid, a),
        "sourceEdit" => place(p, sid, a, token, ops),
        "matchFrame" => match_frame(p, seq, a),
        "referenceFrame" => {
            let at = number(a, "at")?;
            let mut tmp = p.clone();
            let seq = tmp.sequences.get_mut(sid).unwrap();
            let scale = (seq.width as f64 / 800.)
                .max(seq.height as f64 / 540.)
                .max(1.);
            seq.width = (seq.width as f64 / scale).round().max(1.) as i64;
            seq.height = (seq.height as f64 / scale).round().max(1.) as i64;
            let (png, _, _, _) =
                SceneRenderer::new(true)?.render_frame_png_bytes(&tmp, sid, at, dir)?;
            Ok(json!({"png":STANDARD.encode(png),"at":at}))
        }
        "pasteClips" => paste(from, v5, sid, a, token, ops),
        "duplicate" => paste(seq, v5, sid, a, token, ops),
        "pasteAttributes" => attributes(from, seq, sid, a, ops),
        "slip" | "roll" | "slide" => trim(p, sid, branch, a, ops),
        "closeGap" => close_gap(seq, v5, sid, a, ops),
        "marker" => {
            let id = a["markerId"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| fresh(&seq.markers, "note"));
            if id.starts_with("music_") {
                return Err(err("Music markers are managed through Analyze mix"));
            }
            if a["remove"] == true {
                ops.push(Operation::MarkerRemove {
                    sequence_id: sid.into(),
                    marker_id: id.clone(),
                });
            } else {
                let kind = match a["kind"].as_str().unwrap_or("note") {
                    "note" => MarkerKind::Note,
                    "scene" => MarkerKind::Scene,
                    "chapter" => MarkerKind::Chapter,
                    _ => return Err(err("Unknown marker kind")),
                };
                let length = if a.get("length").is_none() {
                    0
                } else {
                    number(a, "length")?
                };
                ops.push(Operation::MarkerPut {
                    sequence_id: sid.into(),
                    marker_id: id.clone(),
                    marker: Marker {
                        label: string(a, "label")?.into(),
                        frame: number(a, "at")?,
                        length,
                        kind,
                    },
                });
            }
            Ok(json!({"markerId":id}))
        }
        _ => Err(err("Unknown editing action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Project {
        serde_json::from_str(include_str!(
            "../../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap()
    }
    fn edit(p: &mut Project, a: Value) -> Value {
        let result = request(p, Path::new("."), "main", &a).unwrap();
        let tx = serde_json::from_value(result["transaction"].clone()).unwrap();
        *p = ovp_domain::ProjectReducer::reduce_snapshot(p, "main", &tx, "human", false, None)
            .unwrap()
            .0;
        result["report"].clone()
    }
    #[test]
    fn clipboard_survives_deleting_original() {
        let before = sample();
        let mut after = before.clone();
        after.sequences.get_mut("main").unwrap().clips.clear();
        after.revision += 1;
        let a = json!({"action":"pasteClips","copyRevision":before.revision,"clipIds":["opening"],"at":20});
        assert!(request(&after, Path::new("."), "main", &a).is_err());
        let result =
            request_with_clipboard(&after, Path::new("."), "main", &a, Some(&before)).unwrap();
        assert_eq!(result["transaction"]["operations"][0]["clip"]["start"], 20);
    }
    #[test]
    fn independent_group_does_not_change_linked_original() {
        let mut p = sample();
        let group = edit(&mut p, json!({"action":"compound","clipId":"opening"}));
        let other = edit(
            &mut p,
            json!({"action":"duplicate","clipId":group["clipId"]}),
        );
        let disable = json!({"action":"editCompound","clipId":other["clipId"],"partId":"opening","mode":"enable","enabled":false});
        assert!(request(&p, Path::new("."), "main", &disable).is_err());
        let copy = edit(
            &mut p,
            json!({"action":"editCompound","clipId":other["clipId"],"mode":"independent"}),
        );
        edit(&mut p, disable);
        assert!(p.sequences[group["sequenceId"].as_str().unwrap()].clips["opening"].enabled);
        assert!(!p.sequences[copy["sequenceId"].as_str().unwrap()].clips["opening"].enabled);
    }
    #[test]
    fn compound_preserves_timing_and_unpacks() {
        let mut p = sample();
        let r = edit(&mut p, json!({"action":"compound","clipId":"opening"}));
        assert_eq!(p.sequences.len(), 2);
        edit(&mut p, json!({"action":"unpack","clipId":r["clipId"]}));
        assert_eq!(p.sequences.len(), 1);
        let seq = &p.sequences["main"];
        assert_eq!(seq.clips.values().next().unwrap().length, 144);
    }
    #[test]
    fn short_cameras_leave_original_picture_and_keep_later_switches() {
        let mut p = sample();
        let mut other = p.assets["roll"].clone();
        other.name = "Short camera".into();
        let (_, visual) = other
            .streams
            .iter_mut()
            .find(|(_, s)| matches!(s, Stream::Video { .. }))
            .unwrap();
        if let Stream::Video { duration, .. } = visual {
            *duration = WireRational { n: 1, d: 1 };
        }
        p.assets.insert("short".into(), other);
        let s = &p.sequences["main"];
        let available = stream_length(
            streams(&p.assets["short"]).0.unwrap().1,
            Rational::from_wire_positive(s.fps).unwrap(),
        )
        .unwrap();
        let name = s.clips["opening"].name.clone();
        let r = edit(
            &mut p,
            json!({"action":"angleTake","at":10,"end":110,"switches":[
                {"at":10,"assetId":"short","sourceIn":available-5},
                {"at":20,"assetId":"short","sourceIn":available},
                {"at":30,"assetId":"short","sourceIn":available-10},
                {"at":85,"assetId":"roll","sourceIn":56}
            ]}),
        );
        assert_eq!(r["count"], 3);
        assert_eq!(
            r["uncovered"][0],
            json!({"assetId":"short","start":15,"end":20})
        );
        assert_eq!(r["uncovered"].as_array().unwrap().len(), 3);
        assert!(!r["warnings"].as_array().unwrap().is_empty());
        let mut spans: Vec<_> = p.sequences["main"]
            .clips
            .values()
            .map(|c| (c.start, c.length, c.name == name))
            .collect();
        spans.sort();
        assert_eq!(
            spans,
            [
                (0, 10, true),
                (10, 5, false),
                (15, 15, true),
                (30, 10, false),
                (40, 45, true),
                (85, 25, false),
                (110, 34, true)
            ]
        );
        assert_eq!(p.revision, 1);
    }

    #[test]
    fn live_angle_pass_replaces_one_span_and_keeps_outside_handles() {
        let mut p = sample();
        let mut other = p.assets["roll"].clone();
        other.name = "Camera B".into();
        p.assets.insert("second".into(), other);
        let mut req = json!({"action":"angleTake","at":10,"end":110,"switches":[
            {"at":10,"assetId":"roll","sourceIn":15},{"at":49,"assetId":"second","sourceIn":23},{"at":85,"assetId":"roll","sourceIn":56}
        ]});
        let original = p.clone();
        edit(&mut p, req.clone());
        let s = &p.sequences["main"];
        let mut spans = s
            .clips
            .values()
            .map(|c| (c.start, c.length))
            .collect::<Vec<_>>();
        spans.sort();
        assert_eq!(
            spans,
            vec![(0, 10), (10, 39), (49, 36), (85, 25), (110, 34)]
        );
        assert!(s
            .clips
            .values()
            .any(|c| c.start == 49 && c.name == "Camera B"));
        req["switches"][1]["at"] = json!(10);
        assert!(super::compile(
            &original,
            Path::new("."),
            "main",
            "main",
            &req,
            &mut vec![],
            None
        )
        .is_err());
    }
    #[test]
    fn beat_cut_from_stable_favorite_and_replace_just_one_angle() {
        let mut p = sample();
        edit(
            &mut p,
            json!({"action":"organize","assetId":"roll","bin":"Takes","tags":"dance","favorite":"hero","sourceIn":12,"sourceOut":60}),
        );
        let seq = p.sequences.get_mut("main").unwrap();
        seq.clips.clear();
        for i in 0..=4 {
            seq.markers.insert(
                format!("music_beat_{i}"),
                Marker {
                    frame: i * 24,
                    label: "Beat".into(),
                    kind: MarkerKind::Note,
                    length: 0,
                },
            );
        }
        let r = edit(
            &mut p,
            json!({"action":"beatCut","assetIds":["roll"],"at":0,"every":1}),
        );
        assert_eq!(r["count"], 4);
        edit(
            &mut p,
            json!({"action":"angleCut","assetId":"roll","at":24,"end":48,"sourceIn":48}),
        );
        let seq = &p.sequences["main"];
        assert_eq!(seq.clips.len(), 4);
        assert_eq!(seq.markers.len(), 5);
        assert!(seq.clips.values().all(|c| c.length == 24));
    }
    #[test]
    fn extract_with_thousands_of_beats_updates_ranges_and_undo() {
        let mut p = sample();
        let s = p.sequences.get_mut("main").unwrap();
        let shot = s.clips["opening"].clone();
        // A 20-minute edit with beat markers every half second.
        for i in 1..200 {
            let mut clip = shot.clone();
            clip.start = i * shot.length;
            s.clips.insert(format!("shot_{i}"), clip);
        }
        let mut marker = |id: String, frame, length| {
            s.markers.insert(
                id,
                Marker {
                    frame,
                    length,
                    kind: MarkerKind::Note,
                    label: "Beat".into(),
                },
            );
        };
        for i in 0..2400 {
            marker(format!("music_beat_{i}"), i * 12, 0);
        }
        marker("cross".into(), 14, 48);
        marker("head".into(), 35, 20);
        marker("tail".into(), 12, 21);
        marker("inside".into(), 25, 23);
        let a = json!({"action":"extractRange","start":24,"end":48});
        let result = request(&p, Path::new("."), "main", &a).unwrap();
        let tx = &result["transaction"];
        assert!(tx["operations"].as_array().unwrap().len() <= 4);
        ovp_domain::reducer::validate_transaction_value(tx).unwrap();
        let mut reducer = ovp_domain::ProjectReducer::new(p.clone(), "main").unwrap();
        reducer
            .submit(
                &serde_json::from_value(tx.clone()).unwrap(),
                "human",
                false,
                None,
            )
            .unwrap();
        let m = &reducer.project.sequences["main"].markers;
        assert!(!m.contains_key("inside") && !m.contains_key("music_beat_2"));
        assert_eq!(m["music_beat_4"].frame, 24);
        assert_eq!(m["music_beat_2399"].frame, 2399 * 12 - 24);
        assert_eq!((m["head"].frame, m["head"].length), (24, 7));
        assert_eq!((m["tail"].frame, m["tail"].length), (12, 12));
        assert_eq!((m["cross"].frame, m["cross"].length), (14, 24));
        reducer.restore(reducer.project.revision).unwrap();
        assert_eq!(reducer.project.sequences, p.sequences);
    }

    #[test]
    fn long_caption_import_is_a_single_undoable_transaction() {
        let mut p = sample();
        let text: String = (0..1250)
            .map(|n| {
                let m = n / 60;
                let s = n % 60;
                format!("{n}\n00:{m:02}:{s:02},000 --> 00:{m:02}:{s:02},800\nLine {n}\n\n")
            })
            .collect();
        let a = json!({"action":"importCaptions","text":text});
        let result = request(&p, Path::new("."), "main", &a).unwrap();
        let ops = result["transaction"]["operations"].as_array().unwrap();
        assert!(ops.len() <= 5);
        assert_eq!(
            ops.iter().filter(|o| o["op"] == "caption.insert").count(),
            3
        );
        let tx = serde_json::from_value(result["transaction"].clone()).unwrap();
        p = ovp_domain::ProjectReducer::reduce_snapshot(&p, "main", &tx, "human", false, None)
            .unwrap()
            .0;
        assert_eq!(p.revision, 1);
        let r = request(&p, Path::new("."), "main", &json!({"action":"captions"})).unwrap();
        let cues = r["report"]["tracks"][0]["cues"].as_array().unwrap();
        assert_eq!(cues.len(), 1250);
        assert_eq!(cues[1249]["text"], "Line 1249");
        let tid = &r["report"]["tracks"][0]["trackId"];
        let last = cues[1249]["clipId"].as_str().unwrap();
        let before = p.sequences["main"].clips[last].start;
        for mode in ["highlight", "classic", "lower"] {
            let report = edit(
                &mut p,
                json!({"action":"captionStyle","trackId":tid,"mode":mode}),
            );
            assert_eq!(report["cues"], 1250);
            assert_eq!(
                p.sequences["main"].clips[last].effects.is_empty(),
                mode == "classic"
            );
        }
        edit(&mut p, json!({"action":"extractRange","start":0,"end":24}));
        assert_eq!(p.sequences["main"].clips[last].start, before - 24);
        edit(
            &mut p,
            json!({"action":"extractRange","start":0,"end":26000}),
        );
        assert_eq!(p.sequences["main"].clips[last].start, before - 26024);
    }
    #[test]
    fn caption_roundtrip_uses_valid_style_and_export() {
        let mut p = sample();
        edit(
            &mut p,
            json!({"action":"importCaptions","language":"en","text":"1\n00:00:00,000 --> 00:00:01,000\nTwo\nLines\n"}),
        );
        let info = request(&p, Path::new("."), "main", &json!({"action":"captions"})).unwrap();
        let track = &info["report"]["tracks"][0];
        let result = edit(
            &mut p,
            json!({"action":"captionStyle","trackId":track["trackId"],"mode":"highlight"}),
        );
        assert_eq!(result["estimated"], true);
        assert_eq!(result["cues"], 1);
        assert!(p.sequences["main"].clips.values().any(|c| c
            .effects
            .values()
            .any(|f| f.effect_type == "motion.type"
                && f.params["words"].as_array().unwrap().len() == 2)));
        let vtt = request(
            &p,
            Path::new("."),
            "main",
            &json!({"action":"exportCaptions","trackId":track["trackId"],"format":"vtt"}),
        )
        .unwrap();
        assert!(vtt["report"]["text"]
            .as_str()
            .unwrap()
            .contains("Two\nLines"));
    }
    #[test]
    fn caption_exchange_overlapping_speakers_and_language() {
        let input = r#"<tt xmlns="http://www.w3.org/ns/ttml" xml:lang="de"><body><div>
        <p begin="00:00:01.000" end="00:00:03.000">Hallo</p>
        <p begin="00:00:02.000" end="00:00:04.000">Morgen</p></div></body></tt>"#;
        let mut p = sample();
        edit(
            &mut p,
            json!({"action":"importCaptions","format":"ttml","text":input}),
        );
        let info = request(&p, Path::new("."), "main", &json!({"action":"captions"})).unwrap();
        let track = &info["report"]["tracks"][0];
        let cues = track["cues"].as_array().unwrap();
        assert_eq!(
            cues.iter()
                .map(|c| c["text"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["Hallo", "Hallo\nMorgen", "Morgen"]
        );
        assert!(cues.windows(2).all(|cs| cs[0]["end"] == cs[1]["start"]));
        let out = request(
            &p,
            Path::new("."),
            "main",
            &json!({"action":"exportCaptions","format":"ttml","trackId":track["trackId"]}),
        )
        .unwrap();
        assert!(out["report"]["text"]
            .as_str()
            .unwrap()
            .contains("xml:lang=\"de\""));
    }

    #[test]
    fn caption_exchange_uses_the_timeline_for_broadcast_text() {
        let mut p = sample();
        let input = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="00:00:02.000" end="00:00:04.000">Signal</p></div></body></tt>"#;
        edit(
            &mut p,
            json!({"action":"importCaptions","format":"ttml","text":input,"language":"en"}),
        );
        let info = request(&p, Path::new("."), "main", &json!({"action":"captions"})).unwrap();
        let track = &info["report"]["tracks"][0];
        assert_eq!(track["cues"][0]["text"], "Signal");
        for fmt in ["ttml", "scc", "mcc"] {
            let out = request(
                &p,
                Path::new("."),
                "main",
                &json!({"action":"exportCaptions","trackId":track["trackId"],"format":fmt}),
            )
            .unwrap();
            let search = request(
                &p,
                Path::new("."),
                "main",
                &json!({
                    "action":"transcriptSearch","assetId":"take","format":fmt,
                    "text":out["report"]["text"],"query":"signal"
                }),
            )
            .unwrap();
            assert_eq!(search["report"]["matches"][0]["assetId"], "take", "{fmt}");
            let mut other = sample();
            edit(
                &mut other,
                json!({"action":"importCaptions","format":fmt,"text":out["report"]["text"]}),
            );
            let back = request(
                &other,
                Path::new("."),
                "main",
                &json!({"action":"captions"}),
            )
            .unwrap();
            assert_eq!(
                back["report"]["tracks"][0]["cues"][0]["text"], "Signal",
                "{fmt}"
            );
        }
    }

    #[test]
    fn overwrite_preserves_tail_and_insert_ripples() {
        for (mode, last) in [("overwrite", 144), ("insert", 156)] {
            let mut p = sample();
            let r = edit(
                &mut p,
                json!({"action":"sourceEdit","assetId":"roll","sourceIn":48,"sourceOut":60,"at":12,"mode":mode}),
            );
            let id = r["clipId"].as_str().unwrap();
            let seq = &p.sequences["main"];
            assert_eq!(seq.clips.len(), 3);
            assert_eq!(seq.clips["opening"].length, 12);
            assert_eq!(seq.clips[id].length, 12);
            let tail = seq.clips.values().find(|c| c.start == 24).unwrap();
            assert_eq!(tail.start + tail.length, last);
            let m = request(
                &p,
                Path::new("."),
                "main",
                &json!({"action":"matchFrame","clipId":id,"at":15}),
            )
            .unwrap();
            assert_eq!(m["report"]["frame"], 51);
            edit(&mut p, json!({"action":"slip","clipId":id,"delta":-4}));
            edit(&mut p, json!({"action":"slide","clipId":id,"delta":2}));
            assert_eq!(p.sequences["main"].clips[id].start, 14);
            edit(
                &mut p,
                json!({"action":"roll","clipId":"opening","delta":1}),
            );
            assert_eq!(p.sequences["main"].clips[id].start, 15);
        }
    }
    fn linked_scene() -> Project {
        scene_with_takes(&[(12, 24), (48, 24)])
    }
    fn scene_with_takes(takes: &[(i64, i64)]) -> Project {
        let mut p = sample();
        let s = p.sequences.get_mut("main").unwrap();
        s.fps = WireRational { n: 24, d: 1 };
        s.tracks
            .insert("a1".into(), track("Sound", TrackKind::Audio));
        s.track_order.push("a1".into());
        s.clips.clear();
        p.assets.get_mut("roll").unwrap().streams.insert(
            "sound".into(),
            Stream::Audio {
                index: 1,
                time_base: WireRational { n: 1, d: 48000 },
                duration: WireRational { n: 10, d: 1 },
                sample_rate: 48000,
                channels: 2,
                layout: "stereo".into(),
                start_offset: None,
                sample_count: Some(480000),
            },
        );
        for &(at, length) in takes {
            edit(
                &mut p,
                json!({"action":"sourceEdit","assetId":"roll","sourceIn":0,
                "sourceOut":length,"at":at,"mode":"place"}),
            );
        }
        p
    }
    fn starts(p: &Project, track: &str) -> Vec<i64> {
        let mut values: Vec<_> = p.sequences["main"]
            .clips
            .values()
            .filter(|c| c.track_id == track)
            .map(|c| c.start)
            .collect();
        values.sort();
        values
    }
    fn delayed_mic_scene() -> Project {
        let mut p = scene_with_takes(&[(0, 100)]);
        let s = p.sequences.get_mut("main").unwrap();
        let mic = s.clips.values_mut().find(|c| c.track_id == "a1").unwrap();
        mic.start = 50 * 2000;
        mic.length -= mic.start;
        p
    }

    #[test]
    fn delayed_mic_moves_with_the_surviving_picture_after_a_source_edit() {
        for (mode, at, mic_frame) in [
            ("insert", 30, 60),
            ("overwrite", 30, 50),
            ("overwrite", 40, 50),
        ] {
            let mut p = delayed_mic_scene();
            edit(
                &mut p,
                json!({"action":"sourceEdit","assetId":"roll","sourceIn":0,
                "sourceOut":10,"at":at,"mode":mode}),
            );
            let clips = &p.sequences["main"].clips;
            let (tail, _) = clips
                .iter()
                .find(|(_, c)| c.track_id == "v1" && c.start == at + 10)
                .unwrap();
            let (mic, _) = clips
                .iter()
                .find(|(_, c)| c.track_id == "a1" && c.start == mic_frame * 2000)
                .unwrap();
            let intent = EditorialIntent::MoveLinked {
                sequence_id: "main".into(),
                clip_id: tail.clone(),
                to_start_frame: at + 12,
                target_track_id: None,
            };
            let moved = ovp_domain::compile_intent(&p, "move_tail", &intent, "main").unwrap();
            let after = ovp_domain::ProjectReducer::reduce_snapshot(
                &p,
                "main",
                &moved.transaction,
                "human",
                false,
                None,
            )
            .unwrap()
            .0;
            let now = &after.sequences["main"].clips;
            assert_eq!(now[mic].start, (mic_frame + 2) * 2000, "{mode} at {at}");
            for (id, c) in clips {
                if id != mic && id != tail {
                    assert_eq!(now[id], *c);
                }
            }
        }
    }

    #[test]
    fn a_locked_delayed_mic_blocks_only_edits_that_change_its_link() {
        let mut p = delayed_mic_scene();
        p.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("a1")
            .unwrap()
            .locked = true;
        let mut action = json!({"action":"sourceEdit","assetId":"roll","sourceIn":0,
            "sourceOut":10,"at":30,"mode":"overwrite","media":"video"});
        let error = request(&p, Path::new("."), "main", &action).unwrap_err();
        assert_eq!(error.code, ErrorCode::TrackLocked);
        action["at"] = json!(70);
        edit(&mut p, action);
        assert_eq!(starts(&p, "a1"), [50 * 2000]);
    }

    #[test]
    fn delayed_mic_follows_only_its_own_camera_gap() {
        let mut p = delayed_mic_scene();
        let available = stream_length(
            streams(&p.assets["roll"]).0.unwrap().1,
            Rational::from_wire_positive(p.sequences["main"].fps).unwrap(),
        )
        .unwrap();
        edit(
            &mut p,
            json!({"action":"angleTake","at":10,"end":70,"switches":[
                {"at":10,"assetId":"roll","sourceIn":available-5},
                {"at":30,"assetId":"roll","sourceIn":available-10},
                {"at":60,"assetId":"roll","sourceIn":0}
            ]}),
        );
        let clips = &p.sequences["main"].clips;
        let mic = clips.values().find(|c| c.track_id == "a1").unwrap();
        assert_eq!(mic.start, 50 * 2000);
        assert_eq!(
            clips
                .values()
                .filter(|c| c.track_id == "v1" && c.link_group == mic.link_group)
                .map(|c| (c.start, c.length))
                .collect::<Vec<_>>(),
            [(40, 20)]
        );
    }

    fn long_linked_scene(count: i64) -> Project {
        let mut p = linked_scene();
        let s = p.sequences.get_mut("main").unwrap();
        let mut picture = s
            .clips
            .values()
            .find(|c| c.track_id == "v1")
            .unwrap()
            .clone();
        let mut sound = s
            .clips
            .values()
            .find(|c| c.track_id == "a1")
            .unwrap()
            .clone();
        s.clips.clear();
        for i in 0..count {
            picture.start = 12 + i * 24;
            sound.start = picture.start * 2000;
            picture.link_group = Some(format!("pair_{i}"));
            sound.link_group = picture.link_group.clone();
            s.clips.insert(format!("pic_{i}"), picture.clone());
            s.clips.insert(format!("snd_{i}"), sound.clone());
        }
        p
    }

    #[test]
    fn long_gap_close_keeps_linked_tracks_atomic_and_locked() {
        let mut p = long_linked_scene(1250);
        let action = json!({"action":"closeGap","clipId":"pic_0"});
        let result = request(&p, Path::new("."), "main", &action).unwrap();
        assert_eq!(result["report"]["moved"], 2500);
        let tx = &result["transaction"];
        assert_eq!(tx["operations"].as_array().unwrap().len(), 6);
        ovp_domain::reducer::validate_transaction_value(tx).unwrap();
        let tx: Transaction = serde_json::from_value(tx.clone()).unwrap();
        let mut reducer = ovp_domain::ProjectReducer::new(p.clone(), "main").unwrap();
        reducer.submit(&tx, "human", false, None).unwrap();
        let clips = &reducer.project.sequences["main"].clips;
        for i in 0..1250 {
            assert_eq!(clips[&format!("pic_{i}")].start, i * 24);
            assert_eq!(clips[&format!("snd_{i}")].start, i * 48000);
        }
        reducer.restore(reducer.project.revision).unwrap();
        assert_eq!(reducer.project.sequences, p.sequences);
        p.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("a1")
            .unwrap()
            .locked = true;
        assert!(request(&p, Path::new("."), "main", &action).is_err());
        let mut invalid = Operation::ClipShift {
            sequence_id: "main".into(),
            track_id: "v1".into(),
            clip_ids: vec!["pic_0".into(), "snd_0".into()],
            delta: -12,
        };
        assert!(ovp_domain::apply_operation(&mut p, &invalid).is_err());
        if let Operation::ClipShift { clip_ids, .. } = &mut invalid {
            clip_ids[1] = "pic_0".into();
        }
        assert!(ovp_domain::apply_operation(&mut p, &invalid).is_err());
        assert_eq!(p.sequences["main"].clips["pic_0"].start, 12);
    }
    #[test]
    fn duplicate_at_cut_moves_following_picture_and_sound_together() {
        let mut p = linked_scene();
        let s = p.sequences.get_mut("main").unwrap();
        for c in s.clips.values_mut() {
            if c.start == 48 {
                c.start = 36;
            }
            if c.start == 96000 {
                c.start = 72000;
            }
        }
        let id = s
            .clips
            .iter()
            .find(|(_, c)| c.start == 12)
            .unwrap()
            .0
            .clone();
        let next = s
            .clips
            .iter()
            .find(|(_, c)| c.start == 36)
            .unwrap()
            .0
            .clone();
        s.transitions.insert(
            "cross".into(),
            ovp_format::Transition {
                kind: ovp_format::TransitionKind::Dissolve,
                left: id.clone(),
                right: next.clone(),
                before: 0,
                after: 3,
            },
        );
        let mut locked = p.clone();
        locked
            .sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("a1")
            .unwrap()
            .locked = true;
        let a = json!({"action":"duplicate","clipId":id});
        assert!(request(&locked, Path::new("."), "main", &a).is_err());
        let report = edit(&mut p, a);
        assert_eq!(starts(&p, "v1"), [12, 36, 60]);
        assert_eq!(starts(&p, "a1"), [24000, 72000, 120000]);
        let clips = &p.sequences["main"].clips;
        let dissolve = &p.sequences["main"].transitions["cross"];
        assert_eq!(dissolve.left, report["copies"][&id].as_str().unwrap());
        assert_eq!(dissolve.right, next);
        assert_ne!(
            clips[&id].link_group,
            clips[report["copies"][&id].as_str().unwrap()].link_group
        );
    }
    fn add_short_audio(p: &mut Project) {
        let mut short = p.assets["roll"].clone();
        short.sha256 = ovp_format::sha256_hex(b"short");
        short.uri = "media/short.mov".into();
        if let Stream::Audio {
            duration,
            start_offset,
            sample_count,
            ..
        } = short.streams.get_mut("sound").unwrap()
        {
            *duration = WireRational { n: 1, d: 2 };
            *start_offset = Some(WireRational { n: 1, d: 12 });
            *sample_count = Some(24000);
        }
        p.assets.insert("short".into(), short);
    }

    #[test]
    fn large_edit_short_insert_splits_and_moves_all_later_audio() {
        let mut p = long_linked_scene(1002);
        add_short_audio(&mut p);
        let action = json!({"action":"sourceEdit","assetId":"short","sourceIn":0,
                            "sourceOut":24,"at":24,"mode":"insert"});
        let result = request(&p, Path::new("."), "main", &action).unwrap();
        let tx = &result["transaction"];
        ovp_domain::reducer::validate_transaction_value(tx).unwrap();
        let mut reducer = ovp_domain::ProjectReducer::new(p.clone(), "main").unwrap();
        reducer
            .submit(
                &serde_json::from_value(tx.clone()).unwrap(),
                "human",
                false,
                None,
            )
            .unwrap();
        let s = &reducer.project.sequences["main"];
        for i in 1..1002 {
            let visual = &s.clips[&format!("pic_{i}")];
            let audio = &s.clips[&format!("snd_{i}")];
            assert_eq!(visual.start, 36 + i * 24);
            assert_eq!(audio.start, visual.start * 2000);
            assert_eq!(visual.link_group, audio.link_group);
        }
        assert_eq!(
            &starts(&reducer.project, "a1")[..4],
            &[24000, 52000, 96000, 120000]
        );
        reducer.restore(reducer.project.revision).unwrap();
        assert_eq!(reducer.project.sequences, p.sequences);
    }

    #[test]
    fn large_edit_overwrite_preserves_clips_outside_the_range() {
        let mut p = long_linked_scene(1003);
        let s = p.sequences.get_mut("main").unwrap();
        s.clips.retain(|_, c| c.track_id == "v1");
        for c in s.clips.values_mut() {
            c.link_group = None;
        }
        let Stream::Video { duration, .. } = p
            .assets
            .get_mut("roll")
            .unwrap()
            .streams
            .get_mut("picture")
            .unwrap()
        else {
            unreachable!()
        };
        *duration = WireRational { n: 2000, d: 1 };
        let report = edit(
            &mut p,
            json!({"action":"sourceEdit","assetId":"roll","media":"video",
            "sourceIn":0,"sourceOut":24024,"at":36,"mode":"overwrite"}),
        );
        let clips = &p.sequences["main"].clips;
        assert_eq!(clips.len(), 3);
        assert_eq!(clips["pic_0"].start, 12);
        assert_eq!(clips["pic_1002"].start, 24060);
        assert_eq!(clips[report["clipId"].as_str().unwrap()].length, 24024);
    }

    #[test]
    fn large_edit_duplicate_selection_preserves_all_dissolves_and_undo() {
        // The selection has a transition at every cut including its out point.
        // Even a single batched shift plus 500 inserts and 500 puts exceeds 1000.
        let mut p = long_linked_scene(1000);
        let s = p.sequences.get_mut("main").unwrap();
        s.clips.retain(|_, c| c.track_id == "v1");
        for c in s.clips.values_mut() {
            c.link_group = None;
        }
        let mut ids = Vec::new();
        for i in 0..500 {
            ids.push(format!("pic_{i}"));
            s.transitions.insert(
                format!("cut_{i}"),
                ovp_format::Transition {
                    kind: ovp_format::TransitionKind::Dissolve,
                    left: format!("pic_{i}"),
                    right: format!("pic_{}", i + 1),
                    before: 0,
                    after: 3,
                },
            );
        }
        let action = json!({"action":"duplicate","clipIds":ids});
        let result = request(&p, Path::new("."), "main", &action).unwrap();
        let tx = &result["transaction"];
        ovp_domain::reducer::validate_transaction_value(tx).unwrap();
        let mut reducer = ovp_domain::ProjectReducer::new(p.clone(), "main").unwrap();
        reducer
            .submit(
                &serde_json::from_value(tx.clone()).unwrap(),
                "human",
                false,
                None,
            )
            .unwrap();
        let s = &reducer.project.sequences["main"];
        assert_eq!(s.clips.len(), 1500);
        assert_eq!(s.transitions.len(), 999);
        assert_eq!(
            s.transitions["cut_499"].left,
            result["report"]["copies"]["pic_499"]
        );
        assert_eq!(s.transitions["cut_499"].right, "pic_500");
        assert_eq!(
            starts(&reducer.project, "v1"),
            (0..1500).map(|i| 12 + 24 * i).collect::<Vec<_>>()
        );
        reducer.restore(reducer.project.revision).unwrap();
        assert_eq!(reducer.project.sequences, p.sequences);
    }

    #[test]
    fn linked_insert_reserves_silence_at_both_ends() {
        let mut p = linked_scene();
        add_short_audio(&mut p);
        edit(
            &mut p,
            json!({"action":"sourceEdit","assetId":"short","sourceIn":0,"sourceOut":24,"at":24,"mode":"insert"}),
        );
        assert_eq!(starts(&p, "v1"), [12, 24, 48, 72]);
        assert_eq!(starts(&p, "a1"), [24000, 52000, 96000, 144000]);
        assert_eq!(
            p.sequences["main"]
                .clips
                .values()
                .find(|c| c.start == 52000)
                .unwrap()
                .length,
            24000
        );
    }
    #[test]
    fn closing_picture_gap_moves_later_linked_audio_once_or_rejects_locked() {
        let mut p = linked_scene();
        let first = p.sequences["main"]
            .clips
            .iter()
            .find(|(_, c)| c.start == 12)
            .unwrap()
            .0
            .clone();
        let a = json!({"action":"closeGap","clipId":first});
        // The first clip has no sound partner. The second does.
        let s = p.sequences.get_mut("main").unwrap();
        s.clips.retain(|_, c| c.start != 24000);
        s.clips.get_mut(&first).unwrap().link_group = None;
        s.tracks.get_mut("a1").unwrap().locked = true;
        assert!(request(&p, Path::new("."), "main", &a).is_err());
        p.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("a1")
            .unwrap()
            .locked = false;
        edit(&mut p, a);
        assert_eq!(starts(&p, "v1"), [0, 36]);
        assert_eq!(starts(&p, "a1"), [72000]);
    }
    #[test]
    fn compound_links_all_selected_sound_and_restores_pairs_on_unpack() {
        for count in [1, 2] {
            let mut p = linked_scene();
            let original = p.sequences["main"].clips.clone();
            let ids: Vec<_> = original
                .iter()
                .filter(|(_, c)| c.track_id == "v1")
                .take(count)
                .map(|(id, _)| id)
                .collect();
            let r = edit(&mut p, json!({"action":"compound","clipIds":ids}));
            let seq = &p.sequences["main"];
            let linked = selection(seq, &json!({"clipId":r["clipId"]})).unwrap();
            assert_eq!(linked.len(), 1 + count);
            assert_eq!(
                linked.iter().filter(|(_, c)| c.track_id == "a1").count(),
                count
            );
            let cid = r["clipId"].as_str().unwrap();
            let intent = EditorialIntent::MoveLinked {
                sequence_id: "main".into(),
                clip_id: cid.into(),
                to_start_frame: seq.clips[cid].start + 2,
                target_track_id: None,
            };
            let moved = ovp_domain::compile_intent(&p, "move_nest", &intent, "main").unwrap();
            let after = ovp_domain::ProjectReducer::reduce_snapshot(
                &p,
                "main",
                &moved.transaction,
                "human",
                false,
                None,
            )
            .unwrap()
            .0;
            for (id, c) in linked {
                let delta = if c.track_id == "a1" { 4000 } else { 2 };
                assert_eq!(after.sequences["main"].clips[id].start, c.start + delta);
            }
            edit(&mut p, json!({"action":"unpack","clipId":r["clipId"]}));
            for c in p.sequences["main"].clips.values() {
                assert_eq!(
                    c.link_group,
                    original
                        .values()
                        .find(|v| v.start == c.start)
                        .unwrap()
                        .link_group
                );
            }
        }
    }
    #[test]
    fn gap_marker_duplicate_and_locked_target() {
        let mut p = sample();
        let r = edit(
            &mut p,
            json!({"action":"pasteClips","clipId":"opening","at":200}),
        );
        let id = r["clipId"].as_str().unwrap();
        edit(&mut p, json!({"action":"closeGap","clipId":id}));
        assert_eq!(p.sequences["main"].clips[id].start, 144);
        let r = edit(
            &mut p,
            json!({"action":"marker","label":"Chorus","kind":"chapter","at":12}),
        );
        let mid = r["markerId"].as_str().unwrap();
        assert_eq!(p.sequences["main"].markers[mid].frame, 12);
        edit(
            &mut p,
            json!({"action":"marker","markerId":mid,"remove":true}),
        );
        p.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("v1")
            .unwrap()
            .locked = true;
        assert!(request(&p,Path::new("."),"main",&json!({"action":"sourceEdit","assetId":"roll","sourceIn":0,"sourceOut":12,"at":6,"mode":"overwrite"})).is_err());
    }
}
