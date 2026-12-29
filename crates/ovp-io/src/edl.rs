//! CMX 3600 EDL exporter with honest explicit Loss Reports for broadcast & AAF conforming.
//!
//! Conventions (OVP v4 §1.1 acceptance story, §12.4 interchange):
//! * Source frames are floored, never rounded: at 24000/1001 fps one second of
//!   `sourceIn` is source frame 23 (frame 24 starts at 1.001 s). Round-to-nearest
//!   would shift the entire shot, so all conversions use exact integer math.
//! * When the asset carries `source_timecode`, source IN/OUT are expressed in that
//!   timecode (start frame plus offset at the timecode rate); otherwise they count
//!   from zero at the sequence rate.
//! * CMX 3600 has no retime: a non-unity `speed` keeps the timeline extent and is
//!   reported as an approximation.
//! * Dissolves use an outgoing zero-duration C and incoming D sharing an edit number.
//!   The record cut is the beginning of the overlap. The D duration consumes the
//!   matching outgoing handle, avoiding a double-counted record range.

use crate::LossReport;
use ovp_domain::validate::mapped_source_time;
use ovp_format::{ClipSource, ErrorCode, OvpError, OvpResult, Project, TrackKind, TransitionKind};

/// Reel fallback for assets without a reel (or missing assets). `linked_<sha256>`
/// IDs from placeholder relinking share an 8-character prefix, so those key
/// the reel off the hash instead of the colliding prefix.
fn fallback_reel(asset_id: &str) -> String {
    let upper = asset_id.to_uppercase();
    if let Some(hash) = upper.strip_prefix("LINKED_") {
        let tail: String = hash
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(7)
            .collect();
        return format!("L{tail:0<7}");
    }
    format!("{:.8}", upper)
}

fn smpte_tc(frame: i64, nominal_fps: i64) -> String {
    let f = frame.max(0);
    let fps = nominal_fps.max(1);
    let ff = f % fps;
    let total_s = f / fps;
    let ss = total_s % 60;
    let mm = (total_s / 60) % 60;
    let hh = total_s / 3600;
    format!("{hh:02}:{mm:02}:{ss:02}:{ff:02}")
}

/// Export primary video track of an OVP v4 sequence to standard CMX 3600 `.edl` + Loss Report.
pub fn export_cmx3600_edl(project: &Project, sequence_id: &str) -> OvpResult<(String, LossReport)> {
    let seq = project
        .sequences
        .get(sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
    let nominal_fps = (seq.fps.n as f64 / seq.fps.d.max(1) as f64)
        .round()
        .max(1.0) as i64;

    let mut report = LossReport::new("cmx3600-edl", "export");
    let mut edl = String::new();
    edl.push_str(&format!("TITLE: {}\n", project.name.to_uppercase()));
    edl.push_str("FCM: NON-DROP FRAME\n\n");

    let v_tid = seq
        .track_order
        .iter()
        .find(|tid| seq.tracks[*tid].kind == TrackKind::Video);
    let Some(tid) = v_tid else {
        report.add_loss(
            "dropped",
            format!("/sequences/{sequence_id}"),
            "tracks.video",
            "Sequence has no video track; CMX 3600 EDL is empty",
        );
        return Ok((edl, report));
    };
    if !seq.tracks[tid].enabled {
        report.add_loss(
            "warning",
            tid,
            "track.disabled",
            "Primary video track is disabled; exported anyway (CMX 3600 has no enabled flag)",
        );
    }
    report.preserved_tracks = 1;

    for other in &seq.track_order {
        if other == tid {
            continue;
        }
        let feature = match seq.tracks[other].kind {
            TrackKind::Audio => "track.audio",
            TrackKind::Caption => "track.caption",
            TrackKind::Video => "track.video",
        };
        report.add_loss(
            "dropped",
            other,
            feature,
            "CMX 3600 EDL exports the primary V1 cut list only",
        );
    }
    for (mid, m) in &seq.markers {
        report.add_loss(
            "dropped",
            mid,
            "marker",
            format!(
                "Marker '{}' at frame {} omitted; CMX 3600 has no marker events",
                m.label, m.frame
            ),
        );
    }

    let mut reels = std::collections::BTreeMap::new();
    let mut used: std::collections::BTreeSet<String> = project
        .assets
        .values()
        .filter_map(|asset| asset.reel.as_ref().map(|v| v.to_uppercase()))
        .collect();
    for (id, asset) in &project.assets {
        if asset.reel.is_some() {
            continue;
        }
        let mut reel = fallback_reel(id);
        for n in 1u64.. {
            if used.insert(reel.clone()) {
                break;
            }
            reel = ovp_format::sha256_hex(format!("{id}/{n}").as_bytes())[..8].to_ascii_uppercase();
        }
        reels.insert(id, reel);
    }

    let mut lane: Vec<(&String, &ovp_format::Clip)> = seq
        .clips
        .iter()
        .filter(|(_, c)| &c.track_id == tid && c.enabled)
        .collect();
    lane.sort_by_key(|(_, c)| c.start);
    let lane_ids: std::collections::BTreeSet<&String> = lane.iter().map(|(cid, _)| *cid).collect();

    for (cid, _) in seq
        .clips
        .iter()
        .filter(|(_, c)| &c.track_id == tid && !c.enabled)
    {
        report.add_loss(
            "dropped",
            cid,
            "clip.disabled",
            "Disabled clip omitted from the EDL (record gap left unfilled)",
        );
    }

    // One loss per transition kind CMX cannot represent; geometry below only uses dissolves.
    for (tr_id, tr) in &seq.transitions {
        if tr.kind != TransitionKind::Dissolve
            && (lane_ids.contains(&tr.left) || lane_ids.contains(&tr.right))
        {
            report.add_loss(
                "dropped",
                tr_id,
                "transition.kind",
                format!(
                    "Only dissolves are representable in CMX 3600; transition {:?} emitted as a cut",
                    tr.kind
                ),
            );
        }
    }

    // Dissolve partner lookup, restricted to enabled lane clips on both sides.
    let incoming_dissolve = |cid: &String| {
        seq.transitions.values().find(|t| {
            t.kind == TransitionKind::Dissolve && &t.right == cid && lane_ids.contains(&t.left)
        })
    };
    let outgoing_dissolve = |cid: &String| {
        seq.transitions.values().find(|t| {
            t.kind == TransitionKind::Dissolve && &t.left == cid && lane_ids.contains(&t.right)
        })
    };
    for (tr_id, tr) in &seq.transitions {
        if tr.kind != TransitionKind::Dissolve {
            continue;
        }
        let left_in = lane_ids.contains(&tr.left);
        let right_in = lane_ids.contains(&tr.right);
        if (left_in || right_in) && !(left_in && right_in) {
            report.add_loss(
                "approximated",
                tr_id,
                "transition.partner",
                "Dissolve partner is not in the exported lane; emitted as a cut",
            );
        }
    }

    let mut outgoing = std::collections::BTreeMap::new();
    for (i, (cid, clip)) in lane.iter().enumerate() {
        let ev = i + 1;
        let asset = match &clip.source {
            ClipSource::Asset { asset_id, .. } => project.assets.get(asset_id),
            _ => None,
        };
        let reel = match &clip.source {
            ClipSource::Asset { asset_id, .. } => match asset {
                Some(a) => a.reel.clone().unwrap_or_else(|| reels[asset_id].clone()),
                None => {
                    report.add_loss(
                        "warning",
                        *cid,
                        "clip.missingAsset",
                        format!(
                            "Asset '{asset_id}' is not in the project; reel derived from the clip reference"
                        ),
                    );
                    fallback_reel(asset_id)
                }
            },
            ClipSource::Placeholder { .. } => {
                report.add_loss(
                    "warning",
                    *cid,
                    "clip.placeholder",
                    "Unresolved placeholder exported as a BL black slug",
                );
                "BL".into()
            }
            ClipSource::Generator => {
                report.add_loss(
                    "dropped",
                    *cid,
                    "clip.generator",
                    "Motion generator exported as a BL black slug",
                );
                "BL".into()
            }
            ClipSource::Text { .. } => {
                report.add_loss(
                    "dropped",
                    *cid,
                    "clip.text",
                    "Text generator has no CMX 3600 event; exported as a BL black slug, retitle downstream",
                );
                "BL".into()
            }
            ClipSource::Sequence {
                sequence_id: nested,
            } => {
                report.add_loss(
                    "dropped",
                    *cid,
                    "clip.nestedSequence",
                    format!(
                        "Nested sequence '{nested}' cannot flatten into CMX 3600; exported as a BL black slug"
                    ),
                );
                "BL".into()
            }
        };

        // Source timecode base: asset start frame at the timecode rate when available,
        // otherwise zero at the sequence rate.
        let (src_rate_n, src_rate_d, tc_start) = match asset
            .and_then(|a| a.source_timecode.as_ref())
        {
            Some(tc) => {
                if tc.drop_frame {
                    report.add_loss(
                        "warning",
                        *cid,
                        "clip.dropFrame",
                        "Source uses drop-frame counting; timecodes print with colons under FCM: NON-DROP FRAME",
                    );
                }
                (tc.rate.n, tc.rate.d, tc.start_frame)
            }
            None => (seq.fps.n, seq.fps.d, 0),
        };
        let src_fps = (src_rate_n + src_rate_d / 2) / src_rate_d.max(1);
        let has_ramp = clip
            .effects
            .values()
            .any(|fx| fx.enabled && fx.effect_type == "core.timewarp");
        if clip.speed.n != clip.speed.d || has_ramp {
            let mode = match clip.speed.n.cmp(&0) {
                std::cmp::Ordering::Less => "Reverse playback",
                std::cmp::Ordering::Equal => "Freeze frame",
                _ if has_ramp => "Variable speed",
                _ => "Retimed clip",
            };
            report.add_loss(
                "approximated", *cid, "clip.speed",
                format!("{mode} (speed {}/{}) requires manual conform. This event lists the ascending source span and record extent without a playback map.",
                        clip.speed.n, clip.speed.d),
            );
        }

        let mut rec_in_f = clip.start;
        let mut rec_out_f = clip.start + clip.length;

        // Use the same record boundary on both event lines.
        let mut edit_code = "C";
        let mut dur_str = "   ".to_string();
        if let Some(tr) = incoming_dissolve(cid) {
            let dur = tr.before + tr.after;
            if dur < 1 {
                report.add_loss(
                    "warning",
                    *cid,
                    "transition.duration",
                    "Non-positive dissolve duration; emitted as a cut",
                );
            } else {
                if dur > 999 {
                    report.add_loss(
                        "warning",
                        *cid,
                        "transition.duration",
                        format!(
                            "Dissolve duration {dur} exceeds the 3-digit CMX 3600 field; column alignment will shift"
                        ),
                    );
                }
                edit_code = "D";
                dur_str = format!("{dur:03}");
                rec_in_f -= tr.before;
                if let Some((from_reel, from_tc)) = outgoing.remove(&tr.left) {
                    let cut = smpte_tc(rec_in_f, nominal_fps);
                    edl.push_str(&format!(
                        "{ev:03}  {from_reel:<8} V     C        {from_tc} {from_tc} {cut} {cut}\n"
                    ));
                }
                report.preserved_transitions += 1;
            }
        }
        if let Some(tr) = outgoing_dissolve(cid) {
            if tr.before + tr.after >= 1 {
                rec_out_f -= tr.before;
            }
        }

        // Compute source limits after moving the record cut for dissolves.
        // The high endpoint is exclusive. For reverse this is the first
        // displayed source frame plus one, not the first frame itself.
        use ovp_time::Rational;
        let rate = Rational::from_wire_positive(seq.fps)?;
        let source_rate = Rational::new(src_rate_n as i128, src_rate_d as i128)?;
        // The selected stream's start offset shifts every sample once:
        // container time minus offset is stream-local media time.
        let stream_offset = match &clip.source {
            ClipSource::Asset {
                asset_id,
                stream_id,
            } => project
                .assets
                .get(asset_id)
                .and_then(|a| a.streams.get(stream_id))
                .and_then(|s| match s {
                    ovp_format::Stream::Video { start_offset, .. }
                    | ovp_format::Stream::Audio { start_offset, .. } => *start_offset,
                    _ => None,
                })
                .map(Rational::from_wire_nonneg)
                .transpose()?
                .unwrap_or(Rational::ZERO),
            _ => Rational::ZERO,
        };
        let source_frame = |offset: i64| -> OvpResult<i64> {
            let t = mapped_source_time(clip, offset, rate)?.checked_sub(stream_offset)?;
            let frames = t.checked_mul(source_rate)?.floor_i64()?;
            tc_start
                .checked_add(frames)
                .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "Source timecode overflow"))
        };
        let first = rec_in_f - clip.start;
        let end = rec_out_f - clip.start;
        let head = source_frame(first)?;
        let (mut src_in_f, mut src_out_f) = if end <= first {
            (head, head)
        } else if clip.speed.n <= 0 {
            let tail = source_frame(end - 1)?;
            (
                tail,
                head.checked_add(1).ok_or_else(|| {
                    OvpError::new(ErrorCode::NumberRange, "Source timecode overflow")
                })?,
            )
        } else {
            let mut out = source_frame(end)?;
            if clip.speed.n != clip.speed.d || has_ramp {
                let last = source_frame(end - 1)?;
                out = out.max(last.checked_add(1).ok_or_else(|| {
                    OvpError::new(ErrorCode::NumberRange, "Source timecode overflow")
                })?);
            }
            (head, out)
        };
        if src_in_f < 0 {
            report.add_loss(
                "approximated",
                *cid,
                "clip.sourceIn",
                "Source handle before zero clamped for CMX 3600",
            );
            src_in_f = 0;
            src_out_f = src_out_f.max(0);
        }
        if rec_out_f != clip.start + clip.length
            || outgoing_dissolve(cid).is_some_and(|tr| tr.after > 0)
        {
            outgoing.insert((*cid).clone(), (reel.clone(), smpte_tc(src_out_f, src_fps)));
        }

        edl.push_str(&format!(
            "{ev:03}  {reel:<8} V     {edit_code:<4} {dur_str} {} {} {} {}\n",
            smpte_tc(src_in_f, src_fps),
            smpte_tc(src_out_f, src_fps),
            smpte_tc(rec_in_f, nominal_fps),
            smpte_tc(rec_out_f, nominal_fps),
        ));
        edl.push_str(&format!("* FROM CLIP NAME: {}\n\n", clip.name));
        if !clip.effects.is_empty() {
            report.add_loss(
                "dropped",
                *cid,
                "clip.effects",
                "CMX 3600 EDL does not carry linear color/transform/crop effects",
            );
        }
        if clip.fades.is_some() {
            report.add_loss(
                "dropped",
                *cid,
                "clip.fades",
                "Clip head/tail fades omitted; CMX 3600 has no fade event",
            );
        }
        if clip.link_group.is_some() {
            report.add_loss(
                "warning",
                *cid,
                "clip.linkGroup",
                "Link group metadata omitted (no CMX 3600 representation); manage A/V sync downstream",
            );
        }
        report.preserved_clips += 1;
    }

    Ok((edl, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::{
        Asset, BlendSpace, Clip, ClipSource, ColorConfig, Marker, MarkerKind, PlaceholderKind,
        Provenance, ProvenanceOrigin, SdrView, Sequence, SourceTimecode, Stream, Track, TrackKind,
        Transition, TransitionKind, SCHEMA_VERSION,
    };
    use ovp_time::WireRational;
    use std::collections::BTreeMap;

    const FPS_N: i64 = 24000;
    const FPS_D: i64 = 1001;

    fn streams() -> BTreeMap<String, Stream> {
        BTreeMap::from([(
            "picture".to_string(),
            Stream::Video {
                index: 0,
                time_base: WireRational::from_reduced(1001, 24000),
                duration: WireRational::from_reduced(100, 1),
                width: 320,
                height: 180,
                nominal_fps: WireRational::from_reduced(FPS_N, FPS_D),
                cadence: ovp_format::Cadence::Cfr,
                color: "bt709/rgb/full".to_string(),
                start_offset: None,
                index_hash: None,
                conform: None,
            },
        )])
    }

    fn asset(id: &str, reel: Option<&str>, tc: Option<SourceTimecode>) -> (String, Asset) {
        (
            id.to_string(),
            Asset {
                name: id.to_string(),
                uri: format!("media/{id}.mov"),
                sha256: "ab".repeat(32),
                streams: streams(),
                provenance: Provenance {
                    origin: ProvenanceOrigin::Import,
                    parents: vec![],
                    recipe_hash: None,
                    provider: None,
                    model: None,
                    take: None,
                },
                extensions: None,
                reel: reel.map(str::to_string),
                source_timecode: tc,
                fingerprint: None,
                essence_hash: None,
            },
        )
    }

    fn clip(
        name: &str,
        track: &str,
        source: ClipSource,
        start: i64,
        length: i64,
        source_in: (i64, i64),
        speed: (i64, i64),
    ) -> Clip {
        Clip {
            name: name.to_string(),
            track_id: track.to_string(),
            source,
            start,
            length,
            source_in: WireRational::from_reduced(source_in.0, source_in.1),
            speed: WireRational::from_reduced(speed.0, speed.1),
            enabled: true,
            effects: BTreeMap::new(),
            effect_order: vec![],
            link_group: None,
            extensions: None,
            fades: None,
        }
    }

    fn asset_src(id: &str) -> ClipSource {
        ClipSource::Asset {
            asset_id: id.to_string(),
            stream_id: "picture".to_string(),
        }
    }

    fn track(name: &str, kind: TrackKind) -> Track {
        Track {
            name: name.to_string(),
            kind,
            locked: false,
            enabled: true,
            mix: None,
            extensions: None,
        }
    }

    fn project(
        assets: Vec<(String, Asset)>,
        tracks: Vec<(String, Track)>,
        clips: Vec<(String, Clip)>,
        transitions: Vec<(String, Transition)>,
        markers: Vec<(String, Marker)>,
    ) -> Project {
        let track_order = tracks.iter().map(|(id, _)| id.clone()).collect();
        Project {
            format: "ovp".to_string(),
            schema_version: SCHEMA_VERSION.to_string(),
            project_id: "edl-test".to_string(),
            revision: 0,
            name: "EDL Test".to_string(),
            blend_space: BlendSpace::Linear,
            audio_rate: 48000,
            color: ColorConfig::Sdr {
                working: "linear-rec709".to_string(),
                view: SdrView::Rec709Bt1886,
            },
            main_sequence_id: "main".to_string(),
            assets: assets.into_iter().collect(),
            sequences: BTreeMap::from([(
                "main".to_string(),
                Sequence {
                    name: "Main".to_string(),
                    fps: WireRational::from_reduced(FPS_N, FPS_D),
                    width: 320,
                    height: 180,
                    track_order,
                    tracks: tracks.into_iter().collect(),
                    clips: clips.into_iter().collect(),
                    markers: markers.into_iter().collect(),
                    transitions: transitions.into_iter().collect(),
                    extensions: None,
                },
            )]),
            styles: BTreeMap::new(),
            required_features: vec![],
            extensions: None,
        }
    }

    fn basic_project() -> Project {
        project(
            vec![asset("roll", None, None)],
            vec![("v1".to_string(), track("Picture", TrackKind::Video))],
            vec![(
                "opening".to_string(),
                clip("Opening", "v1", asset_src("roll"), 0, 144, (1, 1), (1, 1)),
            )],
            vec![],
            vec![],
        )
    }

    #[test]
    fn source_in_floors_instead_of_rounding() {
        // V4 §1.1: at 24000/1001 fps, 1 s of sourceIn is frame 23, not 24.
        let (edl, rep) = export_cmx3600_edl(&basic_project(), "main").unwrap();
        let line = edl.lines().find(|l| l.starts_with("001 ")).unwrap();
        assert!(
            line.contains("00:00:00:23 00:00:06:23 00:00:00:00 00:00:06:00"),
            "floored source/record timecodes, got: {line}"
        );
        assert!(
            rep.losses.is_empty(),
            "clean cut reports no losses: {:?}",
            rep.losses
        );
        assert_eq!(rep.preserved_clips, 1);
    }

    #[test]
    fn source_timecode_offsets_source_in_out() {
        let tc = SourceTimecode {
            start_frame: 86400,
            rate: WireRational::from_reduced(FPS_N, FPS_D),
            drop_frame: false,
        };
        let proj = project(
            vec![asset("roll", Some("REEL01"), Some(tc))],
            vec![("v1".to_string(), track("Picture", TrackKind::Video))],
            vec![(
                "opening".to_string(),
                clip("Opening", "v1", asset_src("roll"), 0, 144, (1, 1), (1, 1)),
            )],
            vec![],
            vec![],
        );
        let (edl, _) = export_cmx3600_edl(&proj, "main").unwrap();
        let line = edl.lines().find(|l| l.starts_with("001 ")).unwrap();
        assert!(line.contains("REEL01"), "asset reel used, got: {line}");
        assert!(
            line.contains("01:00:00:23 01:00:06:23"),
            "source timecode offset applied, got: {line}"
        );
    }

    #[test]
    fn stream_start_offset_shifts_source_in_out_once_with_timecode() {
        let tc = SourceTimecode {
            start_frame: 86400,
            rate: WireRational::from_reduced(FPS_N, FPS_D),
            drop_frame: false,
        };
        let (id, mut asset_entry) = asset("roll", Some("REEL01"), Some(tc));
        if let Some(Stream::Video { start_offset, .. }) = asset_entry.streams.get_mut("picture") {
            *start_offset = Some(WireRational::from_reduced(1, 1));
        }
        // Decoy: an unselected stream offset must not leak into the export.
        asset_entry.streams.insert(
            "other".to_string(),
            Stream::Video {
                index: 1,
                time_base: WireRational::from_reduced(1001, 24000),
                duration: WireRational::from_reduced(100, 1),
                width: 320,
                height: 180,
                nominal_fps: WireRational::from_reduced(FPS_N, FPS_D),
                cadence: ovp_format::Cadence::Cfr,
                color: "bt709/rgb/full".to_string(),
                start_offset: Some(WireRational::from_reduced(5, 1)),
                index_hash: None,
                conform: None,
            },
        );
        let proj = project(
            vec![(id, asset_entry)],
            vec![("v1".to_string(), track("Picture", TrackKind::Video))],
            vec![(
                "opening".to_string(),
                clip("Opening", "v1", asset_src("roll"), 0, 144, (1, 1), (1, 1)),
            )],
            vec![],
            vec![],
        );
        let (edl, _) = export_cmx3600_edl(&proj, "main").unwrap();
        let line = edl.lines().find(|l| l.starts_with("001 ")).unwrap();
        assert!(
            line.contains("01:00:00:00 01:00:06:00 00:00:00:00 00:00:06:00"),
            "selected 1 s stream offset applied once with timecode, got: {line}"
        );
    }

    #[test]
    fn retime_keeps_extent_and_reports_approximation() {
        let mut proj = basic_project();
        proj.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .speed = WireRational::from_reduced(2, 1);
        let (edl, rep) = export_cmx3600_edl(&proj, "main").unwrap();
        let loss = rep
            .losses
            .iter()
            .find(|l| l.feature == "clip.speed")
            .unwrap();
        assert_eq!(loss.severity, "approximated");
        let line = edl.lines().find(|l| l.starts_with("001 ")).unwrap();
        assert!(
            line.contains("00:00:00:23 00:00:12:23 00:00:00:00 00:00:06:00"),
            "timeline extent retained without retime, got: {line}"
        );
    }

    #[test]
    fn reverse_lists_ascending_sampled_span_with_direction() {
        let proj = project(
            vec![asset("roll", None, None)],
            vec![("v1".to_string(), track("Picture", TrackKind::Video))],
            vec![(
                "opening".to_string(),
                clip("Opening", "v1", asset_src("roll"), 0, 48, (10, 1), (-1, 1)),
            )],
            vec![],
            vec![],
        );
        let (edl, rep) = export_cmx3600_edl(&proj, "main").unwrap();
        let line = edl.lines().find(|l| l.starts_with("001 ")).unwrap();
        assert!(
            line.contains("00:00:08:00 00:00:10:00 00:00:00:00 00:00:02:00"),
            "ascending sampled span, got: {line}"
        );
        let loss = rep
            .losses
            .iter()
            .find(|l| l.feature == "clip.speed")
            .unwrap();
        assert!(
            loss.detail.contains("Reverse"),
            "direction named: {}",
            loss.detail
        );
    }

    #[test]
    fn freeze_lists_single_held_frame_with_direction() {
        let proj = project(
            vec![asset("roll", None, None)],
            vec![("v1".to_string(), track("Picture", TrackKind::Video))],
            vec![(
                "held".to_string(),
                clip("Held", "v1", asset_src("roll"), 0, 48, (10, 1), (0, 1)),
            )],
            vec![],
            vec![],
        );
        let (edl, rep) = export_cmx3600_edl(&proj, "main").unwrap();
        let line = edl.lines().find(|l| l.starts_with("001 ")).unwrap();
        assert!(
            line.contains("00:00:09:23 00:00:10:00"),
            "single held frame, got: {line}"
        );
        let loss = rep
            .losses
            .iter()
            .find(|l| l.feature == "clip.speed")
            .unwrap();
        assert!(
            loss.detail.contains("Freeze"),
            "direction named: {}",
            loss.detail
        );
    }

    #[test]
    fn dissolve_overlaps_both_events_in_record() {
        let proj = project(
            vec![asset("roll", None, None)],
            vec![("v1".to_string(), track("Picture", TrackKind::Video))],
            vec![
                (
                    "c1".to_string(),
                    clip("First", "v1", asset_src("roll"), 0, 48, (0, 1), (1, 1)),
                ),
                (
                    "c2".to_string(),
                    clip("Second", "v1", asset_src("roll"), 48, 24, (1, 1), (1, 1)),
                ),
            ],
            vec![(
                "t1".to_string(),
                Transition {
                    kind: TransitionKind::Dissolve,
                    left: "c1".to_string(),
                    right: "c2".to_string(),
                    before: 12,
                    after: 12,
                },
            )],
            vec![],
        );
        let (edl, rep) = export_cmx3600_edl(&proj, "main").unwrap();
        assert_eq!(rep.preserved_transitions, 1);
        let e1 = edl.lines().find(|l| l.starts_with("001 ")).unwrap();
        let pair: Vec<_> = edl.lines().filter(|l| l.starts_with("002 ")).collect();
        assert_eq!(pair.len(), 2);
        assert!(
            pair[0].contains(" C ")
                && pair[0].ends_with("00:00:01:12 00:00:01:12 00:00:01:12 00:00:01:12")
        );
        let e2 = pair[1];
        assert!(
            e1.contains("00:00:00:00 00:00:01:12 00:00:00:00 00:00:01:12"),
            "outgoing event ends at start of dissolve, got: {e1}"
        );
        assert!(
            e2.contains("D    024 00:00:00:11 00:00:01:23 00:00:01:12 00:00:03:00"),
            "incoming D overlaps the cut, got: {e2}"
        );
    }

    #[test]
    fn non_dissolve_transition_emits_cut_with_loss() {
        let mut proj = project(
            vec![asset("roll", None, None)],
            vec![("v1".to_string(), track("Picture", TrackKind::Video))],
            vec![
                (
                    "c1".to_string(),
                    clip("First", "v1", asset_src("roll"), 0, 48, (0, 1), (1, 1)),
                ),
                (
                    "c2".to_string(),
                    clip("Second", "v1", asset_src("roll"), 48, 24, (0, 1), (1, 1)),
                ),
            ],
            vec![(
                "t1".to_string(),
                Transition {
                    kind: TransitionKind::EqualPower,
                    left: "c1".to_string(),
                    right: "c2".to_string(),
                    before: 12,
                    after: 12,
                },
            )],
            vec![],
        );
        // EqualPower is audio-only; on a valid project this never reaches the EDL,
        // but a hand-built one must degrade to a cut, never a malformed D line.
        let (edl, rep) = export_cmx3600_edl(&proj, "main").unwrap();
        assert!(
            rep.losses
                .iter()
                .any(|l| l.feature == "transition.kind" && l.severity == "dropped"),
            "kind loss reported: {:?}",
            rep.losses
        );
        assert!(!edl.contains(" D "), "no dissolve line emitted:\n{edl}");
        proj.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("c1")
            .unwrap()
            .enabled = false;
        let (_, rep) = export_cmx3600_edl(&proj, "main").unwrap();
        assert!(
            rep.losses.iter().any(|l| l.feature == "clip.disabled"),
            "disabled clip reported: {:?}",
            rep.losses
        );
    }

    #[test]
    fn unsupported_tracks_markers_and_clips_are_reported() {
        let mut c = clip(
            "Placeholder",
            "v1",
            ClipSource::Placeholder {
                brief: "missing".to_string(),
                media_kind: PlaceholderKind::Video,
            },
            0,
            24,
            (0, 1),
            (1, 1),
        );
        c.link_group = Some("lg".to_string());
        c.fades = Some(ovp_format::ClipFades {
            head: Some(2),
            tail: None,
        });
        c.effects = BTreeMap::from([(
            "fx".to_string(),
            ovp_format::Effect {
                effect_type: "color.grade".to_string(),
                version: "1".to_string(),
                enabled: true,
                params: BTreeMap::new(),
                package_hash: None,
            },
        )]);
        c.effect_order = vec!["fx".to_string()];
        let proj = project(
            vec![asset("roll", None, None)],
            vec![
                ("v1".to_string(), track("Picture", TrackKind::Video)),
                ("a1".to_string(), track("Sound", TrackKind::Audio)),
                ("cc".to_string(), track("Caps", TrackKind::Caption)),
            ],
            vec![
                ("c1".to_string(), c),
                (
                    "c2".to_string(),
                    clip(
                        "Title",
                        "v1",
                        ClipSource::Text {
                            text: "Hi".to_string(),
                            style_id: "s".to_string(),
                        },
                        24,
                        24,
                        (0, 1),
                        (1, 1),
                    ),
                ),
            ],
            vec![],
            vec![(
                "m1".to_string(),
                Marker {
                    label: "Beat".to_string(),
                    kind: MarkerKind::Note,
                    frame: 10,
                    length: 0,
                },
            )],
        );
        let (edl, rep) = export_cmx3600_edl(&proj, "main").unwrap();
        for feature in [
            "track.audio",
            "track.caption",
            "marker",
            "clip.placeholder",
            "clip.text",
            "clip.effects",
            "clip.fades",
            "clip.linkGroup",
        ] {
            assert!(
                rep.losses.iter().any(|l| l.feature == feature),
                "missing loss {feature}: {:?}",
                rep.losses
                    .iter()
                    .map(|l| (l.severity.clone(), l.feature.clone()))
                    .collect::<Vec<_>>()
            );
        }
        assert!(
            edl.contains("BL"),
            "unsupported sources fall back to black:\n{edl}"
        );
        assert_eq!(rep.preserved_clips, 2);
    }

    #[test]
    fn linked_fallback_reels_are_distinct() {
        let proj = project(
            vec![
                asset(&format!("linked_{}", "a".repeat(64)), None, None),
                asset(
                    &format!("linked_{}", format!("{}b", "a".repeat(63))),
                    None,
                    None,
                ),
            ],
            vec![("v1".to_string(), track("Picture", TrackKind::Video))],
            vec![
                (
                    "c1".to_string(),
                    clip(
                        "First",
                        "v1",
                        asset_src(&format!("linked_{}", "a".repeat(64))),
                        0,
                        24,
                        (0, 1),
                        (1, 1),
                    ),
                ),
                (
                    "c2".to_string(),
                    clip(
                        "Second",
                        "v1",
                        asset_src(&format!("linked_{}", format!("{}b", "a".repeat(63)))),
                        24,
                        24,
                        (0, 1),
                        (1, 1),
                    ),
                ),
            ],
            vec![],
            vec![],
        );
        let (edl, _) = export_cmx3600_edl(&proj, "main").unwrap();
        let reels: Vec<_> = edl
            .lines()
            .filter(|l| l.starts_with("001 ") || l.starts_with("002 "))
            .map(|l| l.split_whitespace().nth(1).unwrap().to_string())
            .collect();
        assert_eq!(reels.len(), 2);
        assert_ne!(reels[0], reels[1], "linked reels collide:\n{edl}");
    }
}
