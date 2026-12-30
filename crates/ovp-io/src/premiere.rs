//! Premiere project import. All paths from the document stay inert until explicit relink.
use crate::{relink::offline_info, LossReport};
use ovp_format::{
    BlendSpace, Clip, ClipSource, ColorConfig, ErrorCode, Marker, MarkerKind, OvpError, OvpResult,
    PlaceholderKind, Project, SdrView, Sequence, Track, TrackKind, TrackMix, V5_SCHEMA_VERSION,
};
use ovp_time::{Rational, WireRational, AUDIO_RATE};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

// Premiere and craft-prproj use the same fixed tick rate, even for fractional picture rates.
const TICKS: i128 = 254_016_000_000;

fn seconds(ticks: i64) -> OvpResult<Rational> {
    Ok(Rational::new(i128::from(ticks), TICKS)?)
}

// Round absolute boundaries once. Adjacent clips share their quantized edge.
fn units(ticks: i64, rate: Rational) -> OvpResult<i64> {
    Ok(seconds(ticks)?
        .checked_mul(rate)?
        .checked_add(Rational::new(1, 2)?)?
        .floor_i64()?)
}

fn label(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() {
        fallback.to_owned()
    } else {
        value.chars().take(4096).collect()
    }
}

fn has_usable_clips(src: &craft_prproj::Sequence) -> bool {
    let fps = src.frame_rate.map_or(Ok(Rational::from_i64(24)), |r| {
        Rational::new(r.num.into(), r.den.into())
    });
    src.tracks.iter().any(|track| {
        let rate = match track.kind.as_str() {
            "video" => match &fps {
                Ok(r) => *r,
                Err(_) => return false,
            },
            "audio" => Rational::from_i64(AUDIO_RATE),
            _ => return false,
        };
        track.items.iter().any(|item| {
            let span = (units(item.start.0, rate), units(item.end.0, rate));
            matches!(span,(Ok(start),Ok(end)) if start>=0 && end>start)
        })
    })
}

// Premiere's reader synthesizes a 1x source range for missing out points.
// Only trust the range if it agrees with the declared playback speed before
// frame quantization. Use the actual OVP duration to preserve the source end.
fn relink_speed(
    item: &craft_prproj::Item,
    kind: TrackKind,
    length: i64,
    rate: Rational,
    path: &str,
    report: &mut LossReport,
) -> OvpResult<Option<WireRational>> {
    let range = i128::from(item.source_out.0) - i128::from(item.source_in.0);
    let duration = i128::from(item.end.0) - i128::from(item.start.0);
    let normal_picture = kind == TrackKind::Video && item.speed == 1.0 && range == duration;
    let expected = duration as f64 * item.speed;
    let retimed = item.speed != 1.0
        && range != duration
        && (range as f64 - expected).abs() <= (expected * 2e-6).max(1.);
    if range > 0 && (normal_picture || retimed) {
        let exact = Rational::new(range, TICKS)?
            .checked_mul(rate)?
            .checked_div(Rational::from_i64(length))?;
        if let Ok(speed) = exact.to_wire_nonneg() {
            // A normal-speed shot can span a fractional number of frames.
            // Only correct rounding that would read past the source end.
            if normal_picture {
                if exact >= Rational::ONE {
                    return Ok(None);
                }
                report.add_loss(
                    "approximated", path, "clip.speed",
                    format!("Frame rounding extended the picture. Adjusted playback to {}/{} to keep the original source out point.", speed.n, speed.d),
                );
            }
            return Ok(Some(speed));
        }
    }
    if item.speed == 1.0 {
        return Ok(None);
    }
    // Never round a fallback speed upward at the end of a recording.
    // craft-prproj already bounds speed to 0.001 through 1000.
    let fallback = Rational::new((item.speed * 1_000_000_000.).floor() as i128, 1_000_000_000)?;
    report.add_loss(
        "approximated",path,"clip.speed",
        "Used the declared playback speed to nine decimal places. Check the source out point after relinking.",
    );
    Ok(Some(fallback.to_wire_nonneg()?))
}

// Assign simultaneous clips to adjacent tracks, returning to the original
// track as soon as it is free. Keep equal-start clips in document order.
fn split_overlaps(
    seq: &mut Sequence,
    tid: &str,
    mut spans: Vec<(String, i64, i64)>,
    sid: &str,
    report: &mut LossReport,
) {
    spans.sort_by_key(|entry| entry.1);
    let mut busy = BTreeSet::<(i64, usize)>::new();
    let mut free = BTreeSet::new();
    let mut extra = 0;
    let mut moved = 0;
    for (cid, start, end) in spans {
        while busy.first().is_some_and(|&(until, _)| until <= start) {
            free.insert(busy.pop_first().unwrap().1);
        }
        let lane = free.pop_first().unwrap_or(busy.len());
        busy.insert((end, lane));
        if lane == 0 {
            continue;
        }
        let spare = format!("{tid}_spare_{lane}");
        if lane > extra {
            let mut track = seq.tracks[tid].clone();
            track.name = label(&format!("{} ({})", track.name, lane + 1), &spare);
            seq.tracks.insert(spare.clone(), track);
            // Called before the next Premiere track is imported.
            seq.track_order.push(spare.clone());
            report.preserved_tracks += 1;
            extra += 1;
        }
        seq.clips.get_mut(&cid).unwrap().track_id = spare;
        moved += 1;
    }
    if moved > 0 {
        report.add_loss("warning",format!("/sequences/{sid}/tracks/{tid}"),"track.overlap",
            format!("Moved {moved} overlapping clips to {extra} additional tracks. Timing and links are unchanged."));
    }
}

fn timeline(
    src: &craft_prproj::Sequence,
    sid: &str,
    report: &mut LossReport,
) -> OvpResult<Sequence> {
    let fps = match src.frame_rate {
        Some(r) => Rational::new(r.num.into(), r.den.into())?.to_wire_nonneg()?,
        None => {
            report.add_loss(
                "approximated",
                sid,
                "sequence.fps",
                "Missing picture rate. Using 24 fps.",
            );
            WireRational::from_reduced(24, 1)
        }
    };
    let picture_rate = Rational::from_wire_positive(fps)?;
    let mut seq = Sequence {
        name: label(&src.name, sid),
        fps,
        width: src.width.into(),
        height: src.height.into(),
        track_order: vec![],
        tracks: BTreeMap::new(),
        clips: BTreeMap::new(),
        markers: BTreeMap::new(),
        transitions: BTreeMap::new(),
        extensions: None,
    };
    let mut links = BTreeMap::new();
    for (i, track) in src.tracks.iter().enumerate() {
        let tid = format!("track_{}", i + 1);
        let path = format!("/sequences/{sid}/tracks/{tid}");
        let (kind, media_kind, rate) = match track.kind.as_str() {
            "video" => (TrackKind::Video, PlaceholderKind::Video, picture_rate),
            "audio" => (
                TrackKind::Audio,
                PlaceholderKind::Audio,
                Rational::from_i64(AUDIO_RATE),
            ),
            _ => {
                report.add_loss(
                    "dropped",
                    &path,
                    "track.caption",
                    "Import the captions separately from a subtitle file.",
                );
                continue;
            }
        };
        seq.track_order.push(tid.clone());
        seq.tracks.insert(
            tid.clone(),
            Track {
                name: label(
                    track.name.as_deref().unwrap_or(""),
                    &format!("{} {}", track.kind, track.index + 1),
                ),
                kind,
                locked: track.locked,
                enabled: !track.muted,
                mix: (kind == TrackKind::Audio).then_some(TrackMix {
                    gain_db: 0.0,
                    pan: 0.0,
                }),
                extensions: None,
            },
        );
        report.preserved_tracks += 1;
        let mut spans: Vec<(String, i64, i64)> = Vec::new();
        for (j, item) in track.items.iter().enumerate() {
            let cid = format!("{tid}_clip_{}", j + 1);
            let path = format!("/sequences/{sid}/clips/{cid}");
            let start = units(item.start.0, rate)?;
            let end = units(item.end.0, rate)?;
            if start < 0 || end <= start {
                report.add_loss(
                    "dropped",
                    &path,
                    "clip.range",
                    "Clip starts before zero or is shorter than one timeline unit.",
                );
                continue;
            }
            let name = label(&item.label, &cid);
            let brief = item
                .media_path
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&name)
                .chars()
                .take(2048)
                .collect();
            let source_in = seconds(item.source_in.0)?.to_wire_nonneg()?;
            let mut extensions = offline_info(source_in, None);
            if let Some(speed) = relink_speed(item, kind, end - start, rate, &path, report)? {
                if let Some(meta) = extensions.as_mut().and_then(|e| e.get_mut("studio.relink")) {
                    meta.insert("speed".into(), serde_json::json!(speed));
                }
            }
            if !item.transitions.is_empty() {
                report.add_loss(
                    "dropped",
                    &path,
                    "clip.transition",
                    "Transition replaced by a cut.",
                );
            }
            if !item.effects.is_empty()
                || !item.motion.is_empty()
                || !item.motion_keys.is_empty()
                || !item.color.is_empty()
                || !item.audio.is_empty()
            {
                report.add_loss(
                    "dropped",
                    &path,
                    "clip.effects",
                    "Rebuild motion, grade, audio settings and effects in Studio.",
                );
            }
            if item.nested_sequence.is_some()
                || item.synthetic.is_some()
                || item.adjustment_layer.is_some()
                || item.graphic
                || item.text.is_some()
            {
                report.add_loss("approximated",&path,"clip.source","Nested or generated content is an offline placeholder. Relink a rendered plate.");
            }
            let link_group = item.link.as_ref().map(|id| {
                let next = links.len() + 1;
                links
                    .entry(id)
                    .or_insert_with(|| format!("group_{next}"))
                    .clone()
            });
            seq.clips.insert(
                cid.clone(),
                Clip {
                    name,
                    track_id: tid.clone(),
                    source: ClipSource::Placeholder { brief, media_kind },
                    start,
                    length: end - start,
                    source_in: WireRational::from_reduced(0, 1),
                    speed: WireRational::from_reduced(1, 1),
                    enabled: !item.disabled,
                    effects: BTreeMap::new(),
                    effect_order: vec![],
                    link_group,
                    extensions,
                    fades: None,
                },
            );
            spans.push((cid, start, end));
            report.preserved_clips += 1;
        }
        split_overlaps(&mut seq, &tid, spans, sid, report);
    }
    for (i, m) in src.markers.iter().enumerate() {
        let frame = units(m.start.0, picture_rate)?;
        if frame < 0 {
            report.add_loss(
                "dropped",
                sid,
                "marker.range",
                "Marker before timeline start.",
            );
            continue;
        }
        let end = units(m.start.0.saturating_add(m.duration.0), picture_rate)?;
        let title = label(&m.name, &label(&m.comment, "Marker"));
        seq.markers.insert(
            format!("marker_{}", i + 1),
            Marker {
                label: title,
                frame,
                length: (end - frame).max(0),
                kind: MarkerKind::Note,
            },
        );
        report.preserved_markers += 1;
    }
    Ok(seq)
}

pub fn import_prproj(path: &Path) -> OvpResult<(Project, LossReport)> {
    let file = std::fs::File::open(path)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    let bad = |e: craft_prproj::Error| OvpError::new(ErrorCode::SchemaInvalid, e.to_string());
    let bytes = craft_prproj::read_input(file).map_err(bad)?;
    let mut diagnostics = craft_prproj::Report::default();
    let doc = craft_prproj::read(&bytes, None, &mut diagnostics).map_err(bad)?;
    let mut report = LossReport::new("prproj", "import");
    for entry in diagnostics.entries {
        report.add_loss(
            "warning",
            "/",
            "premiere.reader",
            format!("{} (×{})", entry.message, entry.count),
        );
    }
    if doc.sequences.is_empty() {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "No Premiere sequence to import.",
        ));
    }
    let nested: BTreeSet<_> = doc
        .sequences
        .iter()
        .flat_map(|s| &s.tracks)
        .flat_map(|t| &t.items)
        .filter_map(|i| i.nested_sequence.as_deref())
        .collect();
    let main = doc
        .sequences
        .iter()
        .position(|s| !nested.contains(s.object_uid.as_str()) && has_usable_clips(s))
        .or_else(|| {
            doc.sequences
                .iter()
                .position(|s| !nested.contains(s.object_uid.as_str()))
        })
        .unwrap_or(0);
    let mut sequences = BTreeMap::new();
    for (i, src) in doc.sequences.iter().enumerate() {
        let id = if i == main {
            "main".to_owned()
        } else {
            format!("sequence_{}", i + 1)
        };
        sequences.insert(id.clone(), timeline(src, &id, &mut report)?);
    }
    if !doc.bins.is_empty() || !doc.items.is_empty() {
        report.add_loss(
            "dropped",
            "/",
            "project.bin",
            "Source bins and unused items are omitted.",
        );
    }
    if report.preserved_clips > 0 {
        report.add_loss("warning","/","media.relinkRequired","All clips are offline. Select local media to restore trims. Check channel assignments after relinking.");
    }
    if report.preserved_markers > 0 {
        report.add_loss(
            "approximated",
            "/",
            "marker.metadata",
            "Sequence markers are notes. Color, type and custom fields are omitted.",
        );
    }
    let project = Project {
        format: "ovp".into(),
        schema_version: V5_SCHEMA_VERSION.into(),
        project_id: format!("premiere_{}", &ovp_format::sha256_hex(&bytes)[..20]),
        revision: 0,
        name: label(
            path.file_stem().and_then(|s| s.to_str()).unwrap_or(""),
            "Premiere import",
        ),
        blend_space: BlendSpace::Linear,
        audio_rate: AUDIO_RATE,
        color: ColorConfig::Sdr {
            working: "linear-rec709".into(),
            view: SdrView::Rec709Bt1886,
        },
        main_sequence_id: "main".into(),
        assets: BTreeMap::new(),
        sequences,
        styles: BTreeMap::new(),
        required_features: vec![],
        extensions: None,
    };
    ovp_domain::validate::validate_snapshot(&project)?;
    Ok((project, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn premiere_linked_tracks_and_exact_offline_trims() {
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/linked.prproj");
        let (p, report) = crate::read_timeline(&input).unwrap();
        let seq = &p.sequences["main"];
        let video = &seq.clips["track_1_clip_1"];
        let audio = &seq.clips["track_2_clip_1"];
        assert!(p.assets.is_empty());
        assert_eq!((video.start, video.length), (72, 48));
        assert_eq!((audio.start, audio.length), (144000, 96000));
        assert!(audio.link_group.is_some());
        assert_eq!(audio.link_group, video.link_group);
        assert_eq!(seq.markers["marker_1"].frame, 48);
        assert_eq!(
            video.extensions.as_ref().unwrap()["studio.relink"]["sourceIn"],
            serde_json::json!({"n":1,"d":1})
        );
        assert_eq!(report.preserved_clips, 2);
        assert!(report
            .losses
            .iter()
            .any(|e| e.feature == "media.relinkRequired"));
        let serialized = ovp_format::to_pretty_json(&p).unwrap();
        let reopened: Project = ovp_format::parse_dto(&serialized).unwrap();
        assert_eq!(p, reopened);
    }

    fn fixture_xml() -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/linked.prproj"),
        )
        .unwrap()
    }

    fn import_fixture(body: &str) -> (Project, LossReport) {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), body).unwrap();
        import_prproj(file.path()).unwrap()
    }

    #[test]
    fn premiere_empty_first_sequence_yields_to_usable_one() {
        let xml = fixture_xml().replacen(
            "<Sequence ObjectUID=\"s\">",
            "<Sequence ObjectUID=\"empty\"><Name>Empty</Name></Sequence>\n<Sequence ObjectUID=\"s\">",
            1,
        );
        let (p, _) = import_fixture(&xml);
        assert_eq!(p.sequences["main"].clips.len(), 2);
        assert!(p.sequences["sequence_1"].clips.is_empty());
    }

    #[test]
    fn premiere_all_empty_sequences_fall_back_to_first() {
        let (p, _) = import_fixture(
            "<PremiereData><Sequence ObjectUID=\"empty\"><Name>Empty</Name></Sequence></PremiereData>",
        );
        assert!(p.sequences["main"].clips.is_empty());
    }

    #[test]
    fn premiere_overlapping_clips_spill_to_spare_track() {
        let mut xml = fixture_xml();
        xml = xml.replacen(
            "<TrackItem ObjectRef=\"v\"/>",
            "<TrackItem ObjectRef=\"v\"/><TrackItem ObjectRef=\"v2\"/>",
            1,
        );
        xml = xml.replace(
            "</PremiereData>",
            "<VideoClipTrackItem ObjectID=\"v2\"><ClipTrackItem><TrackItem><Start>1016064000000</Start><End>1778112000000</End></TrackItem><SubClip ObjectRef=\"sv2\"/></ClipTrackItem></VideoClipTrackItem><SubClip ObjectID=\"sv2\"><Name>example.mov</Name><Clip ObjectRef=\"vc2\"/></SubClip><VideoClip ObjectID=\"vc2\"><InPoint>0</InPoint><OutPoint>508032000000</OutPoint><PlaybackSpeed>1</PlaybackSpeed></VideoClip></PremiereData>",
        );
        let (p, report) = import_fixture(&xml);
        let seq = &p.sequences["main"];
        assert_eq!(seq.clips.len(), 3);
        let moved_clip = &seq.clips["track_1_clip_2"];
        assert_eq!((moved_clip.start, moved_clip.length), (96, 72));
        assert_eq!(moved_clip.track_id, "track_1_spare_1");
        assert_eq!(seq.tracks["track_1_spare_1"].kind, TrackKind::Video);
        let pos = seq.track_order.iter().position(|t| t == "track_1").unwrap();
        assert_eq!(seq.track_order[pos + 1], "track_1_spare_1");
        for tid in ["track_1", "track_1_spare_1", "track_2"] {
            let mut spans: Vec<(i64, i64)> = seq
                .clips
                .values()
                .filter(|c| c.track_id == tid)
                .map(|c| (c.start, c.start + c.length))
                .collect();
            spans.sort();
            for w in spans.windows(2) {
                assert!(w[0].1 <= w[1].0, "overlap left on {tid}");
            }
        }
        assert!(
            report.losses.iter().any(|e| e.feature == "track.overlap"),
            "overflow not reported: {:?}",
            report.losses
        );
    }

    #[test]
    fn premiere_still_relink_ignores_video_trim_and_speed() {
        let xml = fixture_xml()
            .replace(
                "<OutPoint>762048000000</OutPoint>",
                "<OutPoint>508032000000</OutPoint>",
            )
            .replace(
                "<PlaybackSpeed>1</PlaybackSpeed>",
                "<PlaybackSpeed>0.5</PlaybackSpeed>",
            );
        let (p, _) = import_fixture(&xml);
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("frame.png");
        assert!(std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=size=64x48",
                "-frames:v",
                "1",
                "-threads",
                "1"
            ])
            .arg(&file)
            .status()
            .unwrap()
            .success());
        let id = "track_1_clip_1";
        let tx = crate::relink_transaction(&p, "main", "main", id, tmp.path(), &file).unwrap();
        let mut editor = ovp_domain::ProjectReducer::new(p, "main").unwrap();
        editor.submit(&tx, "human", false, None).unwrap();
        let clip = &editor.project.sequences["main"].clips[id];
        assert_eq!(clip.source_in, WireRational::from_reduced(0, 1));
        assert_eq!(clip.speed, WireRational::from_reduced(1, 1));
        assert_eq!(clip.length, 48);
    }

    #[test]
    fn premiere_picture_rounding_does_not_extend_past_the_source_out_point() {
        // Twelve seconds of 24 fps media become 288 frames at 24000/1001.
        // Playing all 288 at 1x would request an extra 12 ms at the source end.
        let xml = fixture_xml()
            .replace("10584000000", "10594584000")
            .replace("<Start>762048000000", "<Start>0")
            .replace("<End>1270080000000", "<End>3048192000000")
            .replace("<InPoint>254016000000", "<InPoint>0")
            .replace("<OutPoint>762048000000", "<OutPoint>3048192000000");
        let (p, report) = import_fixture(&xml);
        let seq = &p.sequences["main"];
        let clip = &seq.clips["track_1_clip_1"];
        assert_eq!(clip.length, 288);
        assert_eq!(
            crate::relink::offline_timing(clip).unwrap().1,
            Some(WireRational::from_reduced(1000, 1001))
        );
        assert_eq!(
            crate::relink::offline_timing(&seq.clips["track_2_clip_1"])
                .unwrap()
                .1,
            None
        );
        assert!(report.losses.iter().any(|e| e.feature == "clip.speed"));
    }

    #[test]
    fn premiere_two_thirds_speed_stays_exact_for_relink() {
        let xml = fixture_xml()
            .replace("<End>1270080000000</End>", "<End>4572288000000</End>")
            .replace("<InPoint>254016000000</InPoint>", "<InPoint>0</InPoint>")
            .replace(
                "<OutPoint>762048000000</OutPoint>",
                "<OutPoint>2540160000000</OutPoint>",
            )
            .replace(
                "<PlaybackSpeed>1</PlaybackSpeed>",
                "<PlaybackSpeed>0.6666666666666666</PlaybackSpeed>",
            );
        let (p, _) = import_fixture(&xml);
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("take.mov");
        assert!(std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=size=64x64:rate=24:duration=10",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=10",
                "-c:v",
                "mpeg4",
                "-c:a",
                "pcm_s16le"
            ])
            .arg(&file)
            .status()
            .unwrap()
            .success());
        let mut editor = ovp_domain::ProjectReducer::new(p, "main").unwrap();
        for (id, units) in [("track_1_clip_1", 24), ("track_2_clip_1", AUDIO_RATE)] {
            // Split three seconds into the offline clip, then trim another
            // three seconds off the right side. At 2/3 speed this skips 4 s.
            use ovp_format::{EditEdge, EditMode, Operation};
            let mut offline = editor.project.clone();
            ovp_domain::apply_operation(
                &mut offline,
                &Operation::ClipSplit {
                    sequence_id: "main".into(),
                    clip_id: id.into(),
                    at: 6 * units,
                    right_id: "tail".into(),
                },
            )
            .unwrap();
            ovp_domain::apply_operation(
                &mut offline,
                &Operation::ClipTrim {
                    sequence_id: "main".into(),
                    clip_id: "tail".into(),
                    edge: EditEdge::Head,
                    mode: EditMode::Place,
                    to: Some(9 * units),
                    delta: None,
                },
            )
            .unwrap();
            let tx = crate::relink_transaction(&offline, "main", "main", "tail", tmp.path(), &file)
                .unwrap();
            let mut cut = ovp_domain::ProjectReducer::new(offline, "main").unwrap();
            cut.submit(&tx, "human", false, None).unwrap();
            let clips = &cut.project.sequences["main"].clips;
            assert_eq!(clips["tail"].source_in, WireRational::from_reduced(4, 1));
            assert_eq!(clips["tail"].speed, WireRational::from_reduced(2, 3));
            assert_eq!(
                clips[id].extensions.as_ref().unwrap()["studio.relink"]["sourceIn"]["n"],
                0
            );

            let tx =
                crate::relink_transaction(&editor.project, "main", "main", id, tmp.path(), &file)
                    .unwrap();
            editor.submit(&tx, "human", false, None).unwrap();
            let clip = &editor.project.sequences["main"].clips[id];
            assert_eq!(clip.speed, WireRational::from_reduced(2, 3));
            assert_eq!(clip.length, 15 * units);
            assert!(matches!(clip.source, ClipSource::Asset { .. }));
        }
    }
}
