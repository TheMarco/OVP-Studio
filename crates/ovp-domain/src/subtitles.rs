//! Subtitle/caption authoring engine: JSON actions -> V5 operation lists.
//!
//! `compile` reads the project's `mainSequenceId` sequence and answers one
//! request object shaped `{ "action": <name>, ... }`. Read-only actions return
//! data directly; mutating actions return `{"operations": [...]}` holding V5
//! operation JSON the caller submits as a transaction. Nothing is committed
//! here.

use ovp_format::{
    is_valid_id, Clip, ClipSource, EditEdge, EditMode, ErrorCode, Operation, OvpError, OvpResult,
    Project, RemoveMode, Sequence, TextAlign, TextStyle, Track, TrackKind,
};
use ovp_time::{Rational, MAX_SAFE_INT};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const EXT_KEY: &str = "ovp.captions";
const MAX_TEXT_CHARS: usize = 16384;
const DEFAULT_STYLE_ID: &str = "captionsStyle";

fn fail(code: ErrorCode, msg: impl Into<String>) -> OvpError {
    OvpError::new(code, msg)
}

fn main_sequence(project: &Project) -> OvpResult<&Sequence> {
    project
        .sequences
        .get(&project.main_sequence_id)
        .ok_or_else(|| {
            fail(
                ErrorCode::NotFound,
                format!("mainSequenceId {} not found", project.main_sequence_id),
            )
        })
}

fn fps_parts(seq: &Sequence) -> OvpResult<(i128, i128)> {
    let fps = Rational::from_wire_positive(seq.fps).map_err(|e| {
        fail(
            ErrorCode::SchemaInvalid,
            format!("invalid sequence fps: {e}"),
        )
    })?;
    Ok((fps.numer(), fps.denom()))
}

/// Milliseconds -> timeline frames at `fps_n/fps_d`, rounded half up.
fn ms_to_frames(ms: i128, fps_n: i128, fps_d: i128) -> OvpResult<i64> {
    let num = ms
        .checked_mul(fps_n)
        .and_then(|v| v.checked_add(500 * fps_d))
        .ok_or_else(|| fail(ErrorCode::NumberRange, "timestamp out of range"))?;
    let den = 1000 * fps_d;
    let frames = num / den;
    if frames < 0 || frames > MAX_SAFE_INT as i128 {
        return Err(fail(ErrorCode::NumberRange, "timestamp out of frame range"));
    }
    Ok(frames as i64)
}

/// Timeline frames -> whole milliseconds at `fps_n/fps_d`, rounded half up.
fn frames_to_ms(frame: i64, fps_n: i128, fps_d: i128) -> i128 {
    let num = frame as i128 * 1000 * fps_d + fps_n / 2;
    num / fps_n
}

fn format_timestamp(ms: i128, vtt: bool) -> String {
    let ms = ms.max(0);
    let total_s = ms / 1000;
    let millis = ms % 1000;
    let h = total_s / 3600;
    let m = (total_s % 3600) / 60;
    let s = total_s % 60;
    if vtt {
        format!("{h:02}:{m:02}:{s:02}.{millis:03}")
    } else {
        format!("{h:02}:{m:02}:{s:02},{millis:03}")
    }
}

/// Parse `HH:MM:SS,mmm`, `HH:MM:SS.mmm` or `MM:SS.mmm` into milliseconds.
fn parse_timestamp(raw: &str) -> OvpResult<i128> {
    let s = raw.trim();
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return Err(fail(ErrorCode::InvalidInput, format!("bad timestamp {s}")));
    }
    let (h_part, m_part, sec_part) = if parts.len() == 3 {
        (Some(parts[0]), parts[1], parts[2])
    } else {
        (None, parts[0], parts[1])
    };
    let h: i128 = h_part.map_or(Ok(0), |v| {
        v.parse::<i128>()
            .map_err(|_| fail(ErrorCode::InvalidInput, format!("bad timestamp {s}")))
    })?;
    let m: i128 = m_part
        .parse()
        .map_err(|_| fail(ErrorCode::InvalidInput, format!("bad timestamp {s}")))?;
    let (sec_str, frac_str) = match sec_part.split_once([',', '.']) {
        Some((a, b)) => (a, b),
        None => (sec_part, "0"),
    };
    if frac_str.len() > 3 || !frac_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(fail(ErrorCode::InvalidInput, format!("bad timestamp {s}")));
    }
    let sec: i128 = sec_str
        .parse()
        .map_err(|_| fail(ErrorCode::InvalidInput, format!("bad timestamp {s}")))?;
    let mut frac: i128 = if frac_str.is_empty() {
        0
    } else {
        frac_str
            .parse()
            .map_err(|_| fail(ErrorCode::InvalidInput, format!("bad timestamp {s}")))?
    };
    for _ in frac_str.len()..3 {
        frac *= 10;
    }
    if m >= 60 || sec >= 60 || h < 0 || m < 0 || sec < 0 {
        return Err(fail(ErrorCode::InvalidInput, format!("bad timestamp {s}")));
    }
    h.checked_mul(3_600_000)
        .and_then(|v| v.checked_add(m * 60_000 + sec * 1000 + frac))
        .ok_or_else(|| fail(ErrorCode::NumberRange, "timestamp out of range"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cue {
    start_ms: i128,
    end_ms: i128,
    text: String,
}

fn split_arrow(line: &str) -> OvpResult<(String, String)> {
    let (a, b) = line
        .split_once("-->")
        .ok_or_else(|| fail(ErrorCode::InvalidInput, format!("bad cue timing: {line}")))?;
    Ok((a.trim().to_string(), b.trim().to_string()))
}

fn parse_cue_line(line: &str) -> OvpResult<(i128, i128)> {
    let (a, b) = split_arrow(line)?;
    let end = b.split_whitespace().next().unwrap_or("");
    Ok((parse_timestamp(&a)?, parse_timestamp(end)?))
}

/// MCP transports can deliver text with a raw leading byte-order mark; Rust's
/// `trim` does not strip it, so remove it before header/timing checks.
fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{FEFF}').unwrap_or(text)
}

fn check_cue(c: &Cue) -> OvpResult<()> {
    if c.text.trim().is_empty() {
        return Err(fail(ErrorCode::InvalidInput, "caption cue has empty text"));
    }
    if c.text.chars().count() > MAX_TEXT_CHARS {
        return Err(fail(
            ErrorCode::SchemaInvalid,
            "caption text exceeds 16384 characters",
        ));
    }
    if c.end_ms <= c.start_ms {
        return Err(fail(
            ErrorCode::InvalidInput,
            "caption end must be after start",
        ));
    }
    Ok(())
}

/// Decode one semicolon-terminated entity. Unknown references stay literal.
/// Bounding the lookup also avoids repeated scans through text full of '&'.
fn entity(after_amp: &str) -> Option<(usize, char, Option<char>)> {
    let end = after_amp.bytes().take(34).position(|b| b == b';')?;
    let key = &after_amp[..end];
    let (first, second) = if let Some(num) = key.strip_prefix('#') {
        let n = if let Some(hex) = num.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        (n, 0)
    } else {
        *web_atoms::NAMED_ENTITIES.get(&after_amp[..=end])?
    };
    if first == 0 {
        return None;
    }
    Some((
        end + 1,
        char::from_u32(first)?,
        (second != 0).then(|| char::from_u32(second)).flatten(),
    ))
}

/// Read subtitle formatting as plain text. Recognize cue tags before
/// decoding entities so an escaped literal like &lt;i&gt; stays visible.
fn plain_cue(body: &[&str]) -> String {
    let mut text = String::new();
    for line in body {
        let mut rest = *line;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            match c {
                '&' => {
                    if let Some((n, first, second)) = entity(rest) {
                        text.push(first);
                        text.extend(second);
                        rest = &rest[n..];
                        continue;
                    }
                }
                '<' => {
                    if let Some(end) = rest
                        .find(['<', '>'])
                        .filter(|&end| rest.as_bytes()[end] == b'>')
                    {
                        let tag = &rest[..end];
                        let name = tag
                            .trim_start_matches('/')
                            .split(['.', ' ', '\t', '/'])
                            .next()
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        let timestamp = tag.as_bytes().first().is_some_and(u8::is_ascii_digit)
                            && tag.contains(':')
                            && parse_timestamp(tag).is_ok();
                        if timestamp
                            || matches!(
                                name.as_str(),
                                "i" | "b"
                                    | "u"
                                    | "s"
                                    | "font"
                                    | "br"
                                    | "v"
                                    | "c"
                                    | "ruby"
                                    | "rt"
                                    | "lang"
                            )
                        {
                            if name == "br" {
                                text.push('\n');
                            }
                            rest = &rest[end + 1..];
                            continue;
                        }
                    }
                }
                '{' if rest.starts_with('\\') => {
                    // SRT files sometimes carry ASS styling such as {\an8}.
                    if let Some(end) = rest
                        .find(['{', '}'])
                        .filter(|&end| rest.as_bytes()[end] == b'}')
                    {
                        rest = &rest[end + 1..];
                        continue;
                    }
                }
                _ => {}
            }
            text.push(c);
        }
        text.push('\n');
    }
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_srt(lines: &[&str]) -> OvpResult<Vec<Cue>> {
    // Timing lines delimit cues. Blank lines may be either separators or
    // paragraph breaks, and some exporters leave them out entirely.
    let looks_timed = |s: &str| {
        s.trim_start()
            .split_once(':')
            .is_some_and(|(prefix, _)| prefix.parse::<i128>().is_ok())
    };
    let mut cues: Vec<Cue> = Vec::new();
    let mut body = 0;
    for (i, line) in lines.iter().enumerate() {
        let Some((left, right)) = line.split_once("-->") else {
            continue;
        };
        let numbered = lines[body..i].last().is_some_and(|s| {
            let s = s.trim();
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
        });
        // Preserve a literal arrow in dialogue, but never hide a malformed
        // numbered cue or a broken timestamp as part of the previous text.
        if !cues.is_empty() && !numbered && !looks_timed(left) && !looks_timed(right) {
            continue;
        }
        let (start_ms, end_ms) = parse_cue_line(line)?;
        let previous = &lines[body..i - usize::from(numbered)];
        if let Some(cue) = cues.last_mut() {
            cue.text = plain_cue(previous);
        } else if previous.iter().any(|s| !s.trim().is_empty()) {
            return Err(fail(
                ErrorCode::InvalidInput,
                "srt block misses timing line",
            ));
        }
        cues.push(Cue {
            start_ms,
            end_ms,
            text: String::new(),
        });
        body = i + 1;
    }
    if let Some(cue) = cues.last_mut() {
        cue.text = plain_cue(&lines[body..]);
    }
    Ok(cues)
}

fn parse_vtt(lines: &[&str]) -> OvpResult<Vec<Cue>> {
    let mut cues = Vec::new();
    for block in lines.split(|line| line.trim().is_empty()) {
        if block.is_empty()
            || matches!(
                block[0].split_whitespace().next(),
                Some("NOTE" | "STYLE" | "REGION")
            )
        {
            continue;
        }
        let index = usize::from(!block[0].contains("-->"));
        let Some(timing) = block.get(index).filter(|line| line.contains("-->")) else {
            continue;
        };
        let (start_ms, end_ms) = parse_cue_line(timing)?;
        cues.push(Cue {
            start_ms,
            end_ms,
            text: plain_cue(&block[index + 1..]),
        });
    }
    Ok(cues)
}

fn parse_captions(text: &str) -> OvpResult<(Vec<Cue>, usize)> {
    let norm = strip_bom(text)
        .trim_start()
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lines: Vec<_> = norm.lines().collect();
    let mut cues = if norm.starts_with("WEBVTT") {
        parse_vtt(&lines[1..])?
    } else {
        parse_srt(&lines)?
    };
    // Count blanks and enforce length limits after the last continuation.
    let total = cues.len();
    cues.retain(|cue| !cue.text.trim().is_empty());
    let skipped_empty = total - cues.len();
    for cue in &cues {
        check_cue(cue)?;
    }
    if cues.is_empty() {
        return Err(fail(
            ErrorCode::InvalidInput,
            if skipped_empty > 0 {
                format!("no captions found (skipped {skipped_empty} empty cues)")
            } else {
                "no captions found".into()
            },
        ));
    }
    Ok((cues, skipped_empty))
}

/// Read source-language cues without inserting a track. Retain the complete
/// cue text rather than fabricating timestamps for each word.
pub fn source_cues(text: &str, asset: &str) -> OvpResult<Value> {
    let rows=parse_captions(text)?.0.into_iter().map(|c|json!({
        "text":c.text,"assetId":asset,"start":c.start_ms as f64/1000.,"end":c.end_ms as f64/1000.
    })).collect::<Vec<_>>();
    Ok(json!({"words":rows}))
}

fn fresh_id(base: &str, taken: &mut BTreeMap<String, ()>) -> String {
    let mut n = taken.len() + 1;
    loop {
        let id = format!("{base}{n}");
        if !taken.contains_key(&id) && is_valid_id(&id) {
            taken.insert(id.clone(), ());
            return id;
        }
        n += 1;
    }
}

fn default_style() -> TextStyle {
    TextStyle {
        family: "Inter".into(),
        font_hash: "0".repeat(64),
        size_px: 48.0,
        rgba: "#ffffffff".into(),
        align: TextAlign::Center,
    }
}

fn caption_clips<'a>(seq: &'a Sequence, track_id: &str) -> Vec<(&'a String, &'a Clip)> {
    let mut v: Vec<(&String, &Clip)> = seq
        .clips
        .iter()
        .filter(|(_, c)| c.track_id == track_id)
        .collect();
    v.sort_by_key(|(_, c)| (c.start, c.length));
    v
}

fn track_language(track: &Track) -> Option<String> {
    track
        .extensions
        .as_ref()?
        .get(EXT_KEY)?
        .get("language")?
        .as_str()
        .map(str::to_string)
}

fn track_label(track: &Track) -> Option<String> {
    track
        .extensions
        .as_ref()?
        .get(EXT_KEY)?
        .get("label")?
        .as_str()
        .map(str::to_string)
}

fn caption_track_info(seq: &Sequence, track_id: &str) -> OvpResult<Value> {
    let track = seq
        .tracks
        .get(track_id)
        .ok_or_else(|| fail(ErrorCode::NotFound, format!("track {track_id} not found")))?;
    if track.kind != TrackKind::Caption {
        return Err(fail(
            ErrorCode::TrackKind,
            format!("track {track_id} is not a caption track"),
        ));
    }
    let cues: Vec<Value> = caption_clips(seq, track_id)
        .into_iter()
        .map(|(id, c)| {
            let (text, style_id) = match &c.source {
                ClipSource::Text { text, style_id } => (text.clone(), style_id.clone()),
                _ => (String::new(), String::new()),
            };
            json!({
                "clipId": id,
                "text": text,
                "start": c.start,
                "end": c.start + c.length,
                "enabled": c.enabled,
                "styleId": style_id,
            })
        })
        .collect();
    Ok(json!({
        "trackId": track_id,
        "name": track.name,
        "kind": "caption",
        "locked": track.locked,
        "enabled": track.enabled,
        "language": track_language(track),
        "label": track_label(track),
        "cues": cues,
    }))
}

fn ops_value(ops: Vec<Operation>) -> OvpResult<Value> {
    Ok(
        json!({ "operations": serde_json::to_value(&ops).map_err(|e| fail(
        ErrorCode::SchemaInvalid,
        format!("cannot encode operations: {e}")
    ))? }),
    )
}

fn req_str<'a>(req: &'a Value, key: &str, required: bool) -> OvpResult<Option<&'a str>> {
    match req.get(key) {
        None => {
            if required {
                Err(fail(
                    ErrorCode::SchemaInvalid,
                    format!("missing required field {key}"),
                ))
            } else {
                Ok(None)
            }
        }
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(fail(
            ErrorCode::SchemaInvalid,
            format!("field {key} must be a string"),
        )),
    }
}

fn req_frame(req: &Value, key: &str, required: bool) -> OvpResult<Option<i64>> {
    match req.get(key) {
        None => {
            if required {
                Err(fail(
                    ErrorCode::SchemaInvalid,
                    format!("missing required field {key}"),
                ))
            } else {
                Ok(None)
            }
        }
        Some(Value::Number(n)) => n
            .as_i64()
            .ok_or_else(|| {
                fail(
                    ErrorCode::SchemaInvalid,
                    format!("field {key} must be an integer frame"),
                )
            })
            .map(Some),
        Some(_) => Err(fail(
            ErrorCode::SchemaInvalid,
            format!("field {key} must be an integer frame"),
        )),
    }
}

#[allow(clippy::too_many_lines)]
fn import_captions(project: &Project, seq_id: &str, req: &Value) -> OvpResult<Value> {
    let seq = main_sequence(project)?;
    let text = req_str(req, "text", true)?.unwrap_or("");
    let language = req_str(req, "language", false)?.map(str::to_string);
    let label = req_str(req, "label", false)?.map(str::to_string);
    let enabled = req.get("enabled").map_or(Ok(true), |v| {
        v.as_bool()
            .ok_or_else(|| fail(ErrorCode::SchemaInvalid, "field enabled must be a boolean"))
    })?;
    let track_id_opt = req_str(req, "trackId", false)?.map(str::to_string);
    let style_id_opt = req_str(req, "styleId", false)?.map(str::to_string);

    let (cues, skipped_empty) = parse_captions(text)?;
    let (fps_n, fps_d) = fps_parts(seq)?;
    // Quantize each cue from its own timestamps so later cues never drift
    // when an earlier cue is clamped or skipped.
    let mut frames: Vec<(i64, i64)> = Vec::with_capacity(cues.len());
    for cue in &cues {
        let start = ms_to_frames(cue.start_ms, fps_n, fps_d)?;
        let mut end = ms_to_frames(cue.end_ms, fps_n, fps_d)?;
        if end <= start {
            end = start + 1;
        }
        frames.push((start, end));
    }
    // Genuine overlaps (in milliseconds) are still rejected; adjacency is legal.
    let mut order: Vec<usize> = (0..cues.len()).collect();
    order.sort_by_key(|&i| (cues[i].start_ms, cues[i].end_ms));
    for pair in order.windows(2) {
        if cues[pair[1]].start_ms < cues[pair[0]].end_ms {
            return Err(fail(ErrorCode::Overlap, "imported captions overlap"));
        }
    }
    // A minimum-duration bump can push a tiny legal cue into the next cue's
    // quantized start. Clamp it back to stay adjacent; a cue left with no
    // frame is unavoidably unrepresentable, so skip it and report the count.
    let mut skipped_quantized = 0usize;
    let mut keep = vec![true; cues.len()];
    for pair in order.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if frames[a].1 > frames[b].0 {
            frames[a].1 = frames[b].0;
        }
        if frames[a].1 <= frames[a].0 {
            keep[a] = false;
            skipped_quantized += 1;
        }
    }
    let mut cues: Vec<Cue> = cues;
    let mut live_cues = Vec::with_capacity(cues.len());
    let mut live_frames = Vec::with_capacity(frames.len());
    for (i, (cue, fr)) in cues.drain(..).zip(frames).enumerate() {
        if keep[i] {
            live_cues.push(cue);
            live_frames.push(fr);
        }
    }
    let (cues, frames) = (live_cues, live_frames);

    let mut ops: Vec<Operation> = Vec::new();
    let mut taken: BTreeMap<String, ()> = project
        .sequences
        .values()
        .flat_map(|s| s.clips.keys().chain(s.tracks.keys()))
        .map(|k| (k.clone(), ()))
        .collect();

    let track_id = match track_id_opt {
        Some(t) => {
            let track = seq
                .tracks
                .get(&t)
                .ok_or_else(|| fail(ErrorCode::NotFound, format!("track {t} not found")))?;
            if track.kind != TrackKind::Caption {
                return Err(fail(
                    ErrorCode::TrackKind,
                    format!("track {t} is not a caption track"),
                ));
            }
            if track.locked {
                return Err(fail(ErrorCode::TrackLocked, format!("track {t} is locked")));
            }
            // New cues must not overlap existing clips on the lane.
            let lane = caption_clips(seq, &t);
            for (start, end) in &frames {
                for (_, c) in &lane {
                    if *start < c.start + c.length && c.start < *end {
                        return Err(fail(
                            ErrorCode::Overlap,
                            format!("imported caption overlaps clip {}", c.name),
                        ));
                    }
                }
            }
            t
        }
        None => {
            let id = fresh_id("captions", &mut taken);
            let name = label
                .clone()
                .or(language.clone())
                .unwrap_or_else(|| "Captions".into());
            let mut meta: BTreeMap<String, Value> = BTreeMap::new();
            if let Some(l) = &language {
                meta.insert("language".into(), Value::String(l.clone()));
            }
            if let Some(l) = &label {
                meta.insert("label".into(), Value::String(l.clone()));
            }
            ops.push(Operation::TrackAdd {
                sequence_id: seq_id.into(),
                track_id: id.clone(),
                track: Track {
                    name,
                    kind: TrackKind::Caption,
                    locked: false,
                    enabled,
                    mix: None,
                    extensions: if meta.is_empty() {
                        None
                    } else {
                        Some(BTreeMap::from([(EXT_KEY.to_string(), meta)]))
                    },
                },
                index: seq.track_order.len() as i64,
            });
            id
        }
    };

    let style_id = match style_id_opt {
        Some(s) => {
            if !project.styles.contains_key(&s) {
                return Err(fail(ErrorCode::NotFound, format!("style {s} not found")));
            }
            s
        }
        // Always default to a dedicated caption style. Reusing an arbitrary
        // first project style would restyle captions as titles, so an
        // existing `captionsStyle` is reused and otherwise one is created.
        None => {
            if project.styles.contains_key(DEFAULT_STYLE_ID) {
                DEFAULT_STYLE_ID.into()
            } else {
                ops.push(Operation::StylePut {
                    style_id: DEFAULT_STYLE_ID.into(),
                    style: default_style(),
                });
                taken.insert(DEFAULT_STYLE_ID.into(), ());
                DEFAULT_STYLE_ID.into()
            }
        }
    };

    let batch = ops.len() + cues.len() > 1000;
    let mut pending = Vec::new();
    for (cue, (start, end)) in cues.into_iter().zip(frames) {
        let cue = ovp_format::CaptionCue {
            clip_id: fresh_id("cap", &mut taken),
            start,
            length: end - start,
            text: cue.text,
        };
        if batch {
            pending.push(cue);
            if pending.len() == 500 {
                ops.push(Operation::CaptionInsert {
                    sequence_id: seq_id.into(),
                    track_id: track_id.clone(),
                    style_id: style_id.clone(),
                    cues: std::mem::take(&mut pending),
                });
            }
        } else {
            ops.push(Operation::ClipInsert {
                sequence_id: seq_id.into(),
                clip: cue_clip(&track_id, &style_id, &cue),
                clip_id: cue.clip_id,
                mode: EditMode::Place,
            });
        }
    }
    if !pending.is_empty() {
        ops.push(Operation::CaptionInsert {
            sequence_id: seq_id.into(),
            track_id,
            style_id,
            cues: pending,
        });
    }
    let mut out = ops_value(ops)?;
    out["skippedEmptyCues"] = json!(skipped_empty);
    out["skippedQuantizedCues"] = json!(skipped_quantized);
    Ok(out)
}

pub(crate) fn cue_clip(track_id: &str, style_id: &str, cue: &ovp_format::CaptionCue) -> Clip {
    Clip {
        name: cue
            .text
            .lines()
            .next()
            .filter(|l| !l.is_empty())
            .unwrap_or(&cue.clip_id)
            .chars()
            .take(128)
            .collect(),
        track_id: track_id.into(),
        source: ClipSource::Text {
            text: cue.text.clone(),
            style_id: style_id.into(),
        },
        start: cue.start,
        length: cue.length,
        source_in: ovp_time::WireRational::from_reduced(0, 1),
        speed: ovp_time::WireRational::from_reduced(1, 1),
        enabled: true,
        effects: BTreeMap::new(),
        effect_order: Vec::new(),
        link_group: None,
        extensions: None,
        fades: None,
    }
}

/// Apply one look to the complete lane, using each cue's own word timing.
pub(crate) fn apply_style(
    seq: &mut Sequence,
    track: &str,
    mode: &str,
    accent: &str,
) -> OvpResult<()> {
    if !matches!(mode, "classic" | "center" | "lower" | "highlight")
        || !ovp_format::is_valid_rgba_hex(accent)
    {
        return Err(fail(
            ErrorCode::InvalidInput,
            "Choose a caption style and RGBA accent",
        ));
    }
    for c in seq.clips.values_mut().filter(|c| c.track_id == track) {
        let ClipSource::Text { text, .. } = &c.source else {
            continue;
        };
        let existing = c
            .effects
            .iter()
            .find(|(_, f)| f.effect_type == "motion.type")
            .map(|(k, _)| k.clone());
        if mode == "classic" {
            if let Some(id) = existing {
                c.effects.remove(&id);
                c.effect_order.retain(|eid| *eid != id);
            }
            continue;
        }
        let mut params = json!({"mode":"plain","y":if mode=="center"{0.5}else{0.8},"maxWidth":0.8});
        let count = text.split_whitespace().count() as i64;
        if mode == "highlight" && (1..=4096.min(c.length)).contains(&count) {
            let boundary = |i: i64| ((i as i128 * c.length as i128) / count as i128) as i64;
            params["mode"] = json!("karaoke");
            params["accent"] = json!(accent);
            params["words"] = json!((0..count)
                .map(|i| [boundary(i), boundary(i + 1)])
                .collect::<Vec<_>>());
        }
        let id = existing.unwrap_or_else(|| {
            let new = (1..)
                .map(|n| format!("caption_{n}"))
                .find(|k| !c.effects.contains_key(k))
                .unwrap();
            c.effect_order.push(new.clone());
            new
        });
        c.effects
            .insert(id, crate::motion::effect("motion.type", params)?);
    }
    Ok(())
}

fn list_captions(project: &Project, req: &Value) -> OvpResult<Value> {
    let seq = main_sequence(project)?;
    if let Some(t) = req_str(req, "trackId", false)? {
        return Ok(json!({ "tracks": [caption_track_info(seq, t)?] }));
    }
    let mut tracks = Vec::new();
    for id in &seq.track_order {
        if seq
            .tracks
            .get(id)
            .is_some_and(|t| t.kind == TrackKind::Caption)
        {
            tracks.push(caption_track_info(seq, id)?);
        }
    }
    // Caption tracks missing from track_order still count.
    for id in seq.tracks.keys() {
        if seq
            .tracks
            .get(id)
            .is_some_and(|t| t.kind == TrackKind::Caption)
            && !seq.track_order.contains(id)
        {
            tracks.push(caption_track_info(seq, id)?);
        }
    }
    Ok(json!({ "tracks": tracks }))
}

fn find_clip<'a>(seq: &'a Sequence, clip_id: &str, track_opt: Option<&str>) -> OvpResult<&'a Clip> {
    let clip = seq
        .clips
        .get(clip_id)
        .ok_or_else(|| fail(ErrorCode::NotFound, format!("clip {clip_id} not found")))?;
    if let Some(t) = track_opt {
        if clip.track_id != t {
            return Err(fail(
                ErrorCode::NotFound,
                format!("clip {clip_id} is not on track {t}"),
            ));
        }
    }
    Ok(clip)
}

fn ensure_caption_unlocked(seq: &Sequence, clip: &Clip) -> OvpResult<()> {
    let track = seq.tracks.get(&clip.track_id).ok_or_else(|| {
        fail(
            ErrorCode::NotFound,
            format!("track {} not found", clip.track_id),
        )
    })?;
    if track.kind != TrackKind::Caption {
        return Err(fail(
            ErrorCode::TrackKind,
            "Select a clip on a caption track",
        ));
    }
    if track.locked {
        return Err(fail(
            ErrorCode::TrackLocked,
            format!("track {} is locked", clip.track_id),
        ));
    }
    Ok(())
}

fn clip_text(clip: &Clip) -> OvpResult<(&str, &str)> {
    match &clip.source {
        ClipSource::Text { text, style_id } => Ok((text.as_str(), style_id.as_str())),
        _ => Err(fail(ErrorCode::InvalidInput, "clip is not a text caption")),
    }
}

fn edit_caption(project: &Project, seq_id: &str, req: &Value) -> OvpResult<Value> {
    let seq = main_sequence(project)?;
    let clip_id = req_str(req, "clipId", true)?.unwrap_or("");
    let track_opt = req_str(req, "trackId", false)?;
    let clip = find_clip(seq, clip_id, track_opt)?.clone();
    ensure_caption_unlocked(seq, &clip)?;
    let (old_text, style_id) = clip_text(&clip).map(|(t, s)| (t.to_string(), s.to_string()))?;

    let new_text = req_str(req, "text", false)?.map(str::to_string);
    let new_start = req_frame(req, "start", false)?;
    let new_end = req_frame(req, "end", false)?;
    if new_text.is_none() && new_start.is_none() && new_end.is_none() {
        return Err(fail(
            ErrorCode::SchemaInvalid,
            "editCaption needs text, start or end",
        ));
    }

    let mut ops: Vec<Operation> = Vec::new();
    if let Some(t) = &new_text {
        if t.is_empty() || t.chars().count() > MAX_TEXT_CHARS {
            return Err(fail(ErrorCode::SchemaInvalid, "invalid caption text"));
        }
        if *t != old_text {
            ops.push(Operation::ClipReplace {
                sequence_id: seq_id.into(),
                clip_id: clip_id.into(),
                source: ClipSource::Text {
                    text: t.clone(),
                    style_id: style_id.clone(),
                },
                source_in: clip.source_in,
            });
        }
    }

    let start = new_start.unwrap_or(clip.start);
    let end = new_end.unwrap_or(clip.start + clip.length);
    if start < 0 || end <= start || end > MAX_SAFE_INT {
        return Err(fail(
            ErrorCode::InvalidInput,
            "caption start must be >= 0 and end must be after start",
        ));
    }
    // New range must not overlap lane neighbours.
    for (other_id, c) in caption_clips(seq, &clip.track_id) {
        if other_id.as_str() != clip_id && start < c.start + c.length && c.start < end {
            return Err(fail(
                ErrorCode::Overlap,
                format!("edited caption overlaps clip {other_id}"),
            ));
        }
    }
    let old_end = clip.start + clip.length;
    let start_changed = new_start.is_some_and(|s| s != clip.start);
    // A head trim to (or beyond) the old end leaves an empty clip in the
    // reducer, so relocate with ClipMove, which preserves contents at any
    // distance, and resize the tail afterwards.
    if start_changed {
        ops.push(Operation::ClipMove {
            sequence_id: seq_id.into(),
            clip_id: clip_id.into(),
            track_id: clip.track_id.clone(),
            start,
        });
    }
    let end_after_move = if start_changed {
        start + clip.length
    } else {
        old_end
    };
    if end != end_after_move {
        ops.push(Operation::ClipTrim {
            sequence_id: seq_id.into(),
            clip_id: clip_id.into(),
            edge: EditEdge::Tail,
            to: Some(end),
            delta: None,
            mode: EditMode::Place,
        });
    }
    if ops.is_empty() {
        return Err(fail(ErrorCode::InvalidInput, "editCaption changes nothing"));
    }
    ops_value(ops)
}

fn split_caption(project: &Project, seq_id: &str, req: &Value) -> OvpResult<Value> {
    let seq = main_sequence(project)?;
    let clip_id = req_str(req, "clipId", true)?.unwrap_or("");
    let track_opt = req_str(req, "trackId", false)?;
    let at = req_frame(req, "at", true)?.unwrap_or(0);
    let clip = find_clip(seq, clip_id, track_opt)?.clone();
    ensure_caption_unlocked(seq, &clip)?;
    clip_text(&clip)?;
    if at <= clip.start || at >= clip.start + clip.length {
        return Err(fail(
            ErrorCode::InvalidInput,
            "split point must be inside the caption",
        ));
    }
    let mut taken: BTreeMap<String, ()> = seq.clips.keys().map(|k| (k.clone(), ())).collect();
    let right_id = fresh_id("cap", &mut taken);
    ops_value(vec![Operation::ClipSplit {
        sequence_id: seq_id.into(),
        clip_id: clip_id.into(),
        at,
        right_id,
    }])
}

fn merge_caption(project: &Project, seq_id: &str, req: &Value) -> OvpResult<Value> {
    let seq = main_sequence(project)?;
    let clip_id = req_str(req, "clipId", true)?.unwrap_or("");
    let track_opt = req_str(req, "trackId", false)?;
    let clip = find_clip(seq, clip_id, track_opt)?.clone();
    ensure_caption_unlocked(seq, &clip)?;
    let (left_text, style_id) = clip_text(&clip).map(|(t, s)| (t.to_string(), s.to_string()))?;
    let left_end = clip.start + clip.length;

    let lane = caption_clips(seq, &clip.track_id);
    let next = lane
        .iter()
        .filter(|(_, c)| c.start > clip.start)
        .min_by_key(|(_, c)| c.start)
        .ok_or_else(|| fail(ErrorCode::NotFound, "no next caption to merge"))?;
    if next.1.start != left_end {
        return Err(fail(
            ErrorCode::InvalidInput,
            "next caption is not adjacent",
        ));
    }
    ensure_caption_unlocked(seq, next.1)?;
    let (right_text, _) = clip_text(next.1)?;
    let merged = format!("{left_text}\n{right_text}");
    if merged.chars().count() > MAX_TEXT_CHARS {
        return Err(fail(
            ErrorCode::SchemaInvalid,
            "merged caption text exceeds 16384 characters",
        ));
    }
    let next_id = next.0.clone();
    let next_end = next.1.start + next.1.length;
    ops_value(vec![
        Operation::ClipReplace {
            sequence_id: seq_id.into(),
            clip_id: clip_id.into(),
            source: ClipSource::Text {
                text: merged,
                style_id,
            },
            source_in: clip.source_in,
        },
        Operation::ClipTrim {
            sequence_id: seq_id.into(),
            clip_id: clip_id.into(),
            edge: EditEdge::Tail,
            to: Some(next_end),
            delta: None,
            mode: EditMode::Place,
        },
        Operation::ClipRemove {
            sequence_id: seq_id.into(),
            clip_id: next_id,
            mode: RemoveMode::Lift,
        },
    ])
}

/// Cue text must not carry blank lines: SRT/VTT use a blank line as the
/// cue separator, so an exported blank line would split the cue (or fail)
/// on reimport. Drop blank (empty or whitespace-only) lines; single line
/// breaks are preserved and the result reimports to itself.
fn sanitize_export_text(text: &str) -> String {
    // Preserve literal text when it resembles markup on a second import.
    // Ordinary ampersands stay readable in the sidecar.
    let mut out = String::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        if !out.is_empty() {
            out.push('\n');
        }
        for (i, c) in line.char_indices() {
            match c {
                '<' => out.push_str("&lt;"),
                '>' if line[..i].ends_with("--") => out.push_str("&gt;"),
                '&' if entity(&line[i + 1..]).is_some() => out.push_str("&amp;"),
                _ => out.push(c),
            }
        }
    }
    out
}

fn export_captions(project: &Project, req: &Value) -> OvpResult<Value> {
    let seq = main_sequence(project)?;
    let track_id = req_str(req, "trackId", true)?.unwrap_or("");
    let format = req_str(req, "format", true)?.unwrap_or("");
    let vtt = match format {
        "vtt" => true,
        "srt" => false,
        _ => {
            return Err(fail(
                ErrorCode::InvalidInput,
                "format must be \"srt\" or \"vtt\"",
            ))
        }
    };
    let track = seq
        .tracks
        .get(track_id)
        .ok_or_else(|| fail(ErrorCode::NotFound, format!("track {track_id} not found")))?;
    if track.kind != TrackKind::Caption {
        return Err(fail(
            ErrorCode::TrackKind,
            format!("track {track_id} is not a caption track"),
        ));
    }
    let (fps_n, fps_d) = fps_parts(seq)?;
    let mut out = String::new();
    if vtt {
        out.push_str("WEBVTT\n");
    }
    for (i, (_, clip)) in caption_clips(seq, track_id).into_iter().enumerate() {
        let (raw_text, _) = clip_text(clip)?;
        let text = sanitize_export_text(raw_text);
        let start = format_timestamp(frames_to_ms(clip.start, fps_n, fps_d), vtt);
        let end = format_timestamp(frames_to_ms(clip.start + clip.length, fps_n, fps_d), vtt);
        if vtt {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&format!("\n{start} --> {end}\n{text}\n"));
        } else {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&format!("{}\n{start} --> {end}\n{text}\n", i + 1));
        }
    }
    Ok(json!({ "text": out }))
}

/// Compile one subtitle action against the project's `mainSequenceId`.
///
/// Mutating actions (`importCaptions`, `editCaption`, `splitCaption`,
/// `mergeCaption`) return `{"operations": [...]}` with V5 operation JSON for
/// the caller to submit (`importCaptions` also reports `skippedEmptyCues`,
/// the number of empty cues skipped while valid neighbors were kept, and
/// `skippedQuantizedCues`, the number of tiny cues skipped because frame
/// quantization left them with no frame without overlapping the next cue);
/// `captions` returns `{"tracks": [...]}` and `exportCaptions` returns
/// `{"text": ...}`.
pub fn compile(project: &Project, request: &Value) -> OvpResult<Value> {
    let action = request
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| fail(ErrorCode::SchemaInvalid, "missing action"))?;
    let seq_id = project.main_sequence_id.clone();
    match action {
        "importCaptions" => import_captions(project, &seq_id, request),
        "captions" => list_captions(project, request),
        "editCaption" => edit_caption(project, &seq_id, request),
        "splitCaption" => split_caption(project, &seq_id, request),
        "mergeCaption" => merge_caption(project, &seq_id, request),
        "exportCaptions" => export_captions(project, request),
        _ => Err(fail(
            ErrorCode::InvalidInput,
            format!("unknown subtitle action {action}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reducer::ProjectReducer;
    use ovp_format::{BlendSpace, ColorConfig, SdrView, Transaction, SCHEMA_VERSION};

    fn wire(n: i64, d: i64) -> ovp_time::WireRational {
        ovp_time::WireRational::from_reduced(n, d)
    }

    fn project(fps: (i64, i64)) -> Project {
        Project {
            format: "ovp".into(),
            schema_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            revision: 0,
            name: "subs".into(),
            blend_space: BlendSpace::Linear,
            audio_rate: 48000,
            color: ColorConfig::Sdr {
                working: "linear-rec709".into(),
                view: SdrView::Rec709Bt1886,
            },
            main_sequence_id: "main".into(),
            assets: BTreeMap::new(),
            sequences: BTreeMap::from([(
                "main".into(),
                Sequence {
                    name: "Main".into(),
                    fps: wire(fps.0, fps.1),
                    width: 1920,
                    height: 1080,
                    track_order: vec!["v1".into()],
                    tracks: BTreeMap::from([(
                        "v1".into(),
                        Track {
                            name: "Picture".into(),
                            kind: TrackKind::Video,
                            locked: false,
                            enabled: true,
                            mix: None,
                            extensions: None,
                        },
                    )]),
                    clips: BTreeMap::new(),
                    markers: BTreeMap::new(),
                    transitions: BTreeMap::new(),
                    extensions: None,
                },
            )]),
            styles: BTreeMap::new(),
            required_features: Vec::new(),
            extensions: None,
        }
    }

    fn submit(project: &Project, ops: &[Operation], rev: i64) -> Project {
        let tx = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "main".into(),
            base_revision: rev,
            transaction_id: format!("t{rev}"),
            description: "subs".into(),
            operations: ops.to_vec(),
        };
        let mut reducer = ProjectReducer::new(project.clone(), "main").unwrap();
        reducer.submit(&tx, "human", false, None).unwrap();
        reducer.project
    }

    fn ops_of(v: &Value) -> Vec<Operation> {
        serde_json::from_value(v["operations"].clone()).unwrap()
    }

    const SRT: &str = "1\n00:00:01,000 --> 00:00:03,500\nHello\nworld\n\n2\n00:00:04,000 --> 00:00:06,000\nSecond cue\n";

    #[test]
    fn import_export_round_trip_through_reducer() {
        let p = project((25, 1));
        let out = compile(
            &p,
            &json!({"action": "importCaptions", "text": SRT, "language": "en"}),
        )
        .unwrap();
        let ops = ops_of(&out);
        assert!(ops.iter().any(|o| matches!(o, Operation::TrackAdd { .. })));
        assert!(ops.iter().any(|o| matches!(o, Operation::StylePut { .. })));
        let p2 = submit(&p, &ops, 0);
        let seq = &p2.sequences["main"];
        let track_id = seq
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        // Text and line breaks preserved; 1s @25fps = frame 25.
        let mut lane = caption_clips(seq, &track_id);
        lane.sort_by_key(|(_, c)| c.start);
        assert_eq!(lane.len(), 2);
        assert_eq!(lane[0].1.start, 25);
        // 3.5s @25fps = frame 87.5, rounded half up to 88.
        assert_eq!(lane[0].1.length, 63);
        assert!(
            matches!(&lane[0].1.source, ClipSource::Text { text, .. } if text == "Hello\nworld")
        );

        let listed = compile(&p2, &json!({"action": "captions"})).unwrap();
        assert_eq!(listed["tracks"][0]["cues"].as_array().unwrap().len(), 2);
        assert_eq!(listed["tracks"][0]["language"], "en");

        let exported = compile(
            &p2,
            &json!({"action": "exportCaptions", "trackId": track_id, "format": "srt"}),
        )
        .unwrap();
        let text = exported["text"].as_str().unwrap();
        assert!(text.contains("00:00:01,000 --> 00:00:03,520"));
        assert!(text.contains("Hello\nworld"));
    }

    #[test]
    fn fractional_fps_and_vtt() {
        let p = project((30000, 1001));
        let vtt = "WEBVTT\n\n00:01.000 --> 00:03.000\nHi\n";
        let out = compile(&p, &json!({"action": "importCaptions", "text": vtt})).unwrap();
        let p2 = submit(&p, &ops_of(&out), 0);
        let seq = &p2.sequences["main"];
        let track_id = seq
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let lane = caption_clips(seq, &track_id);
        assert_eq!(lane.len(), 1);
        // 1s at 30000/1001fps rounds to frame 30.
        assert_eq!(lane[0].1.start, 30);
        let exported = compile(
            &p2,
            &json!({"action": "exportCaptions", "trackId": track_id, "format": "vtt"}),
        )
        .unwrap();
        assert!(exported["text"].as_str().unwrap().starts_with("WEBVTT"));
    }

    #[test]
    fn edit_split_merge_through_reducer() {
        let p = project((25, 1));
        let out = compile(&p, &json!({"action": "importCaptions", "text": SRT})).unwrap();
        let mut p2 = submit(&p, &ops_of(&out), 0);
        let track_id = p2.sequences["main"]
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let first = caption_clips(&p2.sequences["main"], &track_id)[0].0.clone();

        // Edit text + retime.
        let edit = compile(
            &p2,
            &json!({"action": "editCaption", "clipId": first, "text": "Edited", "start": 25, "end": 100}),
        )
        .unwrap();
        p2 = submit(&p2, &ops_of(&edit), 1);
        let clip = &p2.sequences["main"].clips[&first];
        assert!(matches!(&clip.source, ClipSource::Text { text, .. } if text == "Edited"));
        assert_eq!((clip.start, clip.length), (25, 75));

        // Split interior, then merge back.
        let split = compile(
            &p2,
            &json!({"action": "splitCaption", "clipId": first, "at": 50}),
        )
        .unwrap();
        let right = match &ops_of(&split)[0] {
            Operation::ClipSplit { right_id, .. } => right_id.clone(),
            _ => panic!("expected split"),
        };
        p2 = submit(&p2, &ops_of(&split), 2);
        assert_eq!(p2.sequences["main"].clips[&right].start, 50);
        let merge = compile(&p2, &json!({"action": "mergeCaption", "clipId": first})).unwrap();
        p2 = submit(&p2, &ops_of(&merge), 3);
        assert!(!p2.sequences["main"].clips.contains_key(&right));
        let clip = &p2.sequences["main"].clips[&first];
        assert_eq!(clip.start + clip.length, 100);
        assert!(matches!(&clip.source, ClipSource::Text { text, .. } if text == "Edited\nEdited"));

        // Invalid timings fail clearly.
        assert!(compile(
            &p2,
            &json!({"action": "editCaption", "clipId": first, "start": 90, "end": 80})
        )
        .is_err());
        assert!(compile(
            &p2,
            &json!({"action": "splitCaption", "clipId": first, "at": 25})
        )
        .is_err());
        // Open a gap so the next caption is no longer adjacent.
        let gap = compile(
            &p2,
            &json!({"action": "editCaption", "clipId": first, "end": 90}),
        )
        .unwrap();
        p2 = submit(&p2, &ops_of(&gap), 4);
        assert_eq!(p2.sequences["main"].clips[&first].length, 65);
        assert!(compile(&p2, &json!({"action": "mergeCaption", "clipId": first})).is_err());
    }

    #[test]
    fn locked_tracks_reject_mutations() {
        let mut p = project((25, 1));
        let out = compile(&p, &json!({"action": "importCaptions", "text": SRT})).unwrap();
        let mut p2 = submit(&p, &ops_of(&out), 0);
        let track_id = p2.sequences["main"]
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        p2.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut(&track_id)
            .unwrap()
            .locked = true;
        p = p2;
        let first = caption_clips(&p.sequences["main"], &track_id)[0].0.clone();
        assert_eq!(
            compile(
                &p,
                &json!({"action": "importCaptions", "text": SRT, "trackId": track_id})
            )
            .unwrap_err()
            .code,
            ErrorCode::TrackLocked
        );
        assert_eq!(
            compile(
                &p,
                &json!({"action": "editCaption", "clipId": first, "text": "x"})
            )
            .unwrap_err()
            .code,
            ErrorCode::TrackLocked
        );
        assert_eq!(
            compile(
                &p,
                &json!({"action": "splitCaption", "clipId": first, "at": 30})
            )
            .unwrap_err()
            .code,
            ErrorCode::TrackLocked
        );
    }

    #[test]
    fn empty_cues_skipped_neighbors_kept_malformed_still_errors() {
        let p = project((25, 1));
        let srt = "1\n00:00:01,000 --> 00:00:02,000\nFirst\n\n2\n00:00:03,000 --> 00:00:04,000\n\n\n3\n00:00:05,000 --> 00:00:06,000\nThird\n";
        let out = compile(&p, &json!({"action": "importCaptions", "text": srt})).unwrap();
        assert_eq!(out["skippedEmptyCues"], 1);
        let p2 = submit(&p, &ops_of(&out), 0);
        let seq = &p2.sequences["main"];
        let track_id = seq
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let mut lane = caption_clips(seq, &track_id);
        lane.sort_by_key(|(_, c)| c.start);
        assert_eq!(lane.len(), 2);
        assert!(matches!(&lane[0].1.source, ClipSource::Text { text, .. } if text == "First"));
        assert!(matches!(&lane[1].1.source, ClipSource::Text { text, .. } if text == "Third"));

        // A malformed timing line still fails the whole import.
        let bad = "1\n00:00:01,000 --> 00:00:02,000\nFirst\n\n2\nbad --> 00:00:04,000\nOops\n\n3\n00:00:05,000 --> 00:00:06,000\nThird\n";
        assert!(compile(&p, &json!({"action": "importCaptions", "text": bad})).is_err());

        // An import of only empty cues reports how many were skipped.
        let all_empty = "1\n00:00:01,000 --> 00:00:02,000\n\n";
        let err = compile(&p, &json!({"action": "importCaptions", "text": all_empty})).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput);
        assert!(err.to_string().contains("skipped 1 empty"));
    }

    #[test]
    fn default_style_is_dedicated_caption_style_explicit_honored() {
        let mut p = project((25, 1));
        p.styles.insert(
            "titleStyle".into(),
            TextStyle {
                family: "Serif".into(),
                font_hash: "1".repeat(64),
                size_px: 96.0,
                rgba: "#ff0000ff".into(),
                align: TextAlign::Left,
            },
        );
        // No style requested: a dedicated caption style is created, the
        // pre-existing title style is not reused.
        let out = compile(&p, &json!({"action": "importCaptions", "text": SRT})).unwrap();
        let ops = ops_of(&out);
        assert!(ops.iter().any(
            |o| matches!(o, Operation::StylePut { style_id, .. } if style_id == DEFAULT_STYLE_ID)
        ));
        assert!(ops.iter().all(|o| match o {
            Operation::ClipInsert { clip, .. } => match &clip.source {
                ClipSource::Text { style_id, .. } => style_id == DEFAULT_STYLE_ID,
                _ => false,
            },
            _ => true,
        }));
        let p2 = submit(&p, &ops, 0);
        assert!(p2.styles.contains_key(DEFAULT_STYLE_ID));

        // An explicit style is honored as-is.
        let out = compile(
            &p,
            &json!({"action": "importCaptions", "text": SRT, "styleId": "titleStyle"}),
        )
        .unwrap();
        let ops = ops_of(&out);
        assert!(!ops.iter().any(|o| matches!(o, Operation::StylePut { .. })));
        assert!(ops.iter().all(|o| match o {
            Operation::ClipInsert { clip, .. } => match &clip.source {
                ClipSource::Text { style_id, .. } => style_id == "titleStyle",
                _ => false,
            },
            _ => true,
        }));
    }

    #[test]
    fn edit_caption_moves_to_and_beyond_old_end() {
        let p = project((25, 1));
        let one = "1\n00:00:01,000 --> 00:00:02,000\nHello\n";
        let out = compile(&p, &json!({"action": "importCaptions", "text": one})).unwrap();
        let mut p2 = submit(&p, &ops_of(&out), 0);
        let track_id = p2.sequences["main"]
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let clip_id = caption_clips(&p2.sequences["main"], &track_id)[0].0.clone();
        assert_eq!(
            p2.sequences["main"].clips[&clip_id].start
                + p2.sequences["main"].clips[&clip_id].length,
            50
        );

        // Move the start exactly onto the old end with a new duration.
        let edit = compile(
            &p2,
            &json!({"action": "editCaption", "clipId": clip_id, "start": 50, "end": 100}),
        )
        .unwrap();
        let ops = ops_of(&edit);
        assert!(matches!(ops[0], Operation::ClipMove { start: 50, .. }));
        p2 = submit(&p2, &ops, 1);
        let clip = &p2.sequences["main"].clips[&clip_id];
        assert_eq!((clip.start, clip.length), (50, 50));
        assert!(matches!(&clip.source, ClipSource::Text { text, .. } if text == "Hello"));

        // Move beyond the old end with a resized duration.
        let edit = compile(
            &p2,
            &json!({"action": "editCaption", "clipId": clip_id, "start": 150, "end": 230}),
        )
        .unwrap();
        p2 = submit(&p2, &ops_of(&edit), 2);
        let clip = &p2.sequences["main"].clips[&clip_id];
        assert_eq!((clip.start, clip.length), (150, 80));
        assert!(matches!(&clip.source, ClipSource::Text { text, .. } if text == "Hello"));

        // A start-only move keeps the requested end via a tail resize.
        let edit = compile(
            &p2,
            &json!({"action": "editCaption", "clipId": clip_id, "start": 160}),
        )
        .unwrap();
        p2 = submit(&p2, &ops_of(&edit), 3);
        let clip = &p2.sequences["main"].clips[&clip_id];
        assert_eq!((clip.start, clip.length), (160, 70));
        assert!(matches!(&clip.source, ClipSource::Text { text, .. } if text == "Hello"));
    }

    #[test]
    fn tiny_cues_clamp_adjacent_without_drift_and_reject_genuine_overlap() {
        // 10ms quantizes to frame 0 at 25fps, so a naive start+1 bump would
        // overlap the next cue. Clamping keeps them adjacent with no drift:
        // 40ms still quantizes to frame 1.
        let p = project((25, 1));
        let srt =
            "1\n00:00:00,000 --> 00:00:00,010\nTiny\n\n2\n00:00:00,040 --> 00:00:02,000\nNext\n";
        let out = compile(&p, &json!({"action": "importCaptions", "text": srt})).unwrap();
        assert_eq!(out["skippedQuantizedCues"], 0);
        let p2 = submit(&p, &ops_of(&out), 0);
        let seq = &p2.sequences["main"];
        let track_id = seq
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let mut lane = caption_clips(seq, &track_id);
        lane.sort_by_key(|(_, c)| c.start);
        assert_eq!(lane.len(), 2);
        assert_eq!((lane[0].1.start, lane[0].1.length), (0, 1));
        assert_eq!((lane[1].1.start, lane[1].1.length), (1, 49));
        assert!(matches!(&lane[0].1.source, ClipSource::Text { text, .. } if text == "Tiny"));
        // Round-trip through export keeps both cues adjacent.
        let exported = compile(
            &p2,
            &json!({"action": "exportCaptions", "trackId": track_id, "format": "srt"}),
        )
        .unwrap();
        let out = compile(
            &project((25, 1)),
            &json!({"action": "importCaptions", "text": exported["text"]}),
        )
        .unwrap();
        assert_eq!(out["skippedQuantizedCues"], 0);

        // Genuine millisecond overlaps are still rejected.
        let bad = "1\n00:00:00,000 --> 00:00:01,000\nA\n\n2\n00:00:00,500 --> 00:00:02,000\nB\n";
        assert_eq!(
            compile(&p, &json!({"action": "importCaptions", "text": bad}))
                .unwrap_err()
                .code,
            ErrorCode::Overlap
        );
    }

    #[test]
    fn unavoidable_quantized_collision_skips_and_reports() {
        // Both cues quantize to frame 0 at 25fps, so the first has no frame
        // left without overlapping the second: skip it and report.
        let p = project((25, 1));
        let srt = "1\n00:00:00,000 --> 00:00:00,010\nA\n\n2\n00:00:00,010 --> 00:00:00,020\nB\n";
        let out = compile(&p, &json!({"action": "importCaptions", "text": srt})).unwrap();
        assert_eq!(out["skippedQuantizedCues"], 1);
        assert_eq!(out["skippedEmptyCues"], 0);
        let p2 = submit(&p, &ops_of(&out), 0);
        let seq = &p2.sequences["main"];
        let track_id = seq
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let lane = caption_clips(seq, &track_id);
        assert_eq!(lane.len(), 1);
        assert!(matches!(&lane[0].1.source, ClipSource::Text { text, .. } if text == "B"));
        assert_eq!((lane[0].1.start, lane[0].1.length), (0, 1));
    }

    #[test]
    fn srt_continuations_stay_with_their_timed_cue() {
        let input = "1\r\n00:00:00,000 --> 00:00:01,000\r\nLine one\r\n\r\n<i>Line two</i>\r\n \t\r\nThird &amp; last\r\n \r\n2\r\n00:00:01,000 --> 00:00:02,000\r\n\r\nAfter a blank\r\n\r\n00:00:02,000 --> 00:00:03,000\r\nEnd";
        let (cues, skipped) = parse_captions(input).unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[0].text, "Line one\nLine two\nThird & last");
        assert_eq!(cues[1].text, "After a blank");
        assert_eq!((cues[1].start_ms, cues[1].end_ms), (1000, 2000));
        assert_eq!(cues[2].text, "End");
        assert!(parse_captions("Orphaned text\n\n1\n00:00:00,000 --> 00:00:01,000\nA").is_err());
        assert!(
            parse_captions("1\n00:00:00,000 --> 00:00:01,000\nA\n\n2\nbad --> nope\nB").is_err()
        );
    }

    #[test]
    fn srt_timing_headers_split_adjacent_cues_without_a_separator() {
        for (body, expected) in [("A", "A"), ("A\n\n<i>Continuation</i>", "A\nContinuation")] {
            let input = format!(
                "1\n00:00:00,000 --> 00:00:01,000\n{body}\n2\n00:00:01,000 --> 00:00:02,000\nB"
            );
            let p = project((24, 1));
            let import = compile(&p, &json!({"action":"importCaptions","text":input})).unwrap();
            let imported = submit(&p, &ops_of(&import), 0);
            let report = compile(&imported, &json!({"action":"captions"})).unwrap();
            let cues = report["tracks"][0]["cues"].as_array().unwrap();
            assert_eq!(cues.len(), 2, "{cues:?}");
            assert_eq!(cues[0]["text"], expected);
            assert_eq!(cues[1]["text"], "B");
            assert_eq!(
                (&cues[0]["end"], &cues[1]["start"]),
                (&json!(24), &json!(24))
            );
            let matches = source_cues(&input, "roll").unwrap();
            assert_eq!(matches["words"][1]["text"], "B");
        }
    }

    #[test]
    fn srt_unindexed_timing_lines_keep_dialogue_and_skip_empty_cues() {
        let input = "00:00:00,000 --> 00:00:01,000\r\nA --> B\r\nMap: east --> west\r\n42\r\nstill talking\r\n  002 \r\n00:00:01,000 --> 00:00:02,000\r\n00:00:02,000 --> 00:00:03,000\r\nC";
        let (cues, skipped) = parse_captions(input).unwrap();
        assert_eq!(skipped, 1);
        assert_eq!(cues.len(), 2);
        assert_eq!(
            cues[0].text,
            "A --> B\nMap: east --> west\n42\nstill talking"
        );
        assert_eq!((cues[1].start_ms, cues[1].text.as_str()), (2000, "C"));
        assert!(parse_captions(
            "1\n00:00:00,000 --> 00:00:01,000\nA\n2\n00:00:01,000 --> broken\nB"
        )
        .is_err());
    }

    #[test]
    fn whitespace_separates_cues_in_both_formats() {
        for text in [
            "1\r\n00:00:00,000 --> 00:00:01,000\r\nA\r\n \t \r\n2\r\n00:00:01,000 --> 00:00:02,000\r\nB",
            "WEBVTT\n \nlabel one\n00:00.000 --> 00:01.000 align:start\nA\n \t\nlabel two\n00:01.000 --> 00:02.000\nB",
        ] {
            let (cues, skipped) = parse_captions(text).unwrap();
            assert_eq!(skipped, 0);
            assert_eq!(cues.len(), 2);
            assert_eq!((&*cues[0].text, &*cues[1].text), ("A","B"));
            assert_eq!((cues[0].end_ms, cues[1].start_ms), (1000,1000));
        }
    }

    #[test]
    fn styled_subtitles_produce_plain_text_in_search_timeline_and_exports() {
        for input in [
            "1\n00:00:00,000 --> 00:00:01,000\n{\\an8}<font color=\"red\"><I>Tea</I> &amp; <b>cake</b></font><br/>2 < 3 &#x1F370;\n\n2\n00:00:01,000 --> 00:00:02,000\n<i></i>",
            "WEBVTT\n\n00:00.000 --> 00:01.000\n<v Pat><c.red><i>Tea</i> &amp; <00:00.500>cake</c></v>\n2 &lt; 3 &#127856;\n\n00:01.000 --> 00:02.000\n<b>&nbsp;</b>",
        ] {
            let plain = "Tea & cake\n2 < 3 🍰";
            assert_eq!(source_cues(input, "roll").unwrap()["words"][0]["text"], plain);
            let p = project((24,1));
            let import = compile(&p, &json!({"action":"importCaptions","text":input})).unwrap();
            assert_eq!(import["skippedEmptyCues"], 1);
            let imported = submit(&p, &ops_of(&import), 0);
            let tracks = compile(&imported, &json!({"action":"captions"})).unwrap();
            let track = &tracks["tracks"][0];
            assert_eq!(track["cues"][0]["text"], plain);
            for format in ["srt","vtt"] {
                let exported = compile(&imported,&json!({"action":"exportCaptions","format":format,"trackId":track["trackId"]})).unwrap();
                let file = exported["text"].as_str().unwrap();
                assert!(file.contains("Tea & cake") && !file.contains("<i>"));
                assert_eq!(parse_captions(file).unwrap().0[0].text, plain);
            }
        }
    }

    #[test]
    fn literal_markup_is_decoded_once_and_survives_reimport() {
        let literal = "<i> &#65; — AT&T --> 5 < 9 > 3";
        assert_eq!(plain_cue(&[&sanitize_export_text(literal)]), literal);
        assert_eq!(
            plain_cue(&["&lt;i&gt; &amp;#65; &mdash; AT&T"]),
            "<i> &#65; — AT&T"
        );
        assert_eq!(
            plain_cue(&["<unknown> &unknown; <3"]),
            "<unknown> &unknown; <3"
        );
        assert!(parse_timestamp("9999999999999999999999999999999999999:00:00.000").is_err());
    }

    #[test]
    fn export_drops_blank_lines_and_round_trips() {
        let p = project((25, 1));
        let one = "1\n00:00:01,000 --> 00:00:02,000\nFirst\n";
        let out = compile(&p, &json!({"action": "importCaptions", "text": one})).unwrap();
        let mut p2 = submit(&p, &ops_of(&out), 0);
        let track_id = p2.sequences["main"]
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let clip_id = caption_clips(&p2.sequences["main"], &track_id)[0].0.clone();

        // Empty blank line inside cue text.
        let edit = compile(
            &p2,
            &json!({"action": "editCaption", "clipId": clip_id, "text": "line1\n\nline2"}),
        )
        .unwrap();
        p2 = submit(&p2, &ops_of(&edit), 1);
        for format in ["srt", "vtt"] {
            let exported = compile(
                &p2,
                &json!({"action": "exportCaptions", "trackId": track_id, "format": format}),
            )
            .unwrap();
            let text = exported["text"].as_str().unwrap();
            assert!(
                text.contains("line1\nline2"),
                "{format} keeps single breaks"
            );
            let re = compile(
                &project((25, 1)),
                &json!({"action": "importCaptions", "text": text}),
            )
            .unwrap();
            let p3 = submit(&project((25, 1)), &ops_of(&re), 0);
            let seq = &p3.sequences["main"];
            let tid = seq
                .tracks
                .iter()
                .find(|(_, t)| t.kind == TrackKind::Caption)
                .map(|(id, _)| id.clone())
                .unwrap();
            let lane = caption_clips(seq, &tid);
            assert_eq!(lane.len(), 1);
            assert!(
                matches!(&lane[0].1.source, ClipSource::Text { text, .. } if text == "line1\nline2")
            );
        }

        // Whitespace-only blank line is dropped the same way.
        let edit = compile(
            &p2,
            &json!({"action": "editCaption", "clipId": clip_id, "text": "a\n   \nb"}),
        )
        .unwrap();
        p2 = submit(&p2, &ops_of(&edit), 2);
        let exported = compile(
            &p2,
            &json!({"action": "exportCaptions", "trackId": track_id, "format": "srt"}),
        )
        .unwrap();
        let text = exported["text"].as_str().unwrap();
        assert!(text.contains("a\nb"));
        let re = compile(
            &project((25, 1)),
            &json!({"action": "importCaptions", "text": text}),
        )
        .unwrap();
        let p3 = submit(&project((25, 1)), &ops_of(&re), 0);
        let seq = &p3.sequences["main"];
        let tid = seq
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let lane = caption_clips(seq, &tid);
        assert_eq!(lane.len(), 1);
        assert!(matches!(&lane[0].1.source, ClipSource::Text { text, .. } if text == "a\nb"));
    }

    #[test]
    fn vtt_with_leading_bom_imports() {
        let p = project((25, 1));
        let vtt = "\u{FEFF}WEBVTT\n\n00:01.000 --> 00:03.000\nHi\n";
        let out = compile(&p, &json!({"action": "importCaptions", "text": vtt})).unwrap();
        assert_eq!(out["skippedEmptyCues"], 0);
        let p2 = submit(&p, &ops_of(&out), 0);
        let seq = &p2.sequences["main"];
        let track_id = seq
            .tracks
            .iter()
            .find(|(_, t)| t.kind == TrackKind::Caption)
            .map(|(id, _)| id.clone())
            .unwrap();
        let lane = caption_clips(seq, &track_id);
        assert_eq!(lane.len(), 1);
        assert!(matches!(&lane[0].1.source, ClipSource::Text { text, .. } if text == "Hi"));
    }
}
