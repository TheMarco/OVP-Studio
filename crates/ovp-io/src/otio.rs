//! OpenTimelineIO (`.otio` JSON) bi-directional exporter & importer with explicit Loss Reports.

use crate::LossReport;
use ovp_format::{
    BlendSpace, Clip, ClipSource, ColorConfig, ErrorCode, Marker, MarkerKind, OvpError, OvpResult,
    PlaceholderKind, Project, SdrView, Sequence, Stream, Track, TrackKind, Transition,
    TransitionKind, V5_SCHEMA_VERSION,
};
use ovp_media::probe_media_asset;
use ovp_time::{Rational, WireRational, AUDIO_RATE};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

fn rt(value: f64, rate: f64) -> Value {
    json!({
        "OTIO_SCHEMA": "RationalTime.1",
        "rate": rate,
        "value": value
    })
}

fn trange(start: f64, dur: f64, rate: f64) -> Value {
    json!({
        "OTIO_SCHEMA": "TimeRange.1",
        "start_time": rt(start, rate),
        "duration": rt(dur, rate)
    })
}

/// Export an OVP v4 sequence to OpenTimelineIO `Timeline.1` JSON with a structured Loss Report.
pub fn export_otio(project: &Project, sequence_id: &str) -> OvpResult<(String, LossReport)> {
    let seq = project
        .sequences
        .get(sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
    let fps_f = (seq.fps.n as f64) / (seq.fps.d.max(1) as f64);

    let mut report = LossReport::new("otio", "export");
    let mut otio_tracks: Vec<Value> = Vec::new();

    for tid in &seq.track_order {
        let tr = &seq.tracks[tid];
        let kind_str = match tr.kind {
            TrackKind::Video => "Video",
            TrackKind::Audio => "Audio",
            TrackKind::Caption => {
                report.add_loss(
                    "dropped",
                    format!("/sequences/{sequence_id}/tracks/{tid}"),
                    "track.caption",
                    "OTIO 1.x has no native caption track kind; omitted",
                );
                continue;
            }
        };
        let rate = if tr.kind == TrackKind::Audio {
            AUDIO_RATE as f64
        } else {
            fps_f
        };

        if let Some(mix) = tr.mix {
            if mix.gain_db.abs() > 1e-6 || mix.pan.abs() > 1e-6 {
                report.add_loss("approximated", format!("/sequences/{sequence_id}/tracks/{tid}/mix"), "track.mix", "Track gainDb/pan stored in OTIO metadata (not natively played by all OTIO hosts)");
            }
        }

        let mut lane_clips: Vec<(&String, &Clip)> = seq
            .clips
            .iter()
            .filter(|(_, c)| &c.track_id == tid)
            .collect();
        lane_clips.sort_by_key(|(_, c)| c.start);

        let mut children: Vec<Value> = Vec::new();
        let mut cursor: i64 = 0;

        for (cid, clip) in lane_clips {
            if clip.start > cursor {
                children.push(json!({
                    "OTIO_SCHEMA": "Gap.1",
                    "name": "",
                    "source_range": trange(0.0, (clip.start - cursor) as f64, rate)
                }));
            }

            let src_in_sec = (clip.source_in.n as f64) / (clip.source_in.d.max(1) as f64);
            let src_start_units = src_in_sec * rate;
            let media_ref = match &clip.source {
                ClipSource::Asset { asset_id, .. } => {
                    let uri = project
                        .assets
                        .get(asset_id)
                        .map(|a| a.uri.clone())
                        .unwrap_or_default();
                    json!({
                        "OTIO_SCHEMA": "ExternalReference.1",
                        "name": asset_id,
                        "target_url": uri,
                        "metadata": { "ovp": { "assetId": asset_id, "sha256": project.assets.get(asset_id).map(|a| &a.sha256) } }
                    })
                }
                ClipSource::Generator => {
                    report.add_loss(
                        "approximated",
                        format!("/sequences/{sequence_id}/clips/{cid}"),
                        "clip.generator",
                        "OTIO carries a reference only. Render the motion layer for interchange.",
                    );
                    json!({"OTIO_SCHEMA":"MissingReference.1","name":clip.name,
                        "metadata":{"ovp":{"generator":true}}})
                }
                ClipSource::Placeholder { brief, .. } => {
                    report.add_loss(
                        "approximated",
                        format!("/sequences/{sequence_id}/clips/{cid}"),
                        "clip.placeholder",
                        "Exported as OTIO MissingReference with brief in metadata",
                    );
                    json!({
                        "OTIO_SCHEMA": "MissingReference.1",
                        "name": brief,
                        "metadata": { "ovp": { "placeholder": brief } }
                    })
                }
                ClipSource::Text { text, style_id } => {
                    report.add_loss(
                        "approximated",
                        format!("/sequences/{sequence_id}/clips/{cid}"),
                        "clip.text",
                        "CoreText title stored in OTIO GeneratorReference metadata",
                    );
                    json!({
                        "OTIO_SCHEMA": "GeneratorReference.1",
                        "name": text,
                        "generator_kind": "OVP.CoreText",
                        "parameters": { "text": text, "styleId": style_id, "style": project.styles.get(style_id) }
                    })
                }
                ClipSource::Sequence {
                    sequence_id: child_seq,
                } => {
                    report.add_loss(
                        "approximated",
                        format!("/sequences/{sequence_id}/clips/{cid}"),
                        "clip.nestedSequence",
                        "Nested sequence reference stored in OTIO metadata",
                    );
                    json!({
                        "OTIO_SCHEMA": "MissingReference.1",
                        "name": child_seq,
                        "metadata": { "ovp": { "nestedSequenceId": child_seq } }
                    })
                }
            };

            let mut otio_effects = Vec::new();
            for eid in &clip.effect_order {
                if let Some(fx) = clip.effects.get(eid) {
                    if matches!(
                        fx.effect_type.as_str(),
                        "color.grade" | "color.lut" | "core.crop" | "core.timewarp"
                    ) {
                        report.add_loss(
                            "approximated",
                            format!("/sequences/{sequence_id}/clips/{cid}/effects/{eid}"),
                            &fx.effect_type,
                            "OVP linear effect parameters preserved in OTIO Effect metadata; host re-rendering may differ",
                        );
                    }
                    otio_effects.push(json!({
                        "OTIO_SCHEMA": "Effect.1",
                        "name": eid,
                        "effect_name": fx.effect_type,
                        "metadata": { "ovp": { "effect": fx, "version": fx.version, "enabled": fx.enabled, "params": fx.params } }
                    }));
                }
            }
            if clip.link_group.is_some() {
                report.add_loss(
                    "warning",
                    format!("/sequences/{sequence_id}/clips/{cid}/linkGroup"),
                    "clip.linkGroup",
                    "Saved in OTIO clip metadata (OTIO 1.x lacks first-class A/V link groups)",
                );
            }
            if clip.fades.is_some() {
                report.add_loss(
                    "approximated",
                    format!("/sequences/{sequence_id}/clips/{cid}/fades"),
                    "clip.fades",
                    "Clip head/tail linear fades preserved in metadata",
                );
            }
            let one_speed = WireRational::from_reduced(1, 1);
            if clip.speed != one_speed {
                report.add_loss(
                    "approximated",
                    format!("/sequences/{sequence_id}/clips/{cid}/speed"),
                    "clip.speed",
                    format!(
                        "Constant speed {}/{} stored in OTIO metadata for OVP reimport; source_range keeps the timeline extent so third-party OTIO hosts play at 1x",
                        clip.speed.n, clip.speed.d
                    ),
                );
            }

            children.push(json!({
                "OTIO_SCHEMA": "Clip.2",
                "name": clip.name,
                "source_range": trange(src_start_units, clip.length as f64, rate),
                "media_references": { "DEFAULT_MEDIA": media_ref },
                "active_media_reference_key": "DEFAULT_MEDIA",
                "effects": otio_effects,
                "enabled": clip.enabled,
                "metadata": {
                    "ovp": {
                        "clipId": cid, "sourceIn": clip.source_in, "speed": clip.speed,
                        "linkGroup": clip.link_group,
                        "fades": clip.fades
                    }
                }
            }));
            report.preserved_clips += 1;
            cursor = clip.start.checked_add(clip.length).ok_or_else(|| {
                OvpError::new(ErrorCode::NumberRange, "OTIO timeline exceeds range")
            })?;

            // Emit any transition whose `left == cid`. Video mix envelopes
            // keep their identity+weights in metadata for OVP reimport: they
            // are never labeled EqualPower, and a dropped envelope is never
            // counted as preserved.
            for (tr_id, trn) in &seq.transitions {
                if trn.left == *cid {
                    let (ttype, envelope) = match &trn.kind {
                        TransitionKind::Dissolve => ("SMPTE_Dissolve", Value::Null),
                        TransitionKind::EqualPower => ("OVP_EqualPower", Value::Null),
                        TransitionKind::Spatial(_) => {
                            report.add_loss("warning",format!("/sequences/{sequence_id}/transitions/{tr_id}"),"transition.spatial","OVP retains the transition in metadata. Other editors may substitute a dissolve.");
                            ("OVP_Spatial", Value::Null)
                        }
                        TransitionKind::Envelope(e) => (
                            "OVP_Envelope",
                            json!({ "id": e.id, "version": e.version, "weights": e.weights }),
                        ),
                    };
                    if matches!(trn.kind, TransitionKind::Envelope(_)) {
                        report.add_loss(
                            "warning",
                            format!("/sequences/{sequence_id}/transitions/{tr_id}"),
                            "transition.envelope",
                            "Video mix envelope identity+weights preserved in OTIO metadata for OVP reimport; other hosts may ignore this custom transition or require a manual dissolve",
                        );
                    }
                    children.push(json!({
                        "OTIO_SCHEMA": "Transition.1",
                        "name": tr_id,
                        "transition_type": ttype,
                        "in_offset": rt(trn.before as f64, rate),
                        "out_offset": rt(trn.after as f64, rate),
                        "metadata": { "ovp": { "envelope": envelope, "kind": trn.kind } }
                    }));
                    report.preserved_transitions += 1;
                }
            }
        }

        otio_tracks.push(json!({
            "OTIO_SCHEMA": "Track.1",
            "name": tr.name,
            "kind": kind_str,
            "enabled": tr.enabled,
            "children": children,
            "metadata": { "ovp": { "trackId": tid, "locked": tr.locked, "mix": tr.mix } }
        }));
        report.preserved_tracks += 1;
    }

    let mut otio_markers = Vec::new();
    for (mid, m) in &seq.markers {
        otio_markers.push(json!({
            "OTIO_SCHEMA": "Marker.2",
            "name": m.label,
            "color": match m.kind { MarkerKind::Scene => "CYAN", MarkerKind::Chapter => "ORANGE", MarkerKind::Note => "GREEN" },
            "marked_range": trange(m.frame as f64, m.length as f64, fps_f),
            "metadata": { "ovp": { "markerId": mid } }
        }));
        report.preserved_markers += 1;
    }

    let doc = json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": project.name,
        "global_start_time": rt(0.0, fps_f),
        "tracks": {
            "OTIO_SCHEMA": "Stack.1",
            "name": seq.name,
            "children": otio_tracks,
            "markers": otio_markers
        },
        "metadata": {
            "ovp": {
                "schemaVersion": project.schema_version,
                "projectId": project.project_id,
                "width": seq.width,
                "height": seq.height,
                "fps": seq.fps
            }
        }
    });

    let pretty = serde_json::to_string_pretty(&doc)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    Ok((pretty + "\n", report))
}

/// Import an OpenTimelineIO `.otio` JSON document into a valid OVP v4 `Project` + explicit `LossReport`.
pub fn import_otio(
    otio_json: &str,
    media_search_dir: Option<&Path>,
) -> OvpResult<(Project, LossReport)> {
    let doc: Value = serde_json::from_str(otio_json)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("OTIO JSON parse: {e}")))?;
    let name = doc
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported OTIO")
        .to_string();
    let fps_rate = doc
        .pointer("/global_start_time/rate")
        .and_then(Value::as_f64)
        .unwrap_or(24.0);
    let fps = if (fps_rate - 23.976).abs() < 0.01 {
        WireRational::from_reduced(24000, 1001)
    } else if (fps_rate - 29.97).abs() < 0.01 {
        WireRational::from_reduced(30000, 1001)
    } else {
        WireRational::from_reduced(fps_rate.round().max(1.0) as i64, 1)
    };
    let fps = serde_json::from_value::<WireRational>(doc["metadata"]["ovp"]["fps"].clone())
        .ok()
        .filter(|w| {
            Rational::from_wire_positive(*w).is_ok()
                && (w.n as f64 / w.d as f64 - fps_rate).abs() < 1e-7
        })
        .unwrap_or(fps);
    let width = doc
        .pointer("/metadata/ovp/width")
        .and_then(Value::as_i64)
        .unwrap_or(1920);
    let height = doc
        .pointer("/metadata/ovp/height")
        .and_then(Value::as_i64)
        .unwrap_or(1080);

    let mut report = LossReport::new("otio", "import");
    let mut assets = BTreeMap::new();
    let mut tracks = BTreeMap::new();
    let mut track_order = Vec::new();
    let mut clips = BTreeMap::new();
    let mut transitions = BTreeMap::new();
    let mut markers = BTreeMap::new();

    if let Some(m_arr) = doc.pointer("/tracks/markers").and_then(Value::as_array) {
        for (i, m) in m_arr.iter().enumerate() {
            let label = m
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("Marker")
                .to_string();
            let frame = m
                .pointer("/marked_range/start_time/value")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .round() as i64;
            let len = m
                .pointer("/marked_range/duration/value")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .round()
                .max(0.0) as i64;
            markers.insert(
                format!("m_{}", i + 1),
                Marker {
                    label,
                    kind: MarkerKind::Note,
                    frame: frame.max(0),
                    length: len,
                },
            );
            report.preserved_markers += 1;
        }
    }

    let mut asset_by_url = BTreeMap::<std::path::PathBuf, String>::new();
    let mut styles = BTreeMap::new();

    if let Some(tr_arr) = doc.pointer("/tracks/children").and_then(Value::as_array) {
        for (ti, tr_v) in tr_arr.iter().enumerate() {
            let is_audio = tr_v
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("Video")
                .eq_ignore_ascii_case("audio");
            let tid = format!("{}{}", if is_audio { "a" } else { "v" }, ti + 1);
            let tname = tr_v
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&tid)
                .to_string();
            track_order.push(tid.clone());
            tracks.insert(
                tid.clone(),
                Track {
                    name: if tname.is_empty() { tid.clone() } else { tname },
                    kind: if is_audio {
                        TrackKind::Audio
                    } else {
                        TrackKind::Video
                    },
                    locked: tr_v
                        .pointer("/metadata/ovp/locked")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    enabled: tr_v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                    mix: if is_audio {
                        Some(
                            serde_json::from_value(tr_v["metadata"]["ovp"]["mix"].clone())
                                .unwrap_or(ovp_format::TrackMix {
                                    gain_db: 0.0,
                                    pan: 0.0,
                                }),
                        )
                    } else {
                        None
                    },
                    extensions: None,
                },
            );
            report.preserved_tracks += 1;

            let mut cursor: i64 = 0;
            let mut last_clip_id: Option<String> = None;
            let mut pending_trans: Option<(String, i64, i64, String, Value)> = None;

            if let Some(ch_arr) = tr_v.get("children").and_then(Value::as_array) {
                for (ci, item) in ch_arr.iter().enumerate() {
                    let schema = item
                        .get("OTIO_SCHEMA")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if schema.starts_with("Gap") {
                        let d_val = item
                            .pointer("/source_range/duration/value")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0);
                        let d_rate = item
                            .pointer("/source_range/duration/rate")
                            .and_then(Value::as_f64)
                            .unwrap_or(fps_rate);
                        let scaled = (d_val / d_rate)
                            * if is_audio {
                                AUDIO_RATE as f64
                            } else {
                                fps_rate
                            };
                        if d_rate <= 0.
                            || !scaled.is_finite()
                            || !(0.0..=9_007_199_254_740_991.0).contains(&scaled)
                        {
                            return Err(OvpError::new(
                                ErrorCode::NumberRange,
                                "OTIO gap exceeds range",
                            ));
                        }
                        let units = scaled.round() as i64;
                        cursor = cursor.checked_add(units.max(0)).ok_or_else(|| {
                            OvpError::new(ErrorCode::NumberRange, "OTIO gap exceeds range")
                        })?;
                    } else if schema.starts_with("Transition") {
                        let before = item
                            .pointer("/in_offset/value")
                            .and_then(Value::as_f64)
                            .unwrap_or(4.0)
                            .round()
                            .max(1.0) as i64;
                        let after = item
                            .pointer("/out_offset/value")
                            .and_then(Value::as_f64)
                            .unwrap_or(4.0)
                            .round()
                            .max(1.0) as i64;
                        if let Some(ref left_id) = last_clip_id {
                            pending_trans = Some((
                                left_id.clone(),
                                before,
                                after,
                                format!("tr_{ti}_{ci}"),
                                item.clone(),
                            ));
                        } else {
                            report.add_loss(
                                "dropped",
                                &format!("tr_{ti}_{ci}"),
                                "transition.orphan",
                                "OTIO transition without a preceding clip; omitted",
                            );
                        }
                    } else if schema.starts_with("Clip") {
                        let cid = format!("{tid}_c{}", ci + 1);
                        let cname = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(&cid)
                            .to_string();
                        let s_val = item
                            .pointer("/source_range/start_time/value")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0);
                        let s_rate = item
                            .pointer("/source_range/start_time/rate")
                            .and_then(Value::as_f64)
                            .unwrap_or(fps_rate);
                        let d_val = item
                            .pointer("/source_range/duration/value")
                            .and_then(Value::as_f64)
                            .unwrap_or(24.0);
                        let d_rate = item
                            .pointer("/source_range/duration/rate")
                            .and_then(Value::as_f64)
                            .unwrap_or(fps_rate);
                        let len_units = if is_audio {
                            ((d_val / d_rate.max(1.0)) * AUDIO_RATE as f64)
                                .round()
                                .max(1.0) as i64
                        } else {
                            ((d_val / d_rate.max(1.0)) * fps_rate).round().max(1.0) as i64
                        };
                        let src_in_sec = (s_val / s_rate.max(1.0)).max(0.0);
                        let meta = &item["metadata"]["ovp"];
                        let one = WireRational::from_reduced(1, 1);
                        let zero = WireRational::from_reduced(0, 1);
                        // Respect edits in another host, even when it retains old metadata.
                        let trim = if let Some(w) =
                            serde_json::from_value::<WireRational>(meta["sourceIn"].clone())
                                .ok()
                                .filter(|w| {
                                    Rational::from_wire_nonneg(*w).is_ok()
                                        && (w.n as f64 / w.d as f64 - src_in_sec).abs() < 1e-10
                                }) {
                            w
                        } else if s_val.fract() == 0.0
                            && s_val >= 0.0
                            && (s_rate - fps_rate).abs() < 1e-7
                        {
                            Rational::new((s_val as i64 as i128) * fps.d as i128, fps.n as i128)?
                                .to_wire_nonneg()?
                        } else if s_rate.fract() == 0.0
                            && s_rate >= 1.0
                            && s_val.fract() == 0.0
                            && s_val >= 0.0
                        {
                            Rational::new(s_val as i128, s_rate as i128)?.to_wire_nonneg()?
                        } else {
                            Rational::new((src_in_sec * 1e9).round() as i128, 1_000_000_000)?
                                .to_wire_nonneg()?
                        };
                        let requested_speed =
                            serde_json::from_value::<WireRational>(meta["speed"].clone())
                                .ok()
                                .filter(|w| Rational::from_wire(*w).is_ok())
                                .unwrap_or(one);
                        let key = item["active_media_reference_key"]
                            .as_str()
                            .unwrap_or("DEFAULT_MEDIA");
                        let reference = item["media_references"]
                            .get(key)
                            .unwrap_or(&item["media_reference"]);
                        let url = reference["target_url"].as_str();
                        let hash = reference
                            .pointer("/metadata/ovp/sha256")
                            .and_then(Value::as_str)
                            .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
                        let linked = url.and_then(|uri| {
                            let path =
                                ovp_format::media_path::resolve(media_search_dir?, uri, None)
                                    .ok()?;
                            let aid = match asset_by_url.get(&path) {
                                Some(aid) => aid.clone(),
                                None => {
                                    let probed =
                                        probe_media_asset(&path, uri, Some(&cname)).ok()?;
                                    if !probed.vfr_indices.is_empty()
                                        || hash.is_some_and(|h| h != probed.asset.sha256)
                                    {
                                        return None;
                                    }
                                    let aid = format!("a_imp_{}", assets.len() + 1);
                                    asset_by_url.insert(path, aid.clone());
                                    assets.insert(aid.clone(), probed.asset);
                                    aid
                                }
                            };
                            let asset = assets.get(&aid)?;
                            if hash.is_some_and(|h| h != asset.sha256) {
                                return None;
                            }
                            let sid = asset
                                .streams
                                .iter()
                                .find(|(_, stream)| {
                                    matches!(
                                        (is_audio, stream),
                                        (true, Stream::Audio { .. })
                                            | (false, Stream::Video { .. } | Stream::Still { .. })
                                    )
                                })?
                                .0
                                .clone();
                            Some(ClipSource::Asset {
                                asset_id: aid,
                                stream_id: sid,
                            })
                        });
                        let (source, src_in, speed, extensions) = if let Some(source) = linked {
                            (source, trim, requested_speed, None)
                        } else if reference["generator_kind"] == "OVP.CoreText" && !is_audio {
                            let style_id = format!("style_{cid}");
                            let style =
                                serde_json::from_value(reference["parameters"]["style"].clone())
                                    .map_err(|e| {
                                        OvpError::new(
                                            ErrorCode::SchemaInvalid,
                                            format!("Invalid OTIO title style: {e}"),
                                        )
                                    })?;
                            styles.insert(style_id.clone(), style);
                            let text = reference["parameters"]["text"]
                                .as_str()
                                .unwrap_or(&cname)
                                .to_owned();
                            (ClipSource::Text { text, style_id }, zero, one, None)
                        } else {
                            let brief = url
                                .or_else(|| {
                                    reference
                                        .pointer("/metadata/ovp/placeholder")
                                        .and_then(Value::as_str)
                                })
                                .filter(|u| !u.is_empty())
                                .unwrap_or(if cname.is_empty() { &cid } else { &cname });
                            report.add_loss(
                                "warning",
                                &cid,
                                "media.relinkRequired",
                                format!("Offline media, select a local file to relink: {brief}"),
                            );
                            let mut info = crate::relink::offline_info(trim, hash);
                            if requested_speed != one {
                                if let Some(m) =
                                    info.as_mut().and_then(|ext| ext.get_mut("studio.relink"))
                                {
                                    m.insert("speed".into(), json!(requested_speed));
                                }
                            }
                            (
                                ClipSource::Placeholder {
                                    brief: brief.to_owned(),
                                    media_kind: if is_audio {
                                        PlaceholderKind::Audio
                                    } else {
                                        PlaceholderKind::Video
                                    },
                                },
                                zero,
                                one,
                                info,
                            )
                        };
                        let mut effects = BTreeMap::new();
                        let mut effect_order = vec![];
                        for effect in item["effects"].as_array().into_iter().flatten() {
                            let eid = effect["name"].as_str().unwrap_or_default();
                            if let Ok(fx) = serde_json::from_value::<ovp_format::Effect>(
                                effect["metadata"]["ovp"]["effect"].clone(),
                            ) {
                                if effect["effect_name"] == fx.effect_type
                                    && !effects.contains_key(eid)
                                {
                                    effects.insert(eid.to_owned(), fx);
                                    effect_order.push(eid.to_owned());
                                    continue;
                                }
                            }
                            report.add_loss(
                                "dropped",
                                &cid,
                                "clip.effect",
                                format!("Unsupported OTIO effect {eid}"),
                            );
                        }
                        clips.insert(
                            cid.clone(),
                            Clip {
                                name: if cname.is_empty() { cid.clone() } else { cname },
                                track_id: tid.clone(),
                                source,
                                start: cursor,
                                length: len_units,
                                source_in: src_in,
                                speed,
                                enabled: item
                                    .get("enabled")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(true),
                                effects,
                                effect_order,
                                link_group: meta["linkGroup"].as_str().map(str::to_owned),
                                extensions,
                                fades: serde_json::from_value(meta["fades"].clone()).ok(),
                            },
                        );
                        report.preserved_clips += 1;

                        if let Some((left_id, before, after, tr_id, titem)) = pending_trans.take() {
                            let left_len = clips.get(&left_id).map(|c| c.length).unwrap_or(0);
                            if before <= left_len && after <= len_units {
                                // Restore OVP video mix envelopes from metadata; an
                                // envelope present but unusable is reported, never
                                // silently kept or mislabeled.
                                let envelope = serde_json::from_value::<ovp_format::MixEnvelope>(
                                    titem["metadata"]["ovp"]["envelope"].clone(),
                                )
                                .ok()
                                .filter(|e| {
                                    !is_audio
                                        && ovp_format::is_valid_id(&e.id)
                                        && e.weights.iter().all(|w| *w <= 10000)
                                        && e.version == 1
                                        && (2..=256).contains(&e.weights.len())
                                        && e.weights.first() == Some(&0)
                                        && e.weights.last() == Some(&10000)
                                });
                                let spatial =
                                    if !is_audio && titem["transition_type"] == "OVP_Spatial" {
                                        serde_json::from_value::<ovp_format::SpatialTransition>(
                                            titem["metadata"]["ovp"]["kind"]["spatial"].clone(),
                                        )
                                        .ok()
                                    } else {
                                        None
                                    };
                                let lost_spatial =
                                    spatial.is_none() && titem["transition_type"] == "OVP_Spatial";
                                if lost_spatial {
                                    report.add_loss(
                                        "dropped",
                                        &tr_id,
                                        "transition.spatial",
                                        "Invalid OVP transition. Used the default mix.",
                                    );
                                }
                                let lost = envelope.is_none()
                                    && (titem["transition_type"] == "OVP_Envelope"
                                        || !titem["metadata"]["ovp"]["envelope"].is_null());
                                if lost {
                                    report.add_loss(
                                        "dropped",
                                        &tr_id,
                                        "transition.envelope",
                                        "Missing or invalid video envelope. Used the default transition for this track.",
                                    );
                                }
                                transitions.insert(
                                    tr_id,
                                    Transition {
                                        kind: match envelope {
                                            _ if spatial.is_some() => {
                                                TransitionKind::Spatial(spatial.unwrap())
                                            }
                                            Some(e) if !is_audio => TransitionKind::Envelope(e),
                                            _ => {
                                                if is_audio {
                                                    TransitionKind::EqualPower
                                                } else {
                                                    TransitionKind::Dissolve
                                                }
                                            }
                                        },
                                        left: left_id,
                                        right: cid.clone(),
                                        before,
                                        after,
                                    },
                                );
                                if !lost && !lost_spatial {
                                    report.preserved_transitions += 1;
                                }
                            } else {
                                report.add_loss(
                                    "dropped",
                                    &tr_id,
                                    "transition.handles",
                                    "Transition exceeded clip duration on import",
                                );
                            }
                        }

                        cursor = cursor.checked_add(len_units).ok_or_else(|| {
                            OvpError::new(ErrorCode::NumberRange, "OTIO clip exceeds range")
                        })?;
                        last_clip_id = Some(cid);
                    }
                }
                if let Some((_, _, _, tr_id, _)) = pending_trans.take() {
                    report.add_loss(
                        "dropped",
                        &tr_id,
                        "transition.orphan",
                        "OTIO transition without a following clip; omitted",
                    );
                }
            }
        }
    }

    let proj = Project {
        format: "ovp".into(),
        schema_version: V5_SCHEMA_VERSION.into(),
        project_id: "otio_import".into(),
        revision: 0,
        name,
        blend_space: BlendSpace::Linear,
        audio_rate: AUDIO_RATE,
        color: ColorConfig::Sdr {
            working: "linear-rec709".into(),
            view: SdrView::Rec709Bt1886,
        },
        main_sequence_id: "main".into(),
        assets,
        sequences: BTreeMap::from([(
            "main".into(),
            Sequence {
                name: "Main Timeline".into(),
                fps,
                width,
                height,
                track_order,
                tracks,
                clips,
                markers,
                transitions,
                extensions: None,
            },
        )]),
        styles,
        required_features: vec![],
        extensions: None,
    };
    ovp_domain::validate::validate_snapshot(&proj)?;
    Ok((proj, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_reference_and_exact_trim_survive_offline_import_and_relink() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        let mut project: Project =
            ovp_format::parse_dto(&std::fs::read_to_string(fixture.join("project.json")).unwrap())
                .unwrap();
        let trim = WireRational::from_reduced(1001, 24000);
        project
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .source_in = trim;
        let mut doc: Value =
            serde_json::from_str(&export_otio(&project, "main").unwrap().0).unwrap();
        let item = &mut doc["tracks"]["children"][0]["children"][0];
        item["media_references"]["camera"] = item["media_references"]["DEFAULT_MEDIA"].take();
        item["active_media_reference_key"] = json!("camera");
        let read = |doc: &Value, dir: Option<&Path>| import_otio(&doc.to_string(), dir).unwrap().0;
        let online = read(&doc, Some(&fixture));
        assert_eq!(online.assets.len(), 1);
        let id = "v1_c1";
        assert_eq!(online.sequences["main"].clips[id].source_in, trim);
        let offline = read(&doc, None);
        assert!(offline.assets.is_empty());
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("footage.mov");
        std::fs::copy(fixture.join("media/numbered.mov"), &file).unwrap();
        let relink =
            |p: &Project| crate::relink_transaction(p, "main", "main", id, tmp.path(), &file);
        assert!(
            matches!(relink(&offline).unwrap().operations[1],ovp_format::Operation::ClipReplace{source_in,..} if source_in==trim)
        );
        let item = &mut doc["tracks"]["children"][0]["children"][0];
        item["media_references"]["camera"]["metadata"]["ovp"]["sha256"] = json!("a".repeat(64));
        let mismatch = read(&doc, Some(&fixture));
        assert!(mismatch.assets.is_empty());
        assert_eq!(relink(&mismatch).unwrap_err().code, ErrorCode::HashMismatch);
    }

    fn envelope_project() -> Project {
        let tracks = BTreeMap::from([(
            "v1".to_string(),
            Track {
                name: "V1".into(),
                kind: TrackKind::Video,
                locked: false,
                enabled: true,
                mix: None,
                extensions: None,
            },
        )]);
        let mk = |name: &str, start: i64, len: i64, speed: (i64, i64)| Clip {
            name: name.into(),
            track_id: "v1".into(),
            source: ClipSource::Placeholder {
                brief: name.into(),
                media_kind: PlaceholderKind::Video,
            },
            start,
            length: len,
            source_in: WireRational::from_reduced(0, 1),
            speed: WireRational::from_reduced(speed.0, speed.1),
            enabled: true,
            effects: BTreeMap::new(),
            effect_order: vec![],
            link_group: None,
            extensions: None,
            fades: None,
        };
        Project {
            format: "ovp".into(),
            schema_version: V5_SCHEMA_VERSION.into(),
            project_id: "t".into(),
            revision: 0,
            name: "T".into(),
            blend_space: BlendSpace::Linear,
            audio_rate: AUDIO_RATE,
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
                    fps: WireRational::from_reduced(24, 1),
                    width: 1920,
                    height: 1080,
                    track_order: vec!["v1".into()],
                    tracks,
                    clips: BTreeMap::from([
                        ("c1".into(), mk("A", 0, 48, (1, 1))),
                        ("c2".into(), mk("B", 48, 48, (-1, 1))),
                    ]),
                    markers: BTreeMap::new(),
                    transitions: BTreeMap::from([(
                        "t1".into(),
                        Transition {
                            kind: TransitionKind::Envelope(ovp_format::MixEnvelope {
                                id: "mix1".into(),
                                version: 1,
                                weights: vec![0, 5000, 10000],
                            }),
                            left: "c1".into(),
                            right: "c2".into(),
                            before: 12,
                            after: 12,
                        },
                    )]),
                    extensions: None,
                },
            )]),
            styles: BTreeMap::new(),
            required_features: vec![],
            extensions: None,
        }
    }

    #[test]
    fn envelope_keeps_identity_and_reverse_speed_is_reported() {
        let proj = envelope_project();
        let (s, rep) = export_otio(&proj, "main").unwrap();
        assert!(s.contains("OVP_Envelope"), "envelope type kept:\n{s}");
        assert!(!s.contains("EqualPower"), "never mislabeled:\n{s}");
        assert!(s.contains("mix1") && s.contains("5000"), "weights kept");
        assert!(
            rep.losses
                .iter()
                .any(|l| l.feature == "transition.envelope"),
            "third-party fallback reported: {:?}",
            rep.losses
        );
        assert_eq!(rep.preserved_transitions, 1);
        assert!(
            rep.losses.iter().any(|l| l.feature == "clip.speed"),
            "reverse speed not silent: {:?}",
            rep.losses
        );
        let (re, _) = import_otio(&s, None).unwrap();
        match &re.sequences["main"]
            .transitions
            .values()
            .next()
            .unwrap()
            .kind
        {
            TransitionKind::Envelope(e) => {
                assert_eq!(e.id, "mix1");
                assert_eq!(e.weights, vec![0, 5000, 10000]);
            }
            other => panic!("envelope restored, got {other:?}"),
        }
        // Offline reverse clip keeps 1x playback but stashes the requested
        // speed for relink instead of dropping it.
        let rc = re.sequences["main"]
            .clips
            .values()
            .find(|c| c.name == "B")
            .unwrap();
        assert_eq!(
            rc.extensions.as_ref().unwrap()["studio.relink"]["speed"],
            json!(WireRational::from_reduced(-1, 1)),
            "reverse speed survives import"
        );
    }

    #[test]
    fn gap_duration_overflow_is_structured_error() {
        let doc = json!({
            "OTIO_SCHEMA": "Timeline.1",
            "name": "T",
            "global_start_time": rt(0.0, 24.0),
            "tracks": {
                "OTIO_SCHEMA": "Stack.1",
                "name": "S",
                "children": [{
                    "OTIO_SCHEMA": "Track.1",
                    "name": "V1",
                    "kind": "Video",
                    "children": [{
                        "OTIO_SCHEMA": "Gap.1",
                        "name": "",
                        "source_range": trange(0.0, 1e19, 24.0)
                    }]
                }]
            },
            "metadata": {}
        });
        assert_eq!(
            import_otio(&doc.to_string(), None).unwrap_err().code,
            ErrorCode::NumberRange
        );
    }

    #[test]
    fn orphan_transitions_report_drops() {
        let clip = |name: &str| {
            json!({
                "OTIO_SCHEMA": "Clip.2",
                "name": name,
                "source_range": trange(0.0, 24.0, 24.0),
                "media_references": {"DEFAULT_MEDIA": {"OTIO_SCHEMA": "MissingReference.1", "name": name}},
                "active_media_reference_key": "DEFAULT_MEDIA",
                "effects": [],
                "metadata": {"ovp": {}}
            })
        };
        let tr = json!({
            "OTIO_SCHEMA": "Transition.1",
            "name": "t",
            "transition_type": "SMPTE_Dissolve",
            "in_offset": rt(4.0, 24.0),
            "out_offset": rt(4.0, 24.0),
            "metadata": {"ovp": {}}
        });
        let doc = json!({
            "OTIO_SCHEMA": "Timeline.1",
            "name": "",
            "global_start_time": rt(0.0, 24.0),
            "tracks": {
                "OTIO_SCHEMA": "Stack.1",
                "name": "",
                "children": [{
                    "OTIO_SCHEMA": "Track.1",
                    "name": "",
                    "kind": "Video",
                    "children": [tr.clone(), clip(""), tr.clone()]
                }],
                "markers": [{"OTIO_SCHEMA": "Marker.2", "name": "", "marked_range": trange(0.0, 1.0, 24.0)}]
            },
            "metadata": {}
        });
        let (proj, rep) = import_otio(&doc.to_string(), None).unwrap();
        assert_eq!(proj.name, "Imported OTIO");
        assert_eq!(proj.sequences["main"].tracks["v1"].name, "v1");
        assert_eq!(proj.sequences["main"].clips["v1_c2"].name, "v1_c2");
        assert_eq!(proj.sequences["main"].markers["m_1"].label, "Marker");
        assert_eq!(
            rep.losses
                .iter()
                .filter(|l| l.feature == "transition.orphan")
                .count(),
            2
        );
    }
}
