//! Caption exchange bridge: TTML, SCC and MCC through `craft_captions`.
//!
//! `compile` answers the same subtitle actions as
//! `ovp_domain::subtitles::compile`. Actions whose `format` is not one of
//! `ttml`, `scc` or `mcc` are forwarded unchanged, so every existing SRT/VTT
//! behavior is preserved. The three bridged formats convert through SRT:
//! imports parse the foreign text with `craft_captions` into SRT and forward
//! it to the existing importer; exports reuse the existing SRT exporter and
//! rewrite the result with `craft_captions`. Any parser warnings, skipped
//! cues or charset losses are reported in the `formatWarnings` array of an
//! otherwise unchanged result. Everything is in-memory; no filesystem access.
//! Inputs are bounded by `craft_captions::MAX_INPUT` and empty or invalid
//! data is reported as an error.

use craft_captions::{Cue, Document, Tick, TICKS_PER_SECOND};
use ovp_format::{ErrorCode, OvpError, OvpResult, Project};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Extension namespace holding a caption track's language label.
const EXT_KEY: &str = "ovp.captions";

/// Largest caption payload accepted or produced, in bytes.
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;

fn fail(code: ErrorCode, msg: impl Into<String>) -> OvpError {
    OvpError::new(code, msg)
}

fn bridge_format(raw: &str) -> Option<(craft_captions::Format, &'static str)> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ttml" => Some((craft_captions::Format::Ttml, "ttml")),
        "scc" => Some((craft_captions::Format::Scc, "scc")),
        "mcc" => Some((craft_captions::Format::Mcc, "mcc")),
        _ => None,
    }
}

/// Exact `Tick` to whole milliseconds, rounded half up; negatives clamp to 0.
fn tick_to_ms(t: craft_captions::Tick) -> i128 {
    let t = (t.0.max(0)) as i128;
    let per = craft_captions::TICKS_PER_SECOND as i128;
    (t * 1000 + per / 2) / per
}

fn format_srt_timestamp(ms: i128) -> String {
    let ms = ms.max(0);
    let total_s = ms / 1000;
    let millis = ms % 1000;
    let h = total_s / 3600;
    let m = (total_s % 3600) / 60;
    let s = total_s % 60;
    format!("{h:02}:{m:02}:{s:02},{millis:03}")
}

/// Render a parsed document as SRT, skipping degenerate cues and reporting
/// each skip in `warnings`. Errors when nothing usable remains.
fn bridge_doc_to_srt(
    doc: &craft_captions::Document,
    warnings: &mut Vec<String>,
    name: &str,
) -> OvpResult<String> {
    let mut out = String::new();
    let mut kept = 0usize;
    for cue in &doc.cues {
        let text: String = cue
            .text
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if text.trim().is_empty() {
            warnings.push(format!("{name}: skipped cue with empty text"));
            continue;
        }
        let start = tick_to_ms(cue.start);
        let end = tick_to_ms(cue.end);
        if end <= start {
            warnings.push(format!("{name}: skipped zero-length cue"));
            continue;
        }
        kept += 1;
        out.push_str(&format!(
            "{kept}\n{} --> {}\n{text}\n\n",
            format_srt_timestamp(start),
            format_srt_timestamp(end)
        ));
    }
    if kept == 0 {
        return Err(fail(ErrorCode::InvalidInput, "no captions found"));
    }
    Ok(out)
}

// SCC and MCC can carry a programme clock. Count from the label using the
// file's frame rate and drop-frame flag, never by subtracting 3600 wall seconds.
fn broadcast_cues(doc: &mut Document, keep_timecode: bool) {
    if !keep_timecode
        && doc
            .cues
            .first()
            .is_some_and(|c| c.start.0 < 3900 * TICKS_PER_SECOND)
        && doc.count_from(Tick(3600 * TICKS_PER_SECOND))
    {
        doc.warnings.push(
            "Counted from 01:00:00:00. Enable Keep timecodes to preserve absolute times.".into(),
        );
    }
    let mut out: Vec<Cue> = Vec::with_capacity(doc.cues.len());
    let mut last_update = Tick::ZERO;
    let mut joined = 0;
    for cue in doc.cues.drain(..) {
        // A live decoder publishes the entire visible screen every time it
        // receives another character pair. Preserve line rolls and replacements.
        if let Some(prev) = out.last_mut() {
            if prev.end == cue.start
                && cue.start.0.saturating_sub(last_update.0) <= TICKS_PER_SECOND / 4
                && cue.text.strip_prefix(&prev.text).is_some_and(|suffix| {
                    // The decoder hides packet-ending spaces until the next
                    // pair arrives. A newline still starts a separate roll.
                    let pair = suffix.trim_start_matches(' ');
                    !pair.is_empty() && !pair.contains('\n') && pair.chars().count() <= 2
                })
            {
                last_update = cue.start;
                prev.end = cue.end;
                prev.text = cue.text;
                joined += 1;
                continue;
            }
        }
        last_update = cue.start;
        out.push(cue);
    }
    doc.cues = out;
    if joined > 0 {
        doc.warnings
            .push(format!("Consolidated {joined} live caption updates."));
    }
}

// The timeline has one text clip at a time per lane. Split at each change
// in the visible set, keeping simultaneous speakers in document order.
fn stack_overlaps(doc: &mut Document) -> OvpResult<()> {
    let mut edges = Vec::with_capacity(2 * doc.cues.len());
    for (i, c) in doc.cues.iter().enumerate() {
        if c.start < c.end && !c.text.trim().is_empty() {
            edges.push((c.start, true, i));
            edges.push((c.end, false, i));
        }
    }
    edges.sort_unstable();
    let mut active = BTreeSet::<usize>::new();
    let mut out = Vec::new();
    let mut previous = Tick::ZERO;
    let mut bytes = 0;
    let mut stacked = false;
    for (at, add, i) in edges {
        if at > previous && !active.is_empty() {
            stacked |= active.len() > 1;
            let mut text = String::new();
            for &id in &active {
                let line = &doc.cues[id].text;
                bytes += line.len() + 1;
                if bytes > MAX_TEXT_BYTES {
                    return Err(fail(
                        ErrorCode::NumberRange,
                        "Overlapping caption text exceeds 16 MiB",
                    ));
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(line);
            }
            out.push(Cue {
                start: previous,
                end: at,
                text,
                ..Default::default()
            });
        }
        if add {
            active.insert(i);
        } else {
            active.remove(&i);
        }
        previous = at;
    }
    if stacked {
        doc.cues = out;
        doc.warnings.push(
            "Combined simultaneous captions as separate lines for each shared interval.".into(),
        );
    }
    Ok(())
}

fn to_srt(
    text: &str,
    format: craft_captions::Format,
    name: &str,
    timeline: bool,
    keep_timecode: bool,
) -> OvpResult<(String, Vec<String>, Option<String>)> {
    if text.trim().is_empty() {
        return Err(fail(
            ErrorCode::InvalidInput,
            "Select a non-empty caption file.",
        ));
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(fail(
            ErrorCode::NumberRange,
            format!("caption text is larger than {MAX_TEXT_BYTES} bytes"),
        ));
    }
    let mut doc = craft_captions::parse(text.as_bytes(), format)
        .map_err(|e| fail(ErrorCode::InvalidInput, format!("{name} parse error: {e}")))?;
    if doc.labels.is_some() {
        broadcast_cues(&mut doc, keep_timecode);
    }
    if timeline && name == "ttml" {
        stack_overlaps(&mut doc)?;
    }
    let mut warnings = std::mem::take(&mut doc.warnings);
    let srt = bridge_doc_to_srt(&doc, &mut warnings, name)?;
    if srt.len() > MAX_TEXT_BYTES {
        return Err(fail(
            ErrorCode::NumberRange,
            "Converted subtitles exceed 16 MiB",
        ));
    }
    Ok((srt, warnings, doc.language))
}

/// Parse a source transcript without creating a timeline caption track.
pub fn source_cues(
    text: &str,
    asset: &str,
    format: &str,
    keep_timecode: bool,
) -> OvpResult<(Value, Vec<String>)> {
    if let Some((kind, name)) = bridge_format(format) {
        let (srt, warnings, _) = to_srt(text, kind, name, false, keep_timecode)?;
        return Ok((ovp_domain::subtitles::source_cues(&srt, asset)?, warnings));
    }
    Ok((ovp_domain::subtitles::source_cues(text, asset)?, vec![]))
}

fn import_bridged(
    project: &Project,
    req: &Value,
    format: craft_captions::Format,
    name: &str,
) -> OvpResult<Value> {
    let text = req["text"]
        .as_str()
        .ok_or_else(|| fail(ErrorCode::SchemaInvalid, "field text must be a string"))?;
    let (srt, warnings, language) = to_srt(text, format, name, true, req["keepTimecodes"] == true)?;
    let mut forwarded = req.clone();
    if forwarded["language"].is_null() {
        if let Some(lang) = language {
            forwarded["language"] = json!(lang);
        }
    }
    forwarded["format"] = json!("srt");
    forwarded["text"] = Value::String(srt);
    let mut out = ovp_domain::subtitles::compile(project, &forwarded)?;
    out["formatWarnings"] = json!(warnings);
    Ok(out)
}

fn track_language(project: &Project, track_id: &str) -> Option<String> {
    project
        .sequences
        .get(&project.main_sequence_id)?
        .tracks
        .get(track_id)?
        .extensions
        .as_ref()?
        .get(EXT_KEY)?
        .get("language")?
        .as_str()
        .map(str::to_string)
}

fn sequence_rate(project: &Project) -> Option<craft_captions::FrameRate> {
    let fps = project.sequences.get(&project.main_sequence_id)?.fps;
    if fps.n <= 0 || fps.d <= 0 {
        return None;
    }
    Some(craft_captions::FrameRate::new(fps.n, fps.d))
}

fn export_bridged(
    project: &Project,
    req: &Value,
    format: craft_captions::Format,
    name: &str,
) -> OvpResult<Value> {
    let mut forwarded = req.clone();
    forwarded["format"] = Value::String("srt".to_string());
    let srt_text = ovp_domain::subtitles::compile(project, &forwarded)?
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if srt_text.len() > MAX_TEXT_BYTES {
        return Err(fail(
            ErrorCode::NumberRange,
            format!("caption text is larger than {MAX_TEXT_BYTES} bytes"),
        ));
    }
    let mut doc = craft_captions::parse(srt_text.as_bytes(), craft_captions::Format::Srt)
        .map_err(|e| fail(ErrorCode::SchemaInvalid, format!("srt bridge error: {e}")))?;
    if let Some(lang) = req
        .get("trackId")
        .and_then(Value::as_str)
        .and_then(|t| track_language(project, t))
    {
        doc.language = Some(lang);
    }
    let opts = craft_captions::WriteOptions {
        drop_frame: true,
        rate: sequence_rate(project),
        program: craft_captions::PROGRAM,
        every_frame_until: None,
    };
    let bytes = craft_captions::write(&doc, format, opts);
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(fail(
            ErrorCode::NumberRange,
            format!("caption output is larger than {MAX_TEXT_BYTES} bytes"),
        ));
    }
    let text = String::from_utf8(bytes).map_err(|e| {
        fail(
            ErrorCode::SchemaInvalid,
            format!("{name} encoding error: {e}"),
        )
    })?;
    let mut warnings = doc.warnings.clone();
    if doc.cues.is_empty() {
        warnings.push("No captions on this track.".into());
    }
    if matches!(
        format,
        craft_captions::Format::Scc | craft_captions::Format::Mcc
    ) {
        warnings.push("Export uses 29.97 fps drop-frame. Check cue placement and timing in the receiving editor.".into());
    }
    warnings.extend(craft_captions::charset_warnings(&doc, format, opts));
    Ok(json!({ "text": text, "formatWarnings": warnings }))
}

/// Compile one subtitle action, bridging TTML/SCC/MCC through
/// `craft_captions` and SRT. Every other action, and `importCaptions` /
/// `exportCaptions` with any other (or missing) `format`, forwards unchanged
/// to `ovp_domain::subtitles::compile` so SRT/VTT behavior is preserved.
pub fn compile(project: &Project, request: &Value) -> OvpResult<Value> {
    let action = request.get("action").and_then(Value::as_str);
    let bridged = matches!(action, Some("importCaptions" | "exportCaptions"))
        .then(|| {
            request
                .get("format")
                .and_then(Value::as_str)
                .and_then(bridge_format)
        })
        .flatten();
    match (action, bridged) {
        (Some("importCaptions"), Some((format, name))) => {
            import_bridged(project, request, format, name)
        }
        (Some("exportCaptions"), Some((format, name))) => {
            export_bridged(project, request, format, name)
        }
        _ => ovp_domain::subtitles::compile(project, request),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTML_SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xml:lang="en">
<body><div>
<p begin="00:00:01.000" end="00:00:02.500">Hello</p>
<p begin="00:00:03.000" end="00:00:04.000">Brave new<br/>world</p>
</div></body>
</tt>"#;

    #[test]
    fn broadcast_rollup_keeps_words_together_across_trimmed_spaces() {
        // "O " and "D " end packets. The decoder hides each trailing space
        // until the next two letters arrive.
        let live = "Scenarist_SCC V1.0\n\n00:00:00:00\t9425 9425 94ad 94ad 4845 4c4c 4f20 574f 524c 4420 4e4f 5780\n\n00:00:02:00\t942c 942c\n";
        let (words, _) = source_cues(live, "take", "scc", false).unwrap();
        let cues = words["words"].as_array().unwrap();
        assert_eq!(cues.len(), 1, "{cues:?}");
        assert_eq!(cues[0]["text"], "HELLO WORLD NOW");
        assert!(cues[0]["start"].as_f64().unwrap() < 0.2);
        assert!(cues[0]["end"].as_f64().unwrap() >= 2.);
    }

    #[test]
    fn broadcast_origin_and_rollup_preserve_the_first_character_time() {
        use craft_captions::Format;
        let live = "Scenarist_SCC V1.0\n\n01:00:00:00\t9425 9425 94ad 94ad 4845 4c4c 4f80\n\n01:00:02:00\t942c 942c\n";
        let (words, notes) = source_cues(live, "take", "scc", false).unwrap();
        assert_eq!(words["words"].as_array().unwrap().len(), 1);
        assert_eq!(words["words"][0]["text"], "HELLO");
        assert!(words["words"][0]["start"].as_f64().unwrap() < 0.2);
        assert!(notes.iter().any(|note| note.contains("01:00")));
        let (srt, _, _) = to_srt(live, Format::Scc, "scc", true, false).unwrap();
        assert_eq!(srt.matches("-->").count(), 1);
        assert!(srt.contains("HELLO"));
        let (absolute, _) = source_cues(live, "take", "scc", true).unwrap();
        assert!(absolute["words"][0]["start"].as_f64().unwrap() > 3600.);
        // Use the upstream MCC packet writer, including its drop-frame labels.
        let doc = Document {
            start_timecode: Tick(3600 * TICKS_PER_SECOND),
            cues: vec![Cue {
                start: Tick(2 * TICKS_PER_SECOND),
                end: Tick(4 * TICKS_PER_SECOND),
                text: "Hello".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        for format in [Format::Scc, Format::Mcc] {
            let file =
                String::from_utf8(craft_captions::write(&doc, format, Default::default())).unwrap();
            let (srt, notes, _) = to_srt(&file, format, "broadcast", true, false).unwrap();
            assert!(notes.iter().any(|note| note.contains("01:00")));
            let cue = &craft_captions::parse(srt.as_bytes(), Format::Srt)
                .unwrap()
                .cues[0];
            assert!((tick_to_ms(cue.start) - 2000).abs() < 35);
        }
    }

    #[test]
    fn ttml_round_trip_through_srt_bridge() {
        let doc = craft_captions::parse(TTML_SAMPLE.as_bytes(), craft_captions::Format::Ttml)
            .expect("sample TTML parses");
        assert_eq!(doc.cues.len(), 2);
        let mut warnings = doc.warnings.clone();
        let srt = bridge_doc_to_srt(&doc, &mut warnings, "ttml").expect("converts to SRT");
        assert!(srt.contains("00:00:01,000 --> 00:00:02,500"));
        let back = craft_captions::parse(srt.as_bytes(), craft_captions::Format::Srt)
            .expect("bridge SRT re-parses");
        assert_eq!(back.cues.len(), 2);
        assert_eq!(back.cues[0].text, "Hello");
        assert_eq!(tick_to_ms(back.cues[1].start), 3000);
        let opts = craft_captions::WriteOptions {
            drop_frame: true,
            rate: None,
            program: craft_captions::PROGRAM,
            every_frame_until: None,
        };
        let bytes = craft_captions::write(&back, craft_captions::Format::Ttml, opts);
        let again = craft_captions::parse(&bytes, craft_captions::Format::Ttml)
            .expect("rewritten TTML re-parses");
        assert_eq!(again.cues.len(), 2);
        assert_eq!(again.cues[1].text.lines().count(), 2);
        assert_eq!(bridge_format("ttml").map(|(_, n)| n), Some("ttml"));
        assert_eq!(bridge_format(" scc ").map(|(_, n)| n), Some("scc"));
        assert_eq!(bridge_format("MCC").map(|(_, n)| n), Some("mcc"));
        assert_eq!(bridge_format("srt"), None);
        assert_eq!(bridge_format(""), None);
    }
}
