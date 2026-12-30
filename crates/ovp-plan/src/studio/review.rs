//! Bounded review/comments and transcript selects compiler.
//!
//! Read-only actions return a UI report; mutating actions return operations
//! for the caller's transaction path. Nothing here writes the project.
//!
//! Transcript source: an inline `transcript: {words: [...]}` value on the
//! request, or project extensions `review.transcript.words`. Each word is
//! `{"text", "start", "end"}` with seconds plus optional `assetId`.
//! External transcript files are NOT read here: this compiler takes no
//! filesystem path, so the host must inline the transcript. Matches report
//! `assetId`, `sourceIn`/`sourceOut` as timeline frames at the sequence fps,
//! and `text`.
//!
//! UI report keys: `reviewExport` -> {text}; `reviewImport` ->
//! {added, skipped, sequence, revision}; `resolveNote` -> {markerId,
//! resolved, label}; `exportChapters` -> {text, count}; `transcriptSearch`
//! -> {query, total, matches}.
use ovp_format::*;
use serde_json::{json, Value};

const MAX_IMPORT_MARKERS: usize = 500;
const MAX_SEARCH_MATCHES: usize = 200;
const RESOLVED_PREFIX: &str = "[resolved] ";

fn err(s: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, s.into())
}

fn seq_of<'a>(p: &'a Project, a: &'a Value) -> OvpResult<(&'a str, &'a Sequence)> {
    let sid = a["sequenceId"].as_str().unwrap_or(&p.main_sequence_id);
    let seq = p
        .sequences
        .get(sid)
        .ok_or_else(|| err("unknown sequence"))?;
    Ok((sid, seq))
}

fn kind_name(kind: MarkerKind) -> &'static str {
    match kind {
        MarkerKind::Note => "note",
        MarkerKind::Scene => "scene",
        MarkerKind::Chapter => "chapter",
    }
}

fn parse_kind(s: &str) -> OvpResult<MarkerKind> {
    match s {
        "note" => Ok(MarkerKind::Note),
        "scene" => Ok(MarkerKind::Scene),
        "chapter" => Ok(MarkerKind::Chapter),
        _ => Err(err(format!("unknown marker kind {s}"))),
    }
}

fn stamp(frame: i64, fps: f64) -> String {
    let total = (frame as f64 / fps).round().max(0.) as i64;
    format!(
        "{:02}:{:02}:{:02}",
        total / 3600,
        total % 3600 / 60,
        total % 60
    )
}

type TranscriptWord = (String, f64, f64, Option<String>);
fn words_of(p: &Project, a: &Value) -> OvpResult<Vec<TranscriptWord>> {
    let src = a
        .get("transcript")
        .and_then(|t| t.get("words"))
        .or_else(|| {
            p.extensions
                .as_ref()?
                .get("review.transcript")?
                .get("words")
        });
    let arr = src
        .and_then(Value::as_array)
        .ok_or_else(|| err("no transcript: inline a[\"transcript\"][\"words\"] or set project extensions review.transcript.words"))?;
    arr.iter()
        .map(|w| {
            let text = w["text"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| err("transcript word needs text"))?;
            let start = w["start"]
                .as_f64()
                .ok_or_else(|| err("transcript word needs start seconds"))?;
            let end = w["end"]
                .as_f64()
                .ok_or_else(|| err("transcript word needs end seconds"))?;
            if !(start >= 0. && end > start) {
                return Err(err("transcript word needs 0 <= start < end"));
            }
            Ok((
                text.into(),
                start,
                end,
                w["assetId"].as_str().map(String::from),
            ))
        })
        .collect()
}

fn review_export(p: &Project, sid: &str, seq: &Sequence) -> OvpResult<Value> {
    let mut markers: Vec<_> = seq
        .markers
        .iter()
        .filter(|(id, _)| !id.starts_with("music_"))
        .collect();
    markers.sort_by_key(|(id, m)| (m.frame, (*id).clone()));
    let rate = seq.fps;
    let text = to_pretty_json(&json!({
        "projectId": p.project_id,
        "revision": p.revision,
        "sequence": sid,
        "fps": {"n": rate.n, "d": rate.d},
        "markers": markers.iter().map(|(id, m)| json!({
            "id": id, "label": m.label, "kind": kind_name(m.kind),
            "frame": m.frame, "length": m.length,
        })).collect::<Vec<_>>(),
    }))?;
    Ok(json!({"text": text}))
}

fn review_import(
    p: &Project,
    sid: &str,
    seq: &Sequence,
    a: &Value,
) -> OvpResult<(Vec<Operation>, Value)> {
    let text = a["text"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err("missing text"))?;
    let doc: Value =
        serde_json::from_str(text).map_err(|e| err(format!("text is not JSON: {e}")))?;
    if doc["projectId"] != json!(p.project_id) {
        return Err(err("wrong project: projectId mismatch"));
    }
    if doc["sequence"] != sid {
        return Err(err("The notes belong to another sequence"));
    }
    if doc["fps"]["n"] != json!(seq.fps.n) || doc["fps"]["d"] != json!(seq.fps.d) {
        return Err(err("rate mismatch: fps does not match the sequence"));
    }
    if doc["revision"] != json!(p.revision) && a["allowStale"] != true {
        return Err(err("stale revision: re-export or set allowStale true"));
    }
    let items = doc["markers"]
        .as_array()
        .ok_or_else(|| err("text needs a markers array"))?;
    if items.len() > MAX_IMPORT_MARKERS {
        return Err(err(format!(
            "over {MAX_IMPORT_MARKERS} markers: split the import"
        )));
    }
    let mut ops = vec![];
    let mut added = 0;
    let mut skipped = 0;
    let mut imported = std::collections::BTreeSet::new();
    for item in items {
        let id = item["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| err("marker needs an id"))?;
        if !is_valid_id(id) || id.starts_with("music_") || !imported.insert(id) {
            return Err(err(format!("invalid marker id {id}")));
        }
        let marker = Marker {
            label: item["label"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| err(format!("marker {id} needs a label")))?
                .into(),
            kind: parse_kind(item["kind"].as_str().unwrap_or(""))?,
            frame: item["frame"]
                .as_i64()
                .filter(|&f| f >= 0)
                .ok_or_else(|| err(format!("marker {id} needs a frame >= 0")))?,
            length: item.get("length").map_or(Ok(0), |v| {
                v.as_i64()
                    .filter(|&l| l >= 0)
                    .ok_or_else(|| err(format!("marker {id} needs length >= 0")))
            })?,
        };
        if seq.markers.get(id).is_some_and(|m| *m == marker) {
            skipped += 1;
            continue;
        }
        if seq.markers.contains_key(id) {
            return Err(err(format!(
                "Marker {id} has local changes. Choose a new ID in the review file."
            )));
        }
        ops.push(Operation::MarkerPut {
            sequence_id: sid.into(),
            marker_id: id.into(),
            marker,
        });
        added += 1;
    }
    Ok((
        ops,
        json!({"added": added, "skipped": skipped, "sequence": sid, "revision": p.revision}),
    ))
}

fn resolve_note(
    _p: &Project,
    sid: &str,
    seq: &Sequence,
    a: &Value,
) -> OvpResult<(Vec<Operation>, Value)> {
    let id = a["markerId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err("missing markerId"))?;
    let resolved = a["resolved"]
        .as_bool()
        .ok_or_else(|| err("missing resolved bool"))?;
    let m = seq
        .markers
        .get(id)
        .ok_or_else(|| err(format!("unknown marker {id}")))?;
    let mut label = m.label.clone();
    if resolved && !label.starts_with(RESOLVED_PREFIX) {
        label = format!("{RESOLVED_PREFIX}{label}");
    } else if !resolved {
        match label.strip_prefix(RESOLVED_PREFIX) {
            Some(rest) => label = rest.into(),
            None => {
                return Ok((
                    vec![],
                    json!({"markerId": id, "resolved": resolved, "label": label}),
                ))
            }
        }
    } else {
        return Ok((
            vec![],
            json!({"markerId": id, "resolved": resolved, "label": label}),
        ));
    }
    let ops = vec![Operation::MarkerPut {
        sequence_id: sid.into(),
        marker_id: id.into(),
        marker: Marker {
            label: label.clone(),
            kind: m.kind,
            frame: m.frame,
            length: m.length,
        },
    }];
    Ok((
        ops,
        json!({"markerId": id, "resolved": resolved, "label": label}),
    ))
}

fn export_chapters(seq: &Sequence) -> OvpResult<Value> {
    let mut chapters: Vec<_> = seq
        .markers
        .iter()
        .filter(|(_, m)| m.kind == MarkerKind::Chapter)
        .collect();
    chapters.sort_by_key(|(id, m)| (m.frame, (*id).clone()));
    let fps = ovp_time::Rational::from_wire_positive(seq.fps)
        .map_err(|e| err(format!("invalid sequence fps: {e}")))?
        .to_f64();
    let lines: Vec<_> = chapters
        .iter()
        .map(|(_, m)| format!("{} {}", stamp(m.frame, fps), m.label))
        .collect();
    Ok(json!({"text": lines.join("\n"), "count": lines.len()}))
}

/// Preserve literal substring searches for single terms. For phrases, keep the
/// span of complete timed entries so marks always land on recorded boundaries.
fn transcript_ranges(words: &[TranscriptWord], query: &str) -> Vec<(usize, usize)> {
    let needle = query.to_lowercase();
    let normalized = |s: &str| {
        s.split(|c: char| c.is_whitespace() || ",.!?;:…".contains(c))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let phrase = normalized(&needle);
    if !needle.contains(char::is_whitespace) || !phrase.contains(' ') {
        return words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.0.to_lowercase().contains(&needle))
            .map(|(i, _)| (i, i))
            .collect();
    }
    let mut text = String::new();
    let mut offsets = Vec::with_capacity(words.len());
    for (i, (cue, start, _, asset)) in words.iter().enumerate() {
        if i > 0 {
            let prev = &words[i - 1];
            // Never join different recordings, reversed time or a long pause.
            if prev.3 != *asset || *start < prev.1 || *start > prev.2 + 1.0 {
                text.push('\0');
            } else if !text.ends_with(' ') {
                text.push(' ');
            }
        }
        text.push_str(&normalized(&cue.to_lowercase()));
        offsets.push(text.len());
    }
    // match_indices skips overlapping phrases. Retain the longest matching
    // prefix after each hit so a repeated word can end one hit and start
    // another without rescanning the transcript.
    let pattern = phrase.as_bytes();
    if pattern.len() > text.len() {
        return Vec::new();
    }
    let advance = |prefix: &[usize], mut matched: usize, byte: u8| {
        while matched > 0 && pattern[matched] != byte {
            matched = prefix[matched - 1];
        }
        matched + usize::from(pattern[matched] == byte)
    };
    let mut prefix = vec![0; pattern.len()];
    for i in 1..pattern.len() {
        prefix[i] = advance(&prefix, prefix[i - 1], pattern[i]);
    }
    let mut ranges = Vec::new();
    let mut matched = 0;
    for (i, byte) in text.bytes().enumerate() {
        matched = advance(&prefix, matched, byte);
        if matched != pattern.len() {
            continue;
        }
        let at = i + 1 - matched;
        matched = prefix[matched - 1];
        let first = offsets.partition_point(|&end| end <= at);
        let last = offsets.partition_point(|&end| end < i + 1);
        if ranges.last() != Some(&(first, last)) {
            ranges.push((first, last));
        }
    }
    ranges
}

fn transcript_search(p: &Project, seq: &Sequence, a: &Value) -> OvpResult<Value> {
    let query = a["query"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains('\0'))
        .ok_or_else(|| err("missing query"))?;
    let fps = ovp_time::Rational::from_wire_positive(seq.fps)
        .map_err(|e| err(format!("invalid sequence fps: {e}")))?
        .to_f64();
    let mut matches = vec![];
    let (words, warnings) = if let Some(text) = a["text"].as_str() {
        let (cues, warnings) = ovp_io::caption_exchange::source_cues(
            text,
            a["assetId"].as_str().unwrap_or(""),
            a["format"].as_str().unwrap_or(""),
            a["keepTimecodes"] == true,
        )?;
        let mut inline = json!({});
        inline["transcript"] = cues;
        (words_of(p, &inline)?, warnings)
    } else {
        (words_of(p, a)?, vec![])
    };
    let ranges = transcript_ranges(&words, query);
    let total = ranges.len();
    for (lo, hi) in ranges.into_iter().take(MAX_SEARCH_MATCHES) {
        let (_, start, _, asset) = &words[lo];
        let end = words[lo..=hi].iter().map(|w| w.2).fold(0.0, f64::max);
        let text = words[lo..=hi]
            .iter()
            .map(|w| w.0.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if end * fps > ovp_time::MAX_SAFE_INT as f64 {
            return Err(err("Transcript time outside the supported range"));
        }
        let first = (start * fps).round() as i64;
        matches.push(json!({
            "assetId": asset,
            "sourceIn": first,
            "sourceOut": ((end * fps).round() as i64).max(first+1),
            "text": text,
        }));
    }
    let mut report = json!({"query": query, "total": total, "matches": matches});
    if !warnings.is_empty() {
        report["formatWarnings"] = json!(warnings);
    }
    Ok(report)
}

/// Compile a review action. Returns operations plus the UI report.
pub(super) fn compile(p: &Project, a: &Value) -> OvpResult<(Vec<Operation>, Value)> {
    let action = a["action"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err("missing action"))?;
    let (sid, seq) = seq_of(p, a)?;
    match action {
        "reviewExport" => Ok((vec![], review_export(p, sid, seq)?)),
        "reviewImport" => review_import(p, sid, seq, a),
        "resolveNote" => resolve_note(p, sid, seq, a),
        "exportChapters" => Ok((vec![], export_chapters(seq)?)),
        "transcriptSearch" => Ok((vec![], transcript_search(p, seq, a)?)),
        _ => Err(err(format!("unknown review action {action}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::parse_dto;

    fn fixture() -> Project {
        let mut p: Project = parse_dto(include_str!(
            "../../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let s = p.sequences.get_mut(&p.main_sequence_id).unwrap();
        s.clips.clear();
        s.transitions.clear();
        s.markers.clear();
        p
    }

    fn sid(p: &Project) -> String {
        p.main_sequence_id.clone()
    }

    fn put(p: &Project, ops: Vec<Operation>) -> Project {
        let tx = Transaction {
            api_version: p.schema_version.clone(),
            project_id: p.project_id.clone(),
            branch_id: "main".into(),
            base_revision: p.revision,
            transaction_id: "review_test".into(),
            description: "review test".into(),
            operations: ops,
        };
        ovp_domain::ProjectReducer::reduce_snapshot(p, "main", &tx, "review", false, None)
            .unwrap()
            .0
    }

    #[test]
    fn export_import_round_trip_is_idempotent() {
        let p = fixture();
        let (ops, report) = compile(
            &p,
            &json!({"action": "reviewImport", "text": json!({
            "projectId": p.project_id, "revision": p.revision, "sequence": sid(&p),
            "fps": {"n": p.sequences[&sid(&p)].fps.n, "d": p.sequences[&sid(&p)].fps.d},
            "markers": [{"id": "note_one", "label": "Fix grade", "kind": "note", "frame": 12}],
        }).to_string()}),
        )
        .unwrap();
        assert_eq!(report["added"], 1);
        let q = put(&p, ops);
        assert_eq!(q.sequences[&sid(&p)].markers["note_one"].label, "Fix grade");
        // Re-export lists the note; re-import is a no-op.
        let (_, export) = compile(&q, &json!({"action": "reviewExport"})).unwrap();
        let text = export["text"].as_str().unwrap();
        assert!(text.contains("note_one") && text.contains(&p.project_id));
        let (ops2, report2) =
            compile(&q, &json!({"action": "reviewImport", "text": text})).unwrap();
        assert!(ops2.is_empty() && report2["skipped"] == 1);
        // Beat markers are excluded from export.
        let mut r = q.clone();
        r.sequences.get_mut(&sid(&r)).unwrap().markers.insert(
            "music_beat_0".into(),
            Marker {
                label: "Beat 1".into(),
                kind: MarkerKind::Note,
                frame: 0,
                length: 0,
            },
        );
        let (_, export2) = compile(&r, &json!({"action": "reviewExport"})).unwrap();
        assert!(!export2["text"].as_str().unwrap().contains("music_beat_0"));
    }

    #[test]
    fn import_rejects_wrong_project_rate_stale_and_bad_ids() {
        let p = fixture();
        let base = json!({
            "projectId": p.project_id, "revision": p.revision, "sequence": sid(&p),
            "fps": {"n": p.sequences[&sid(&p)].fps.n, "d": p.sequences[&sid(&p)].fps.d},
            "markers": [{"id": "m1", "label": "x", "kind": "note", "frame": 1}],
        });
        let mut wrong = base.clone();
        wrong["projectId"] = json!("other");
        assert!(compile(
            &p,
            &json!({"action": "reviewImport", "text": wrong.to_string()})
        )
        .is_err());
        let mut rate = base.clone();
        rate["fps"] = json!({"n": 1, "d": 1});
        assert!(compile(
            &p,
            &json!({"action": "reviewImport", "text": rate.to_string()})
        )
        .is_err());
        let mut stale = base.clone();
        stale["revision"] = json!(p.revision + 1);
        assert!(compile(
            &p,
            &json!({"action": "reviewImport", "text": stale.to_string()})
        )
        .is_err());
        assert!(compile(
            &p,
            &json!({"action": "reviewImport", "text": stale.to_string(), "allowStale": true})
        )
        .is_ok());
        let mut bad = base.clone();
        bad["markers"] = json!([{"id": "9bad", "label": "x", "kind": "note", "frame": 1}]);
        assert!(compile(
            &p,
            &json!({"action": "reviewImport", "text": bad.to_string()})
        )
        .is_err());
    }

    #[test]
    fn resolve_note_toggles_prefix_reversibly() {
        let p = fixture();
        let (ops, _) = compile(
            &p,
            &json!({"action": "reviewImport", "text": json!({
            "projectId": p.project_id, "revision": p.revision, "sequence": sid(&p),
            "fps": {"n": p.sequences[&sid(&p)].fps.n, "d": p.sequences[&sid(&p)].fps.d},
            "markers": [{"id": "note_a", "label": "Check mix", "kind": "note", "frame": 5}],
        }).to_string()}),
        )
        .unwrap();
        let q = put(&p, ops);
        let (ops, report) = compile(
            &q,
            &json!({"action": "resolveNote", "markerId": "note_a", "resolved": true}),
        )
        .unwrap();
        assert_eq!(report["label"], "[resolved] Check mix");
        let r = put(&q, ops);
        // Already resolved: no ops.
        let (ops, _) = compile(
            &r,
            &json!({"action": "resolveNote", "markerId": "note_a", "resolved": true}),
        )
        .unwrap();
        assert!(ops.is_empty());
        let (ops, report) = compile(
            &r,
            &json!({"action": "resolveNote", "markerId": "note_a", "resolved": false}),
        )
        .unwrap();
        assert_eq!(report["label"], "Check mix");
        let s = put(&r, ops);
        assert_eq!(s.sequences[&sid(&s)].markers["note_a"].label, "Check mix");
        assert!(compile(
            &s,
            &json!({"action": "resolveNote", "markerId": "missing", "resolved": true})
        )
        .is_err());
    }

    #[test]
    fn phrase_search_keeps_overlapping_ranges_but_marks_each_range_once() {
        let cues = |parts: &[&str]| {
            parts
                .iter()
                .enumerate()
                .map(|(i, s)| (s.to_string(), i as f64, (i + 1) as f64, None))
                .collect::<Vec<TranscriptWord>>()
        };
        assert_eq!(
            transcript_ranges(&cues(&["go", "go!", "GO"]), "go go"),
            [(0, 1), (1, 2)]
        );
        assert_eq!(
            transcript_ranges(&cues(&["Sí, sí sí", "sí"]), "sí sí"),
            [(0, 0), (0, 1)]
        );
    }

    #[test]
    fn chapters_export_ordered_and_search_uses_sequence_fps() {
        let p = fixture();
        let doc = json!({
            "projectId": p.project_id, "revision": p.revision, "sequence": sid(&p),
            "fps": {"n": p.sequences[&sid(&p)].fps.n, "d": p.sequences[&sid(&p)].fps.d},
            "markers": [
                {"id": "ch_b", "label": "Second", "kind": "chapter", "frame": 240},
                {"id": "ch_a", "label": "Intro", "kind": "chapter", "frame": 0},
            ],
        });
        let (ops, _) = compile(
            &p,
            &json!({"action": "reviewImport", "text": doc.to_string()}),
        )
        .unwrap();
        let q = put(&p, ops);
        let (_, chapters) = compile(&q, &json!({"action": "exportChapters"})).unwrap();
        let lines: Vec<_> = chapters["text"].as_str().unwrap().lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("Intro") && lines[1].ends_with("Second"));
        let fps = q.sequences[&sid(&q)].fps.n as f64 / q.sequences[&sid(&q)].fps.d as f64;
        let (_, found) = compile(
            &q,
            &json!({"action": "transcriptSearch", "query": "HELLO",
            "transcript": {"words": [
                {"text": "hello world", "start": 1.0, "end": 2.5, "assetId": "a1"},
                {"text": "unrelated", "start": 3.0, "end": 4.0},
            ]}}),
        )
        .unwrap();
        assert_eq!(found["total"], 1);
        let m = &found["matches"][0];
        assert_eq!(m["assetId"], "a1");
        assert_eq!(m["sourceIn"], (1.0 * fps).round() as i64);
        assert_eq!(m["sourceOut"], (2.5 * fps).round() as i64);
        let (_, phrase) = compile(
            &q,
            &json!({"action":"transcriptSearch","query":"Good morning",
            "transcript":{"words":[
                {"assetId":"a","text":"Good,","start":1.0,"end":1.4},
                {"assetId":"a","text":"morning!","start":1.5,"end":2.0},
                {"assetId":"a","text":"Good","start":3.0,"end":3.5},
                {"assetId":"b","text":"morning","start":3.5,"end":4.0},
                {"assetId":"b","text":"Good","start":5.0,"end":5.5},
                {"assetId":"b","text":"morning","start":10.0,"end":10.5}
            ]}}),
        )
        .unwrap();
        assert_eq!(phrase["total"], 1);
        assert_eq!(phrase["matches"][0]["text"], "Good, morning!");
        assert_eq!(phrase["matches"][0]["sourceOut"], (2. * fps).round() as i64);
        assert!(compile(&q, &json!({"action": "transcriptSearch", "query": ""})).is_err());
        assert!(compile(&q, &json!({"action": "transcriptSearch", "query": "hello"})).is_err());
    }
}
