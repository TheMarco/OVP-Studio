//! Apple Final Cut Pro XML (`.fcpxml` v1.11) multi-track exporter & importer
//! supporting primary spine, connected secondary video/title lanes (`lane="1.."`),
//! connected audio lanes (`lane="-1.."`, `role="dialogue"`), real `<marker>` tags,
//! transitions, and explicit per-feature Loss Reports.

use crate::LossReport;
use ovp_domain::validate::{mapped_source_time, parse_param_value, track_rate};
use ovp_format::{
    BlendSpace, Clip, ClipSource, ColorConfig, ErrorCode, Marker, MarkerKind, OvpError, OvpResult,
    ParamValue, PlaceholderKind, Project, SdrView, Sequence, Track, TrackKind, TrackMix,
    TransitionKind, V5_SCHEMA_VERSION,
};
use ovp_time::{Rational, WireRational, AUDIO_RATE};
use std::collections::BTreeMap;
use xml::attribute::OwnedAttribute;
use xml::reader::{EventReader, XmlEvent};

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn frames_to_fcpxml_time(frames: i64, fps: WireRational) -> String {
    if frames == 0 {
        return "0s".into();
    }
    let num = (frames as i128) * (fps.d as i128);
    let den = fps.n.max(1) as i128;
    if let Ok(r) = Rational::new(num, den) {
        if r.denom() == 1 {
            format!("{}s", r.numer())
        } else {
            format!("{}/{}s", r.numer(), r.denom())
        }
    } else {
        format!("{num}/{den}s")
    }
}

fn fmt_secs(t: Rational) -> String {
    if t.denom() == 1 {
        format!("{}s", t.numer())
    } else {
        format!("{}/{}s", t.numer(), t.denom())
    }
}

// FCPXML timept interpolates source *times*, not rates. A linear rate
// segment integrates to a curved time map. Preserve each displayed frame
// there, using just the segment boundaries for constant rates and holds.
fn retime_map(clip: &Clip, seq: &Sequence, pad: &str) -> OvpResult<Option<(String, String)>> {
    let warp = clip
        .effects
        .values()
        .find(|fx| fx.enabled && fx.effect_type == "core.timewarp");
    if clip.speed == WireRational::from_reduced(1, 1) && warp.is_none() {
        return Ok(None);
    }
    let rate = track_rate(seq, clip)?;
    let last = if clip.speed.n < 0 {
        clip.length - 1
    } else {
        clip.length
    };
    let mut offsets = vec![0, last, clip.length];
    if let Some(fx) = warp {
        if let ParamValue::Curve(curve) = parse_param_value(
            fx.params
                .get("rate")
                .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "missing rate"))?,
        )? {
            for pair in curve.keys.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                let start = a.at.clamp(0, last);
                let end = b.at.clamp(0, last);
                offsets.extend([start, end]);
                if a.to_next == ovp_format::Interpolation::Linear
                    && a.value != b.value
                    && clip.speed.n != 0
                {
                    if end - start > 1_000_000 || offsets.len() + (end - start) as usize > 1_000_000
                    {
                        return Err(OvpError::new(
                            ErrorCode::UnsupportedFeature,
                            "FCPXML ramp exceeds one million time points",
                        ));
                    }
                    offsets.extend(start + 1..end);
                }
            }
        }
    }
    offsets.sort_unstable();
    offsets.dedup();
    let mut pts = String::new();
    let mut rounded = false;
    let mut time = |t: Rational| -> OvpResult<String> {
        if t.denom() <= i32::MAX as i128 && i64::try_from(t.numer()).is_ok() {
            return Ok(fmt_secs(t));
        }
        // FCPXML permits a 64-bit numerator and a 32-bit denominator.
        let nanos = t
            .checked_mul(Rational::from_i64(1_000_000_000))?
            .checked_add(Rational::new(1, 2)?)?
            .floor_i64()?;
        rounded = true;
        Ok(fmt_secs(Rational::new(nanos as i128, 1_000_000_000)?))
    };
    for &offset in &offsets {
        // The final boundary of a reverse clip may be before media time zero.
        // Hold its final displayed frame through that exclusive boundary.
        let source = mapped_source_time(clip, offset.min(last), rate)?;
        let local = Rational::from_i64(offset).checked_div(rate)?;
        pts.push_str(&format!(
            "{pad}  <timept time=\"{}\" value=\"{}\" interp=\"linear\"/>\n",
            time(local)?,
            time(source)?
        ));
    }
    let dir = if clip.speed.n == 0 {
        "freeze"
    } else if clip.speed.n < 0 {
        "reverse"
    } else if warp.is_some() {
        "variable-rate timewarp"
    } else {
        "constant-rate"
    };
    let detail = format!(
        "{dir} retime (speed {}/{}) carried in a {}-point FCPXML timeMap. Hosts that ignore timeMap will mistime this clip.{}",
        clip.speed.n,
        clip.speed.d,
        offsets.len(),
        if rounded { " Some values were rounded to nanoseconds for FCPXML." } else { "" }
    );
    Ok(Some((
        format!("{pad}<timeMap>\n{pts}{pad}</timeMap>\n"),
        detail,
    )))
}

fn samples_to_fcpxml_time(samples: i64) -> String {
    if samples == 0 {
        return "0s".into();
    }
    if let Ok(r) = Rational::new(samples as i128, AUDIO_RATE as i128) {
        if r.denom() == 1 {
            format!("{}s", r.numer())
        } else {
            format!("{}/{}s", r.numer(), r.denom())
        }
    } else {
        format!("{samples}/{AUDIO_RATE}s")
    }
}

/// Export a multi-track OVP v4 sequence to Final Cut Pro XML v1.11 (`.fcpxml`) with connected
/// secondary video/audio lanes, `<title>`, `<transition>`, `<marker>`, and explicit `LossReport`.
pub fn export_fcpxml(project: &Project, sequence_id: &str) -> OvpResult<(String, LossReport)> {
    let seq = project
        .sequences
        .get(sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
    let mut report = LossReport::new("fcpxml-1.11", "export");

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<!DOCTYPE fcpxml>\n");
    xml.push_str("<fcpxml version=\"1.11\">\n");
    xml.push_str("  <resources>\n");
    xml.push_str(&format!(
        "    <format id=\"r1\" name=\"FFVideoFormat{}p\" frameDuration=\"{}/{}s\" width=\"{}\" height=\"{}\" colorSpace=\"1-1-1 (Rec. 709)\"/>\n",
        seq.height, seq.fps.d, seq.fps.n, seq.width, seq.height
    ));

    let mut asset_ref_ids: BTreeMap<String, String> = BTreeMap::new();
    for (idx, (aid, asset)) in project.assets.iter().enumerate() {
        let rid = format!("r{}", idx + 2);
        asset_ref_ids.insert(aid.clone(), rid.clone());
        let has_v = if asset.streams.values().any(|s| {
            matches!(
                s,
                ovp_format::Stream::Video { .. } | ovp_format::Stream::Still { .. }
            )
        }) {
            1
        } else {
            0
        };
        let has_a = if asset
            .streams
            .values()
            .any(|s| matches!(s, ovp_format::Stream::Audio { .. }))
        {
            1
        } else {
            0
        };
        xml.push_str(&format!(
            "    <asset id=\"{rid}\" name=\"{}\" hasVideo=\"{has_v}\" hasAudio=\"{has_a}\">\n      <media-rep kind=\"original-media\" src=\"{}\"/>\n    </asset>\n",
            xml_escape(&asset.name),
            xml_escape(&asset.uri)
        ));
    }
    xml.push_str("  </resources>\n");
    xml.push_str("  <library>\n");
    xml.push_str(&format!(
        "    <event name=\"{}\">\n",
        xml_escape(&project.name)
    ));
    xml.push_str(&format!(
        "      <project name=\"{}\">\n",
        xml_escape(&seq.name)
    ));

    let total_f = seq
        .clips
        .values()
        .filter(|c| seq.tracks[&c.track_id].kind == TrackKind::Video)
        .map(|c| c.start + c.length)
        .max()
        .unwrap_or(0);

    xml.push_str(&format!(
        "        <sequence format=\"r1\" duration=\"{}\" tcStart=\"0s\" tcFormat=\"NDF\" audioLayout=\"stereo\" audioRate=\"48k\">\n",
        frames_to_fcpxml_time(total_f, seq.fps)
    ));
    xml.push_str("          <spine>\n");

    let video_tracks: Vec<&String> = seq
        .track_order
        .iter()
        .filter(|tid| seq.tracks[*tid].kind == TrackKind::Video)
        .collect();
    let audio_tracks: Vec<&String> = seq
        .track_order
        .iter()
        .filter(|tid| seq.tracks[*tid].kind == TrackKind::Audio)
        .collect();

    // Connected children live in their parent's local clock. The parent
    // is the emitted spine element covering the child's timeline position
    // (an asset-clip, a spine title, a replacement gap for placeholder /
    // generator / nested material, or an explicit inter-clip gap including
    // the leading gap). Replacement gaps run from zero; asset parents reuse
    // their emitted source start (zero for retimed parents).
    let overflow = |what: &str| {
        OvpError::new(
            ErrorCode::NumberRange,
            format!("FCPXML {what} exceeds range"),
        )
    };
    let fps = Rational::from_wire_positive(seq.fps)?;
    let frame_time = |frame| Rational::from_i64(frame).checked_div(fps);
    let mut spine_sorted: Vec<(&String, &Clip)> = seq
        .clips
        .iter()
        .filter(|(_, c)| video_tracks.first() == Some(&&c.track_id))
        .collect();
    spine_sorted.sort_by_key(|(_, c)| c.start);
    // Emitted spine segments in timeline order: explicit gaps plus every
    // spine clip (asset, title, or replacement gap). Each carries its
    // timeline start/end and its emitted local origin.
    let mut segs: Vec<(Rational, Rational, Rational, bool)> =
        Vec::with_capacity(spine_sorted.len() * 2);
    let mut seg_cursor = 0i64;
    for (_, c) in &spine_sorted {
        if c.start > seg_cursor {
            segs.push((
                frame_time(seg_cursor)?,
                frame_time(c.start)?,
                Rational::ZERO,
                true,
            ));
        }
        let end = c
            .start
            .checked_add(c.length)
            .ok_or_else(|| overflow("spine clip end"))?;
        let base = match &c.source {
            ClipSource::Asset { .. }
                if c.speed == WireRational::from_reduced(1, 1)
                    && !c
                        .effects
                        .values()
                        .any(|fx| fx.enabled && fx.effect_type == "core.timewarp") =>
            {
                Rational::from_wire(c.source_in)?
            }
            _ => Rational::ZERO,
        };
        segs.push((frame_time(c.start)?, frame_time(end)?, base, false));
        seg_cursor = seg_cursor.max(end);
    }
    // Each emitted clip or gap owns [start, end). A child on a cut
    // uses the incoming parent's local clock. Keep the final parent for
    // trailing children, or synthesize a TimelineBase for an empty spine.
    let parent_for = |time: Rational| -> OvpResult<(Rational, Rational, bool)> {
        if segs.is_empty() {
            return Ok((Rational::ZERO, time, true));
        }
        for (s, e, b, is_gap) in &segs {
            if time < *e {
                if time < *s {
                    return Ok((*s, *b, *is_gap));
                }
                return Ok((*s, time.checked_sub(*s)?.checked_add(*b)?, *is_gap));
            }
        }
        let (s, _, b, _) = segs.last().expect("non-empty");
        Ok((*s, time.checked_sub(*s)?.checked_add(*b)?, false))
    };
    let mut clip_extras: BTreeMap<Rational, (String, String)> = BTreeMap::new();
    // Gap-attached extras keyed by gap start, tracking the latest child end
    // so a synthesized TimelineBase can cover its children.
    let mut gap_extras: BTreeMap<Rational, (String, String, Rational)> = BTreeMap::new();
    for (vi, tid) in video_tracks.iter().skip(1).enumerate() {
        let lane = i32::try_from(vi + 1).map_err(|_| overflow("video lane"))?;
        report.preserved_tracks += 1;
        let mut lane_clips: Vec<(&String, &Clip)> = seq
            .clips
            .iter()
            .filter(|(_, c)| &&c.track_id == tid)
            .collect();
        lane_clips.sort_by_key(|(_, c)| c.start);
        for (cid, clip) in lane_clips {
            let time = frame_time(clip.start)?;
            let (parent, local, is_gap) = parent_for(time)?;
            let off_s = fmt_secs(local);
            let mut chunk = String::new();
            let connected_xml = &mut chunk;
            let dur_s = frames_to_fcpxml_time(clip.length, seq.fps);
            let src_s = format!("{}/{}s", clip.source_in.n, clip.source_in.d);
            match &clip.source {
                ClipSource::Asset { asset_id, .. } => {
                    let rid = asset_ref_ids
                        .get(asset_id)
                        .map(|s| s.as_str())
                        .unwrap_or("r2");
                    if let Some((map, detail)) = retime_map(clip, seq, "              ")? {
                        report.add_loss("warning", cid, "clip.retiming", detail);
                        connected_xml.push_str(&format!(
                            "              <asset-clip lane=\"{lane}\" ref=\"{rid}\" name=\"{}\" offset=\"{off_s}\" start=\"0s\" duration=\"{dur_s}\">\n{map}              </asset-clip>\n",
                            xml_escape(&clip.name)
                        ));
                    } else {
                        connected_xml.push_str(&format!(
                            "              <asset-clip lane=\"{lane}\" ref=\"{rid}\" name=\"{}\" offset=\"{off_s}\" start=\"{src_s}\" duration=\"{dur_s}\"/>\n",
                            xml_escape(&clip.name)
                        ));
                    }
                }
                ClipSource::Text { text, .. } => {
                    connected_xml.push_str(&format!(
                        "              <title lane=\"{lane}\" name=\"{}\" offset=\"{off_s}\" duration=\"{dur_s}\"><text>{}</text></title>\n",
                        xml_escape(&clip.name),
                        xml_escape(text)
                    ));
                }
                ClipSource::Placeholder { .. } => {
                    report.add_loss(
                        "approximated",
                        cid,
                        "clip.placeholder",
                        "Secondary placeholder omitted in connected FCPXML lane",
                    );
                }
                ClipSource::Generator => {
                    report.add_loss(
                        "approximated",
                        cid,
                        "clip.generator",
                        "Secondary motion generator omitted in connected FCPXML lane",
                    );
                }
                ClipSource::Sequence {
                    sequence_id: nested,
                } => {
                    report.add_loss(
                        "approximated",
                        cid,
                        "clip.nestedSequence",
                        format!("Nested sequence '{nested}' omitted in connected FCPXML lane"),
                    );
                }
            }
            if is_gap {
                let end = frame_time(
                    clip.start
                        .checked_add(clip.length)
                        .ok_or_else(|| overflow("secondary clip end"))?,
                )?;
                let slot = gap_extras
                    .entry(parent)
                    .or_insert_with(|| (String::new(), String::new(), end));
                slot.0.push_str(&chunk);
                if end > slot.2 {
                    slot.2 = end;
                }
            } else {
                clip_extras.entry(parent).or_default().0.push_str(&chunk);
            }
            if !clip.effects.is_empty() {
                report.add_loss(
                    "dropped",
                    cid,
                    "clip.effects",
                    "OVP linear shader effects omitted from FCPXML",
                );
            }
            report.preserved_clips += 1;
        }
    }

    for (ai, tid) in audio_tracks.iter().enumerate() {
        let lane = -i32::try_from(ai + 1).map_err(|_| overflow("audio lane"))?;
        report.preserved_tracks += 1;
        let mut lane_clips: Vec<(&String, &Clip)> = seq
            .clips
            .iter()
            .filter(|(_, c)| &&c.track_id == tid)
            .collect();
        lane_clips.sort_by_key(|(_, c)| c.start);
        for (cid, clip) in lane_clips {
            let time = Rational::new(clip.start as i128, AUDIO_RATE as i128)?;
            let (parent, local, is_gap) = parent_for(time)?;
            let off_s = fmt_secs(local);
            let mut chunk = String::new();
            let connected_xml = &mut chunk;
            let dur_s = samples_to_fcpxml_time(clip.length);
            let src_s = format!("{}/{}s", clip.source_in.n, clip.source_in.d);
            if let ClipSource::Asset { asset_id, .. } = &clip.source {
                let rid = asset_ref_ids
                    .get(asset_id)
                    .map(|s| s.as_str())
                    .unwrap_or("r2");
                if let Some((map, detail)) = retime_map(clip, seq, "              ")? {
                    report.add_loss("warning", cid, "clip.retiming", detail);
                    connected_xml.push_str(&format!(
                        "              <asset-clip lane=\"{lane}\" role=\"dialogue\" ref=\"{rid}\" name=\"{}\" offset=\"{off_s}\" start=\"0s\" duration=\"{dur_s}\">\n{map}              </asset-clip>\n",
                        xml_escape(&clip.name)
                    ));
                } else {
                    connected_xml.push_str(&format!(
                        "              <asset-clip lane=\"{lane}\" role=\"dialogue\" ref=\"{rid}\" name=\"{}\" offset=\"{off_s}\" start=\"{src_s}\" duration=\"{dur_s}\"/>\n",
                        xml_escape(&clip.name)
                    ));
                }
                report.preserved_clips += 1;
                if is_gap {
                    let end = Rational::new(
                        clip.start
                            .checked_add(clip.length)
                            .ok_or_else(|| overflow("audio clip end"))?
                            as i128,
                        AUDIO_RATE as i128,
                    )?;
                    let slot = gap_extras
                        .entry(parent)
                        .or_insert_with(|| (String::new(), String::new(), end));
                    slot.0.push_str(&chunk);
                    if end > slot.2 {
                        slot.2 = end;
                    }
                } else {
                    clip_extras.entry(parent).or_default().0.push_str(&chunk);
                }
            } else {
                let feature = match &clip.source {
                    ClipSource::Placeholder { .. } => "clip.audioPlaceholder",
                    ClipSource::Generator => "clip.audioGenerator",
                    ClipSource::Text { .. } => "clip.audioText",
                    ClipSource::Sequence { .. } => "clip.nestedSequence",
                    ClipSource::Asset { .. } => unreachable!(),
                };
                report.add_loss(
                    "approximated",
                    cid,
                    feature,
                    "Audio clip without media omitted in FCPXML connected audio lane",
                );
            }
        }
    }

    for m in seq.markers.values() {
        let time = frame_time(m.frame)?;
        let (parent, local, is_gap) = parent_for(time)?;
        let start = fmt_secs(local);
        let marker_xml = format!(
            "              <marker start=\"{}\" duration=\"{}\" value=\"{}\"/>\n",
            start,
            frames_to_fcpxml_time(m.length.max(1), seq.fps),
            xml_escape(&m.label)
        );
        if is_gap {
            let end = frame_time(
                m.frame
                    .checked_add(m.length.max(1))
                    .ok_or_else(|| overflow("marker end"))?,
            )?;
            let slot = gap_extras
                .entry(parent)
                .or_insert_with(|| (String::new(), String::new(), end));
            slot.1.push_str(&marker_xml);
            if end > slot.2 {
                slot.2 = end;
            }
        } else {
            clip_extras
                .entry(parent)
                .or_default()
                .1
                .push_str(&marker_xml);
        }
        report.preserved_markers += 1;
    }

    let mut by_left = BTreeMap::new();
    for (id, transition) in &seq.transitions {
        by_left
            .entry(&transition.left)
            .or_insert_with(Vec::new)
            .push((id, transition));
    }
    if let Some(v_tid) = video_tracks.first() {
        report.preserved_tracks += 1;
        let mut spine_clips: Vec<(&String, &Clip)> = seq
            .clips
            .iter()
            .filter(|(_, c)| &&c.track_id == v_tid)
            .collect();
        spine_clips.sort_by_key(|(_, c)| c.start);

        let mut cursor = 0i64;
        for (cid, clip) in spine_clips {
            if clip.start > cursor {
                let gap_len = clip
                    .start
                    .checked_sub(cursor)
                    .ok_or_else(|| overflow("spine gap"))?;
                let (gap_connected, gap_markers, _) = gap_extras
                    .remove(&frame_time(cursor)?)
                    .unwrap_or_else(|| (String::new(), String::new(), Rational::ZERO));
                if gap_connected.is_empty() && gap_markers.is_empty() {
                    xml.push_str(&format!(
                        "            <gap name=\"Gap\" offset=\"{}\" duration=\"{}\"/>\n",
                        frames_to_fcpxml_time(cursor, seq.fps),
                        frames_to_fcpxml_time(gap_len, seq.fps)
                    ));
                } else {
                    xml.push_str(&format!(
                        "            <gap name=\"Gap\" offset=\"{}\" duration=\"{}\">\n",
                        frames_to_fcpxml_time(cursor, seq.fps),
                        frames_to_fcpxml_time(gap_len, seq.fps)
                    ));
                    xml.push_str(&gap_connected);
                    xml.push_str(&gap_markers);
                    xml.push_str("            </gap>\n");
                }
            }
            let offset_s = frames_to_fcpxml_time(clip.start, seq.fps);
            let dur_s = frames_to_fcpxml_time(clip.length, seq.fps);
            let src_start_s = format!("{}/{}s", clip.source_in.n, clip.source_in.d);
            let (connected_xml, markers_xml) = clip_extras
                .remove(&frame_time(clip.start)?)
                .unwrap_or_default();
            let has_children = !connected_xml.is_empty() || !markers_xml.is_empty();

            match &clip.source {
                ClipSource::Asset { asset_id, .. } => {
                    let rid = asset_ref_ids
                        .get(asset_id)
                        .map(|s| s.as_str())
                        .unwrap_or("r2");
                    let retime = retime_map(clip, seq, "            ")?;
                    if let Some((_, ref detail)) = retime {
                        report.add_loss("warning", cid, "clip.retiming", detail.clone());
                    }
                    let map_xml = retime.map(|(m, _)| m).unwrap_or_default();
                    let src_start_s = if map_xml.is_empty() {
                        src_start_s.as_str()
                    } else {
                        "0s"
                    };
                    if has_children {
                        xml.push_str(&format!(
                            "            <asset-clip ref=\"{rid}\" name=\"{}\" offset=\"{offset_s}\" start=\"{src_start_s}\" duration=\"{dur_s}\">\n",
                            xml_escape(&clip.name)
                        ));
                        xml.push_str(&map_xml);
                        xml.push_str(&connected_xml);
                        xml.push_str(&markers_xml);
                        xml.push_str("            </asset-clip>\n");
                    } else if map_xml.is_empty() {
                        xml.push_str(&format!(
                            "            <asset-clip ref=\"{rid}\" name=\"{}\" offset=\"{offset_s}\" start=\"{src_start_s}\" duration=\"{dur_s}\"/>\n",
                            xml_escape(&clip.name)
                        ));
                    } else {
                        xml.push_str(&format!(
                            "            <asset-clip ref=\"{rid}\" name=\"{}\" offset=\"{offset_s}\" start=\"{src_start_s}\" duration=\"{dur_s}\">\n{map_xml}            </asset-clip>\n",
                            xml_escape(&clip.name)
                        ));
                    }
                }
                ClipSource::Text { text, .. } => {
                    if has_children {
                        xml.push_str(&format!(
                            "            <title name=\"{}\" offset=\"{offset_s}\" duration=\"{dur_s}\"><text>{}</text>\n",
                            xml_escape(&clip.name),
                            xml_escape(text)
                        ));
                        xml.push_str(&connected_xml);
                        xml.push_str(&markers_xml);
                        xml.push_str("            </title>\n");
                    } else {
                        xml.push_str(&format!(
                            "            <title name=\"{}\" offset=\"{offset_s}\" duration=\"{dur_s}\"><text>{}</text></title>\n",
                            xml_escape(&clip.name),
                            xml_escape(text)
                        ));
                    }
                }
                ClipSource::Placeholder { .. } => {
                    report.add_loss(
                        "approximated",
                        cid,
                        "clip.placeholder",
                        "Exported placeholder clip as FCPXML gap",
                    );
                    if has_children {
                        xml.push_str(&format!(
                            "            <gap name=\"{}\" offset=\"{offset_s}\" duration=\"{dur_s}\">\n",
                            xml_escape(&clip.name)
                        ));
                        xml.push_str(&connected_xml);
                        xml.push_str(&markers_xml);
                        xml.push_str("            </gap>\n");
                    } else {
                        xml.push_str(&format!(
                            "            <gap name=\"{}\" offset=\"{offset_s}\" duration=\"{dur_s}\"/>\n",
                            xml_escape(&clip.name)
                        ));
                    }
                }
                ClipSource::Generator => {
                    report.add_loss(
                        "approximated",
                        cid,
                        "clip.generator",
                        "Exported procedural layer as FCPXML gap",
                    );
                    if has_children {
                        xml.push_str(&format!(
                            "            <gap name=\"{}\" offset=\"{offset_s}\" duration=\"{dur_s}\">\n",
                            xml_escape(&clip.name)
                        ));
                        xml.push_str(&connected_xml);
                        xml.push_str(&markers_xml);
                        xml.push_str("            </gap>\n");
                    } else {
                        xml.push_str(&format!(
                            "            <gap name=\"{}\" offset=\"{offset_s}\" duration=\"{dur_s}\"/>\n",
                            xml_escape(&clip.name)
                        ));
                    }
                }
                ClipSource::Sequence {
                    sequence_id: nested,
                } => {
                    report.add_loss(
                        "approximated",
                        cid,
                        "clip.nestedSequence",
                        format!(
                            "Nested sequence '{nested}' cannot nest in a CMX-style FCPXML spine; exported as a gap"
                        ),
                    );
                    if has_children {
                        xml.push_str(&format!(
                            "            <gap name=\"{}\" offset=\"{offset_s}\" duration=\"{dur_s}\">\n",
                            xml_escape(&clip.name)
                        ));
                        xml.push_str(&connected_xml);
                        xml.push_str(&markers_xml);
                        xml.push_str("            </gap>\n");
                    } else {
                        xml.push_str(&format!(
                            "            <gap name=\"{}\" offset=\"{offset_s}\" duration=\"{dur_s}\"/>\n",
                            xml_escape(&clip.name)
                        ));
                    }
                }
            }
            if !clip.effects.is_empty() {
                report.add_loss(
                    "dropped",
                    cid,
                    "clip.effects",
                    "OVP linear shader effects omitted from FCPXML spine",
                );
            }
            report.preserved_clips += 1;
            cursor = clip
                .start
                .checked_add(clip.length)
                .ok_or_else(|| overflow("spine clip end"))?;

            for (tr_id, trn) in by_left.remove(cid).into_iter().flatten() {
                xml.push_str(&format!(
                    "            <transition name=\"{}\" offset=\"{}\" duration=\"{}\"/>\n",
                    xml_escape(tr_id),
                    frames_to_fcpxml_time(cursor - trn.before, seq.fps),
                    frames_to_fcpxml_time(trn.before + trn.after, seq.fps)
                ));
                let path = format!("/sequences/{sequence_id}/transitions/{tr_id}");
                match &trn.kind {
                    TransitionKind::Dissolve => report.preserved_transitions += 1,
                    TransitionKind::Mask(_) => report.add_loss(
                        "warning", path, "transition.mask",
                        "FCPXML keeps the timing only. Recreate the media mask in Final Cut.",
                    ),
                    TransitionKind::Spatial(kind) => report.add_loss(
                        "warning", path, "transition.spatial",
                        format!("FCPXML keeps the timing as a generic transition. Recreate the {kind:?} effect in Final Cut."),
                    ),
                    TransitionKind::Envelope(_) => report.add_loss(
                        "warning", path, "transition.envelope",
                        "FCPXML keeps the timing as a generic transition. Recreate the custom mix curve in Final Cut.",
                    ),
                    TransitionKind::EqualPower => report.add_loss(
                        "warning", path, "transition.equalPower",
                        "FCPXML keeps the timing as a generic transition. Recreate the equal-power crossfade in Final Cut.",
                    ),
                }
            }
        }
    }
    // FCPXML transitions are only emitted on the primary storyline.
    for (id, tr) in by_left.into_values().flatten() {
        let (feature, name) = match &tr.kind {
            TransitionKind::Mask(_) => ("transition.mask", "Media mask".into()),
            TransitionKind::Spatial(kind) => ("transition.spatial", format!("{kind:?}")),
            TransitionKind::Envelope(_) => ("transition.envelope", "Custom mix".into()),
            TransitionKind::EqualPower => ("transition.equalPower", "Equal-power".into()),
            TransitionKind::Dissolve => ("transition.dissolve", "Dissolve".into()),
        };
        report.add_loss(
            "dropped",
            format!("/sequences/{sequence_id}/transitions/{id}"),
            feature,
            format!("{name} transition omitted outside the primary storyline."),
        );
    }
    // Anything not nested above (no primary spine asset, or a parent the
    // spine pass did not emit) gets a covering TimelineBase gap so children
    // keep non-negative local timing instead of a fixed 1-second window.
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut cover = Rational::from_i64(1);
    for (connected_xml, markers_xml) in clip_extras.into_values() {
        if !connected_xml.is_empty() || !markers_xml.is_empty() {
            pending.push((connected_xml, markers_xml));
        }
    }
    for (connected_xml, markers_xml, end) in gap_extras.into_values() {
        if end > cover {
            cover = end;
        }
        if !connected_xml.is_empty() || !markers_xml.is_empty() {
            pending.push((connected_xml, markers_xml));
        }
    }
    for (connected_xml, markers_xml) in pending {
        xml.push_str(&format!(
            "            <gap name=\"TimelineBase\" offset=\"0s\" duration=\"{}\">\n",
            fmt_secs(cover)
        ));
        xml.push_str(&connected_xml);
        xml.push_str(&markers_xml);
        xml.push_str("            </gap>\n");
    }

    xml.push_str("          </spine>\n");
    xml.push_str("        </sequence>\n");
    xml.push_str("      </project>\n");
    xml.push_str("    </event>\n");
    xml.push_str("  </library>\n");
    xml.push_str("</fcpxml>\n");

    Ok((xml, report))
}

fn elem_attr<'a>(attrs: &'a [OwnedAttribute], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| a.name.local_name == key)
        .map(|a| a.value.as_str())
}

fn gcd_u128_local(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

/// Parse an FCPXML time (`"1001/24000s"`, `"10s"`, `"3.5s"`) into an exact (numerator, denominator)
/// second count. The xml-rs parser already unescapes entities; this only splits the rational.
fn parse_fcpxml_rational(raw: &str) -> Option<(i128, i128)> {
    let s = raw.trim();
    let s = s.strip_suffix('s').unwrap_or(s).trim();
    if s.is_empty() {
        return None;
    }
    if let Some((a, b)) = s.split_once('/') {
        let n: i128 = a.trim().parse().ok()?;
        let d: i128 = b.trim().parse().ok()?;
        if d == 0 {
            return None;
        }
        Some((n, d))
    } else if let Ok(n) = s.parse::<i128>() {
        Some((n, 1))
    } else {
        // Decimal fallback (`"3.5s"`): scale to microseconds.
        let v: f64 = s.parse().ok()?;
        if !v.is_finite() || v.abs() > 9.0e12 {
            return None;
        }
        Some((v.mul_add(1_000_000.0, 0.0).round() as i128, 1_000_000))
    }
}

fn div_round_nonneg(n: i128, d: i128) -> i64 {
    if n <= 0 || d <= 0 {
        return 0;
    }
    (n + d / 2)
        .checked_div(d)
        .and_then(|q| i64::try_from(q).ok())
        .unwrap_or(i64::MAX)
}

/// Seconds (num/den) at `fps` -> frames, rounded to nearest with integer math.
fn secs_to_frames(num: i128, den: i128, fps: WireRational) -> i64 {
    if den <= 0 {
        return 0;
    }
    match num
        .checked_mul(fps.n as i128)
        .and_then(|n| den.checked_mul(fps.d as i128).map(|d| (n, d)))
    {
        Some((n, d)) => div_round_nonneg(n, d),
        None => 0,
    }
}

/// Seconds (num/den) -> audio samples at 48 kHz, rounded to nearest.
fn secs_to_samples(num: i128, den: i128) -> i64 {
    if den <= 0 {
        return 0;
    }
    match num.checked_mul(AUDIO_RATE as i128) {
        Some(n) => div_round_nonneg(n, den),
        None => 0,
    }
}

/// Reduce a raw (num, den) second count to a wire rational, defaulting to 0/1.
fn reduce_wire(n: i128, d: i128) -> WireRational {
    if d <= 0 {
        return WireRational::from_reduced(0, 1);
    }
    let g = gcd_u128_local(n.unsigned_abs(), d as u128);
    match (i64::try_from(n / g as i128), i64::try_from(d / g as i128)) {
        (Ok(nn), Ok(dd)) => WireRational::from_reduced(nn, dd),
        _ => WireRational::from_reduced(0, 1),
    }
}

/// `frameDuration` (seconds per frame) -> rational frames-per-second rate.
fn fps_from_frame_duration(raw: &str) -> Option<WireRational> {
    let (n, d) = parse_fcpxml_rational(raw)?;
    if n <= 0 || d <= 0 {
        return None;
    }
    let g = gcd_u128_local(n as u128, d as u128);
    let (num, den) = (d / g as i128, n / g as i128);
    let (num_i, den_i) = (i64::try_from(num).ok()?, i64::try_from(den).ok()?);
    // Snap near-NTSC decimal spellings to their canonical rational rates.
    let approx = num_i as f64 / den_i.max(1) as f64;
    if (approx - 23.976).abs() < 0.02 {
        Some(WireRational::from_reduced(24000, 1001))
    } else if (approx - 29.97).abs() < 0.02 {
        Some(WireRational::from_reduced(30000, 1001))
    } else if (approx - 59.94).abs() < 0.02 {
        Some(WireRational::from_reduced(60000, 1001))
    } else {
        Some(WireRational::from_reduced(num_i, den_i))
    }
}

/// Pending timeline clip holding raw FCPXML rationals until the format rate resolves.
struct PendingClip {
    name: String,
    lane: i32,
    is_audio: bool,
    asset_ref: Option<String>,
    title_text: Option<String>,
    offset: Option<(i128, i128)>,
    start: Option<(i128, i128)>,
    duration: Option<(i128, i128)>,
}

struct PendingMarker {
    label: String,
    start: Option<(i128, i128)>,
    duration: Option<(i128, i128)>,
}

enum SpineOp {
    Clip(PendingClip),
    Gap {
        offset: Option<(i128, i128)>,
        duration: Option<(i128, i128)>,
    },
}

fn ensure_track(
    tracks: &mut BTreeMap<String, Track>,
    order: &mut Vec<String>,
    tid: &str,
    display: String,
    kind: TrackKind,
) {
    if tracks.contains_key(tid) {
        return;
    }
    order.push(tid.to_string());
    tracks.insert(
        tid.to_string(),
        Track {
            name: display,
            kind,
            locked: false,
            enabled: true,
            mix: if kind == TrackKind::Audio {
                Some(TrackMix {
                    gain_db: 0.0,
                    pan: 0.0,
                })
            } else {
                None
            },
            extensions: None,
        },
    );
}

/// Import a multi-track Final Cut Pro XML (`.fcpxml` v1.11) into an OVP v4 Project + Loss Report.
///
/// Real XML parsing via `xml-rs`: resources resolve the rational format rate/size, spine and
/// connected lanes keep relative start/source-time/duration, markers and escaped names survive,
/// and every media clip stays an offline placeholder retaining its locator (`asset@src` or nested
/// `media-rep@src`) for later explicit user relink. No file or network access is attempted.
/// Unsupported effects, retiming (`timeMap`/`conform-rate`), transitions and other dropped
/// constructs each get an explicit loss entry. Malformed XML returns an error.
pub fn import_fcpxml(xml: &str) -> OvpResult<(Project, LossReport)> {
    let mut report = LossReport::new("fcpxml-1.11", "import");

    // ---- First pass: event-driven parse into order-preserving pending ops ----
    let mut formats: BTreeMap<String, (i64, i64, WireRational)> = BTreeMap::new();
    let mut assets: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut seq_format: Option<String> = None;
    let mut event_name: Option<String> = None;
    let mut project_name: Option<String> = None;
    let mut ops: Vec<SpineOp> = Vec::new();
    let mut pending_markers: Vec<PendingMarker> = Vec::new();

    let mut stack: Vec<String> = Vec::new();
    // Each depth stores the delta from local time to sequence elapsed time.
    let mut clocks = vec![Rational::ZERO];
    let mut primary_end = Rational::ZERO;
    let mut root_seen = false;
    let mut pending_asset: Option<(String, String, String)> = None;
    let mut active_title: Option<usize> = None;
    let mut in_title_text = false;
    let mut clip_stack: Vec<String> = Vec::new();
    let mut clip_seq: usize = 0;
    let mut skip_until_depth: Option<usize> = None;

    const EFFECT_ELTS: &[&str] = &[
        "effect",
        "filter-video",
        "filter-audio",
        "video-effect",
        "audio-effect",
        "adjust-transform",
        "adjust-crop",
        "adjust-distort",
        "adjust-volume",
    ];
    const RETIME_ELTS: &[&str] = &["timeMap", "conform-rate"];

    for ev in EventReader::new(xml.as_bytes()).into_iter() {
        let ev = ev.map_err(|e| {
            OvpError::new(ErrorCode::SchemaInvalid, format!("FCPXML XML parse: {e}"))
        })?;
        match ev {
            XmlEvent::StartElement {
                name, attributes, ..
            } => {
                let local = name.local_name.clone();
                let parent = *clocks.last().unwrap();
                clocks.push(parent);
                stack.push(local.clone());
                if skip_until_depth.is_some() {
                    continue;
                }
                if !root_seen {
                    root_seen = true;
                    if local != "fcpxml" {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            format!("FCPXML root must be <fcpxml>, found <{local}>"),
                        ));
                    }
                    continue;
                }
                let in_sequence = stack.iter().any(|e| e == "sequence");
                let time = |key| -> OvpResult<Option<Rational>> {
                    elem_attr(&attributes, key)
                        .and_then(parse_fcpxml_rational)
                        .map(|(n, d)| Ok(Rational::new(n, d)?))
                        .transpose()
                };
                let pair = |t: Rational| (t.numer(), t.denom());
                let mut offset = None;
                if local == "sequence" {
                    primary_end = Rational::ZERO;
                    *clocks.last_mut().unwrap() =
                        Rational::ZERO.checked_sub(time("tcStart")?.unwrap_or(Rational::ZERO))?;
                } else if in_sequence
                    && matches!(
                        local.as_str(),
                        "asset-clip" | "title" | "gap" | "clip" | "ref-clip"
                    )
                {
                    let primary = stack.iter().rev().nth(1).is_some_and(|s| s == "spine")
                        && elem_attr(&attributes, "lane").unwrap_or("0") == "0";
                    let position = match time("offset")? {
                        Some(t) => parent.checked_add(t)?,
                        None if primary => primary_end,
                        None => parent,
                    };
                    if primary {
                        primary_end =
                            position.checked_add(time("duration")?.unwrap_or(Rational::ZERO))?;
                    }
                    offset = Some(pair(position));
                    *clocks.last_mut().unwrap() =
                        position.checked_sub(time("start")?.unwrap_or(Rational::ZERO))?;
                }
                match local.as_str() {
                    "format" => {
                        let id = elem_attr(&attributes, "id").unwrap_or("r1").to_string();
                        let w = elem_attr(&attributes, "width")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(1920);
                        let h = elem_attr(&attributes, "height")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(1080);
                        let rate = elem_attr(&attributes, "frameDuration")
                            .and_then(fps_from_frame_duration)
                            .unwrap_or_else(|| WireRational::from_reduced(24000, 1001));
                        formats.insert(id, (w, h, rate));
                    }
                    "asset" => {
                        pending_asset = Some((
                            elem_attr(&attributes, "id").unwrap_or("").to_string(),
                            elem_attr(&attributes, "name")
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Asset")
                                .to_string(),
                            elem_attr(&attributes, "src").unwrap_or("").to_string(),
                        ));
                    }
                    "media-rep" => {
                        if let Some((_, _, src)) = pending_asset.as_mut() {
                            let kind = elem_attr(&attributes, "kind").unwrap_or("");
                            let rep_src = elem_attr(&attributes, "src").unwrap_or("");
                            if !rep_src.is_empty() && (src.is_empty() || kind == "original-media") {
                                *src = rep_src.to_string();
                            }
                        }
                    }
                    "event" => {
                        if event_name.is_none() {
                            event_name = elem_attr(&attributes, "name").map(|s| s.to_string());
                        }
                    }
                    "project" => {
                        if project_name.is_none() {
                            project_name = elem_attr(&attributes, "name").map(|s| s.to_string());
                        }
                    }
                    "sequence" => {
                        if seq_format.is_some() {
                            report.add_loss(
                                "dropped",
                                "timeline",
                                "sequence.fcpxml",
                                "Additional FCPXML sequence ignored; only the first sequence is imported",
                            );
                        } else {
                            seq_format = elem_attr(&attributes, "format").map(|s| s.to_string());
                        }
                    }
                    "asset-clip" => {
                        if !in_sequence {
                            continue;
                        }
                        clip_seq += 1;
                        clip_stack.push(format!("fcpx_c{clip_seq}"));
                        let lane_text = elem_attr(&attributes, "lane").unwrap_or("0");
                        let lane: i32 = match lane_text.parse::<i64>() {
                            Ok(v) => match i32::try_from(v) {
                                Ok(l) => l,
                                Err(_) => {
                                    report.add_loss(
                                        "approximated",
                                        clip_stack.last().cloned().unwrap_or_else(|| "timeline".to_string()),
                                        "clip.lane",
                                        format!("FCPXML lane {lane_text} exceeds range; imported on lane 0"),
                                    );
                                    0
                                }
                            },
                            Err(_) => 0,
                        };
                        let role = elem_attr(&attributes, "role").unwrap_or("");
                        let is_audio = lane < 0 || matches!(role, "dialogue" | "music" | "effects");
                        let clip_name = elem_attr(&attributes, "name")
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Clip")
                            .to_string();
                        if elem_attr(&attributes, "duration").is_none() {
                            report.add_loss(
                                "approximated",
                                clip_stack.last().cloned().unwrap_or_else(|| "timeline".to_string()),
                                "clip.duration",
                                "FCPXML clip has no duration; defaulted to one frame (one second of audio)",
                            );
                        }
                        ops.push(SpineOp::Clip(PendingClip {
                            name: clip_name,
                            lane,
                            is_audio,
                            asset_ref: elem_attr(&attributes, "ref").map(|s| s.to_string()),
                            title_text: None,
                            offset,
                            start: elem_attr(&attributes, "start").and_then(parse_fcpxml_rational),
                            duration: elem_attr(&attributes, "duration")
                                .and_then(parse_fcpxml_rational),
                        }));
                    }
                    "title" => {
                        if !in_sequence {
                            continue;
                        }
                        clip_seq += 1;
                        clip_stack.push(format!("fcpx_c{clip_seq}"));
                        let lane_text = elem_attr(&attributes, "lane").unwrap_or("0");
                        let lane: i32 = match lane_text.parse::<i64>() {
                            Ok(v) => match i32::try_from(v) {
                                Ok(l) => l,
                                Err(_) => {
                                    report.add_loss(
                                        "approximated",
                                        clip_stack.last().cloned().unwrap_or_else(|| "timeline".to_string()),
                                        "clip.lane",
                                        format!("FCPXML lane {lane_text} exceeds range; imported on lane 0"),
                                    );
                                    0
                                }
                            },
                            Err(_) => 0,
                        };
                        let title_name = elem_attr(&attributes, "name")
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Title")
                            .to_string();
                        if elem_attr(&attributes, "duration").is_none() {
                            report.add_loss(
                                "approximated",
                                clip_stack
                                    .last()
                                    .cloned()
                                    .unwrap_or_else(|| "timeline".to_string()),
                                "clip.duration",
                                "FCPXML title has no duration; defaulted to one frame",
                            );
                        }
                        ops.push(SpineOp::Clip(PendingClip {
                            name: title_name,
                            lane,
                            is_audio: lane < 0,
                            asset_ref: None,
                            title_text: Some(String::new()),
                            offset,
                            start: elem_attr(&attributes, "start").and_then(parse_fcpxml_rational),
                            duration: elem_attr(&attributes, "duration")
                                .and_then(parse_fcpxml_rational),
                        }));
                        active_title = Some(ops.len() - 1);
                    }
                    "text" => {
                        if active_title.is_some() {
                            in_title_text = true;
                        }
                    }
                    "gap" => {
                        // Only spine-level gaps (no lane) advance the primary cursor.
                        if stack.len() >= 2
                            && stack[stack.len() - 2] == "spine"
                            && elem_attr(&attributes, "lane").is_none()
                        {
                            if elem_attr(&attributes, "duration").is_none() {
                                report.add_loss(
                                    "approximated",
                                    "timeline",
                                    "gap.duration",
                                    "FCPXML gap has no duration; treated as zero length",
                                );
                            }
                            ops.push(SpineOp::Gap {
                                offset,
                                duration: elem_attr(&attributes, "duration")
                                    .and_then(parse_fcpxml_rational),
                            });
                        }
                    }
                    "marker" => {
                        if in_sequence {
                            pending_markers.push(PendingMarker {
                                label: elem_attr(&attributes, "value")
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("Marker")
                                    .to_string(),
                                start: Some(pair(
                                    parent.checked_add(time("start")?.unwrap_or(Rational::ZERO))?,
                                )),
                                duration: elem_attr(&attributes, "duration")
                                    .and_then(parse_fcpxml_rational),
                            });
                        }
                    }
                    "transition" => {
                        if in_sequence {
                            report.add_loss(
                                "dropped",
                                "timeline",
                                "transition.fcpxml",
                                "FCPXML transition omitted; OVP endpoints are not recoverable from offset/duration alone",
                            );
                        }
                    }
                    "audition" | "multicam" => {
                        if in_sequence {
                            let path = clip_stack
                                .last()
                                .cloned()
                                .unwrap_or_else(|| "timeline".to_string());
                            report.add_loss(
                                "dropped",
                                path,
                                format!("{local}.fcpxml"),
                                format!(
                                    "FCPXML <{local}> alternates omitted; only explicitly listed spine clips are imported"
                                ),
                            );
                            skip_until_depth = Some(stack.len());
                        }
                    }
                    "caption" => {
                        if in_sequence {
                            let path = clip_stack
                                .last()
                                .cloned()
                                .unwrap_or_else(|| "timeline".to_string());
                            report.add_loss(
                                "dropped",
                                path,
                                "caption.fcpxml",
                                "FCPXML caption omitted; caption tracks are not representable in OVP",
                            );
                        }
                    }
                    "sync-clip" | "ref-clip" => {
                        if in_sequence {
                            let path = clip_stack
                                .last()
                                .cloned()
                                .unwrap_or_else(|| "timeline".to_string());
                            report.add_loss(
                                "approximated",
                                path,
                                format!("{local}.fcpxml"),
                                format!("FCPXML <{local}> wrapper flattened; nested media imports as plain clips"),
                            );
                        }
                    }
                    "text-style" => {
                        let path = clip_stack
                            .last()
                            .cloned()
                            .unwrap_or_else(|| "timeline".to_string());
                        report.add_loss(
                            "approximated",
                            path,
                            "title.style",
                            "FCPXML text styling omitted; plain title text is preserved",
                        );
                    }
                    e if EFFECT_ELTS.contains(&e) => {
                        let path = clip_stack
                            .last()
                            .cloned()
                            .unwrap_or_else(|| "timeline".to_string());
                        report.add_loss(
                            "dropped",
                            path,
                            "clip.effects",
                            format!("FCPXML <{e}> omitted from import"),
                        );
                    }
                    r if RETIME_ELTS.contains(&r) => {
                        let path = clip_stack
                            .last()
                            .cloned()
                            .unwrap_or_else(|| "timeline".to_string());
                        report.add_loss(
                            "dropped",
                            path,
                            "clip.retiming",
                            format!("FCPXML <{r}> retiming omitted; constant 1x speed assumed"),
                        );
                    }
                    _ => {}
                }
            }
            XmlEvent::EndElement { name } => {
                let local = name.local_name;
                if local == "asset" {
                    if let Some((id, aname, src)) = pending_asset.take() {
                        if !id.is_empty() {
                            assets.insert(id, (aname, src));
                        }
                    }
                } else if local == "title" {
                    clip_stack.pop();
                    active_title = None;
                    in_title_text = false;
                } else if local == "text" {
                    in_title_text = false;
                } else if local == "asset-clip" {
                    clip_stack.pop();
                }
                clocks.pop();
                if stack.last().is_some_and(|top| *top == local) {
                    stack.pop();
                } else if let Some(pos) = stack.iter().rposition(|e| *e == local) {
                    stack.truncate(pos);
                }
                if let Some(depth) = skip_until_depth {
                    if stack.len() < depth {
                        skip_until_depth = None;
                    }
                }
            }
            XmlEvent::Characters(s) | XmlEvent::CData(s) => {
                if skip_until_depth.is_none() && in_title_text {
                    if let Some(idx) = active_title {
                        if let Some(SpineOp::Clip(t)) = ops.get_mut(idx) {
                            if let Some(txt) = t.title_text.as_mut() {
                                txt.push_str(&s);
                            }
                        }
                    }
                }
            }
            XmlEvent::Whitespace(_)
            | XmlEvent::Comment(_)
            | XmlEvent::ProcessingInstruction { .. }
            | XmlEvent::StartDocument { .. }
            | XmlEvent::EndDocument => {}
        }
    }

    if !root_seen {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "FCPXML XML parse: no <fcpxml> root element",
        ));
    }

    // ---- Second pass: resolve resources, then materialize ops in document order ----
    let (mut width, mut height, mut fps) =
        (1920i64, 1080i64, WireRational::from_reduced(24000, 1001));
    if let Some(f) = seq_format.as_ref().and_then(|id| formats.get(id)) {
        width = f.0;
        height = f.1;
        fps = f.2;
    } else if let Some((_, f)) = formats.iter().next() {
        width = f.0;
        height = f.1;
        fps = f.2;
    }

    let mut tracks: BTreeMap<String, Track> = BTreeMap::new();
    let mut track_order: Vec<String> = vec!["v1".into()];
    tracks.insert(
        "v1".into(),
        Track {
            name: "Video 1".into(),
            kind: TrackKind::Video,
            locked: false,
            enabled: true,
            mix: None,
            extensions: None,
        },
    );
    let mut clips: BTreeMap<String, Clip> = BTreeMap::new();
    let mut markers_map: BTreeMap<String, Marker> = BTreeMap::new();
    let mut cursor = 0i64;

    let range_err = |what: &str| {
        OvpError::new(
            ErrorCode::NumberRange,
            format!("FCPXML {what} exceeds range"),
        )
    };
    for op in ops {
        match op {
            SpineOp::Gap { offset, duration } => {
                let len = duration
                    .map(|(n, d)| secs_to_frames(n, d, fps))
                    .unwrap_or(0);
                let end = match offset {
                    Some((n, d)) => secs_to_frames(n, d, fps)
                        .checked_add(len)
                        .ok_or_else(|| range_err("gap end"))?,
                    None => cursor
                        .checked_add(len)
                        .ok_or_else(|| range_err("gap end"))?,
                };
                cursor = cursor.max(end);
            }
            SpineOp::Clip(p) => {
                let (tid, display) = if p.lane == 0 {
                    ("v1".to_string(), "Video 1".to_string())
                } else if p.lane > 0 {
                    let lane_no = p
                        .lane
                        .checked_add(1)
                        .ok_or_else(|| range_err("video lane"))?;
                    (format!("v{lane_no}"), format!("Video {lane_no}"))
                } else {
                    (
                        format!("a{}", p.lane.unsigned_abs()),
                        format!("Audio {}", p.lane.unsigned_abs()),
                    )
                };
                ensure_track(
                    &mut tracks,
                    &mut track_order,
                    &tid,
                    display,
                    if p.is_audio {
                        TrackKind::Audio
                    } else {
                        TrackKind::Video
                    },
                );
                let len = p
                    .duration
                    .map(|(n, d)| {
                        if p.is_audio {
                            secs_to_samples(n, d)
                        } else {
                            secs_to_frames(n, d, fps)
                        }
                    })
                    .unwrap_or_else(|| {
                        if p.is_audio {
                            AUDIO_RATE as i64
                        } else {
                            secs_to_frames(1, 1, fps)
                        }
                    })
                    .max(1);
                let start = if p.is_audio {
                    p.offset
                        .map(|(n, d)| secs_to_samples(n, d))
                        .unwrap_or(0)
                        .max(0)
                } else if p.lane == 0 {
                    let s = p
                        .offset
                        .map(|(n, d)| secs_to_frames(n, d, fps))
                        .unwrap_or(cursor)
                        .max(0);
                    let st = s.max(cursor);
                    cursor = st
                        .checked_add(len)
                        .ok_or_else(|| range_err("spine clip end"))?;
                    st
                } else {
                    p.offset
                        .map(|(n, d)| secs_to_frames(n, d, fps))
                        .unwrap_or(0)
                        .max(0)
                };
                let cid = format!("fcpx_c{}", clips.len() + 1);
                let source_in = p
                    .start
                    .map(|(n, d)| reduce_wire(n, d))
                    .unwrap_or_else(|| WireRational::from_reduced(0, 1));
                let source = if let Some(text) = p.title_text {
                    ClipSource::Text {
                        text,
                        style_id: "fcpxml-default".into(),
                    }
                } else {
                    let locator = match p.asset_ref.as_ref().and_then(|r| assets.get(r)) {
                        Some((_, src)) if !src.is_empty() => src.clone(),
                        Some(_) => "(empty media locator)".to_string(),
                        None => {
                            format!("(unresolved ref {})", p.asset_ref.as_deref().unwrap_or("?"))
                        }
                    };
                    report.add_loss(
                        "approximated",
                        &cid,
                        "media.relinkRequired",
                        format!(
                            "FCPXML clip '{}' imported as offline placeholder awaiting explicit user relink; locator retained with no file or network access: {}",
                            p.name, locator
                        ),
                    );
                    ClipSource::Placeholder {
                        brief: format!("Relink FCPXML clip: {} [{}]", p.name, locator),
                        media_kind: if p.is_audio {
                            PlaceholderKind::Audio
                        } else {
                            PlaceholderKind::Video
                        },
                    }
                };
                let offline = matches!(source, ClipSource::Placeholder { .. })
                    .then(|| crate::relink::offline_info(source_in, None))
                    .flatten();
                clips.insert(
                    cid,
                    Clip {
                        name: p.name,
                        track_id: tid,
                        source,
                        start,
                        length: len,
                        source_in: WireRational::from_reduced(0, 1),
                        speed: WireRational::from_reduced(1, 1),
                        enabled: true,
                        effects: BTreeMap::new(),
                        effect_order: vec![],
                        link_group: None,
                        extensions: offline,
                        fades: None,
                    },
                );
                report.preserved_clips += 1;
            }
        }
    }

    for (idx, m) in pending_markers.into_iter().enumerate() {
        let frame = m
            .start
            .map(|(n, d)| secs_to_frames(n, d, fps))
            .unwrap_or(0)
            .max(0);
        let length = m
            .duration
            .map(|(n, d)| secs_to_frames(n, d, fps))
            .unwrap_or(0)
            .max(0);
        markers_map.insert(
            format!("m_{}", idx + 1),
            Marker {
                label: m.label,
                kind: MarkerKind::Note,
                frame,
                length,
            },
        );
        report.preserved_markers += 1;
    }

    report.preserved_tracks = tracks.len();
    let mut styles = BTreeMap::new();
    if clips
        .values()
        .any(|clip| matches!(clip.source, ClipSource::Text { .. }))
    {
        styles.insert(
            "fcpxml-default".into(),
            ovp_format::TextStyle {
                family: "HelveticaNeue-Bold".into(),
                font_hash: "0".repeat(64),
                size_px: 64.0,
                rgba: "#FFFFFFFF".into(),
                align: ovp_format::TextAlign::Center,
            },
        );
    }
    let proj = Project {
        format: "ovp".into(),
        schema_version: V5_SCHEMA_VERSION.into(),
        project_id: "fcpxml_import".into(),
        revision: 0,
        name: event_name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Imported FCPXML".into()),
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
                name: project_name
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Main Spine".into()),
                fps,
                width,
                height,
                track_order,
                tracks,
                clips,
                markers: markers_map,
                transitions: BTreeMap::new(),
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
    use ovp_format::{Asset, Cadence, Provenance, ProvenanceOrigin, Stream};

    const MULTI_TRACK_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
<fcpxml version="1.11">
  <resources>
    <format id="r1" name="FFVideoFormat720p" frameDuration="1001/30000s" width="1280" height="720" colorSpace="1-1-1 (Rec. 709)"/>
    <asset id="r2" name="A &amp; B &lt;test&gt;" hasVideo="1" hasAudio="0">
      <media-rep kind="original-media" src="media/a.mov"/>
    </asset>
    <asset id="r3" name="Wav" hasVideo="0" hasAudio="1" src="media/b.wav"/>
  </resources>
  <library>
    <event name="E1">
      <project name="P1">
        <sequence format="r1" duration="10s" tcStart="0s" tcFormat="NDF" audioLayout="stereo" audioRate="48k">
          <spine>
            <asset-clip ref="r2" name="A &amp; B &lt;test&gt;" offset="0s" start="10s" duration="1001/30000s">
              <effect name="Blur"/>
              <timeMap><timept time="0s" value="0s" interp="linear"/></timeMap>
              <asset-clip lane="1" ref="r2" name="Pip" offset="11s" start="0s" duration="2s"/>
              <asset-clip lane="-1" role="dialogue" ref="r3" name="Line" offset="528000/48000s" start="0s" duration="96000/48000s"/>
              <asset-clip lane="-2" role="dialogue" ref="r3" name="Room" offset="10s" start="0s" duration="1s"/>
              <marker start="12s" duration="1s" value="M &amp; M"/>
            </asset-clip>
            <gap name="Gap" offset="1001/30000s" duration="6000/30000s"/>
            <transition name="t1" offset="7001/30000s" duration="1001/30000s"/>
          </spine>
        </sequence>
      </project>
    </event>
  </library>
</fcpxml>
"#;

    #[test]
    fn import_parses_resources_lanes_markers_and_losses() {
        let (proj, rep) = import_fcpxml(MULTI_TRACK_XML).unwrap();
        let seq = &proj.sequences["main"];
        assert_eq!(seq.fps, WireRational::from_reduced(30000, 1001));
        assert_eq!((seq.width, seq.height), (1280, 720));
        assert_eq!(seq.track_order, vec!["v1", "v2", "a1", "a2"]);
        assert_eq!(seq.clips.len(), 4);

        let spine = &seq.clips["fcpx_c1"];
        assert_eq!(spine.name, "A & B <test>");
        assert_eq!(spine.track_id, "v1");
        assert_eq!((spine.start, spine.length), (0, 1));
        assert_eq!(spine.source_in, WireRational::from_reduced(0, 1));
        assert_eq!(
            spine.extensions.as_ref().unwrap()["studio.relink"]["sourceIn"],
            serde_json::json!(WireRational::from_reduced(10, 1))
        );
        match &spine.source {
            ClipSource::Placeholder { brief, media_kind } => {
                assert!(brief.contains("media/a.mov"), "locator retained: {brief}");
                assert_eq!(*media_kind, PlaceholderKind::Video);
            }
            other => panic!("expected placeholder, got {other:?}"),
        }

        let pip = &seq.clips["fcpx_c2"];
        assert_eq!(pip.track_id, "v2");
        assert_eq!((pip.start, pip.length), (30, 60));

        let line = &seq.clips["fcpx_c3"];
        assert_eq!(line.track_id, "a1");
        assert_eq!((line.start, line.length), (48000, 96000));
        match &line.source {
            ClipSource::Placeholder { brief, media_kind } => {
                assert!(brief.contains("media/b.wav"), "asset src retained: {brief}");
                assert_eq!(*media_kind, PlaceholderKind::Audio);
            }
            other => panic!("expected placeholder, got {other:?}"),
        }

        let room = &seq.clips["fcpx_c4"];
        assert_eq!(room.track_id, "a2");
        assert_eq!((room.start, room.length), (0, 48000));

        let marker = &seq.markers["m_1"];
        assert_eq!(marker.label, "M & M");
        assert_eq!((marker.frame, marker.length), (60, 30));

        for feature in [
            "media.relinkRequired",
            "clip.effects",
            "clip.retiming",
            "transition.fcpxml",
        ] {
            assert!(
                rep.losses.iter().any(|l| l.feature == feature),
                "missing loss {feature}: {:?}",
                rep.losses
            );
        }
        assert_eq!(rep.preserved_clips, 4);
        assert_eq!(rep.preserved_markers, 1);
        assert_eq!(rep.preserved_tracks, 4);
    }

    fn roundtrip_project() -> Project {
        let streams = BTreeMap::from([(
            "picture".to_string(),
            Stream::Video {
                index: 0,
                time_base: WireRational::from_reduced(1001, 24000),
                duration: WireRational::from_reduced(100, 1),
                width: 1280,
                height: 720,
                nominal_fps: WireRational::from_reduced(24000, 1001),
                cadence: Cadence::Cfr,
                color: "rec709".to_string(),
                start_offset: None,
                index_hash: None,
                conform: None,
            },
        )]);
        let assets = BTreeMap::from([(
            "roll".to_string(),
            Asset {
                name: "Roll".to_string(),
                uri: "media/roll.mov".to_string(),
                sha256: "ab".repeat(32),
                streams,
                provenance: Provenance {
                    origin: ProvenanceOrigin::Import,
                    parents: vec![],
                    recipe_hash: None,
                    provider: None,
                    model: None,
                    take: None,
                },
                extensions: None,
                reel: None,
                source_timecode: None,
                fingerprint: None,
                essence_hash: None,
            },
        )]);
        let mk_clip =
            |name: &str, track_id: &str, source: ClipSource, start: i64, length: i64| Clip {
                name: name.to_string(),
                track_id: track_id.to_string(),
                source,
                start,
                length,
                source_in: WireRational::from_reduced(0, 1),
                speed: WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            };
        let asset_src = || ClipSource::Asset {
            asset_id: "roll".to_string(),
            stream_id: "picture".to_string(),
        };
        let clips = BTreeMap::from([
            ("c1".to_string(), mk_clip("Take", "v1", asset_src(), 0, 48)),
            (
                "c2".to_string(),
                mk_clip("Take2", "v1", asset_src(), 72, 24),
            ),
            ("c3".to_string(), mk_clip("Pip", "v2", asset_src(), 24, 48)),
            (
                "c4".to_string(),
                mk_clip("Line", "a1", asset_src(), 48000, 48000),
            ),
            (
                "c5".to_string(),
                mk_clip(
                    "Card",
                    "v2",
                    ClipSource::Text {
                        text: "Hello <world> & friends".to_string(),
                        style_id: "s1".to_string(),
                    },
                    96,
                    24,
                ),
            ),
        ]);
        let tracks = BTreeMap::from([
            (
                "v1".to_string(),
                Track {
                    name: "Video 1".to_string(),
                    kind: TrackKind::Video,
                    locked: false,
                    enabled: true,
                    mix: None,
                    extensions: None,
                },
            ),
            (
                "v2".to_string(),
                Track {
                    name: "Video 2".to_string(),
                    kind: TrackKind::Video,
                    locked: false,
                    enabled: true,
                    mix: None,
                    extensions: None,
                },
            ),
            (
                "a1".to_string(),
                Track {
                    name: "Audio 1".to_string(),
                    kind: TrackKind::Audio,
                    locked: false,
                    enabled: true,
                    mix: Some(TrackMix {
                        gain_db: 0.0,
                        pan: 0.0,
                    }),
                    extensions: None,
                },
            ),
        ]);
        let markers = BTreeMap::from([(
            "m1".to_string(),
            Marker {
                label: "Hi & Bye".to_string(),
                kind: MarkerKind::Note,
                frame: 48,
                length: 24,
            },
        )]);
        Project {
            format: "ovp".to_string(),
            schema_version: V5_SCHEMA_VERSION.to_string(),
            project_id: "rt".to_string(),
            revision: 0,
            name: "RT".to_string(),
            blend_space: BlendSpace::Linear,
            audio_rate: AUDIO_RATE,
            color: ColorConfig::Sdr {
                working: "linear-rec709".to_string(),
                view: SdrView::Rec709Bt1886,
            },
            main_sequence_id: "main".to_string(),
            assets,
            sequences: BTreeMap::from([(
                "main".to_string(),
                Sequence {
                    name: "Main".to_string(),
                    fps: WireRational::from_reduced(24000, 1001),
                    width: 1280,
                    height: 720,
                    track_order: vec!["v1".to_string(), "v2".to_string(), "a1".to_string()],
                    tracks,
                    clips,
                    markers,
                    transitions: BTreeMap::new(),
                    extensions: None,
                },
            )]),
            styles: BTreeMap::new(),
            required_features: vec![],
            extensions: None,
        }
    }

    #[test]
    fn anchors_use_parent_source_time_and_sequence_position() {
        let mut proj = roundtrip_project();
        let seq = proj.sequences.get_mut("main").unwrap();
        let base = seq.clips.get_mut("c1").unwrap();
        base.source_in = WireRational::from_reduced(10, 1);
        base.start = 12;
        let (xml, _) = export_fcpxml(&proj, "main").unwrap();
        // Timeline position 1s - parent offset 1001/2000s + parent start 10s.
        assert!(
            xml.contains("name=\"Line\" offset=\"20999/2000s\""),
            "{xml}"
        );
        assert!(xml.contains("name=\"Pip\" offset=\"21001/2000s\""));
        assert!(xml.contains("<marker start=\"23003/2000s\""));
        let (back, _) = import_fcpxml(&xml).unwrap();
        let seq = &back.sequences["main"];
        assert_eq!(
            seq.clips.values().find(|c| c.name == "Line").unwrap().start,
            48000
        );
        assert_eq!(seq.markers["m_1"].frame, 48);
    }

    #[test]
    fn export_round_trip_preserves_supported_profile() {
        let proj = roundtrip_project();
        let (xml, _) = export_fcpxml(&proj, "main").unwrap();
        let (reimp, rep) = import_fcpxml(&xml).unwrap();
        let seq = &reimp.sequences["main"];
        assert_eq!(seq.fps, WireRational::from_reduced(24000, 1001));
        assert_eq!((seq.width, seq.height), (1280, 720));
        assert_eq!(seq.track_order, vec!["v1", "v2", "a1"]);
        assert_eq!(seq.clips.len(), 5);

        let mut v1_starts: Vec<i64> = seq
            .clips
            .values()
            .filter(|c| c.track_id == "v1")
            .map(|c| c.start)
            .collect();
        v1_starts.sort_unstable();
        assert_eq!(v1_starts, vec![0, 72]);

        let v2_asset = seq
            .clips
            .values()
            .find(|c| c.track_id == "v2" && c.name == "Pip")
            .unwrap();
        assert_eq!((v2_asset.start, v2_asset.length), (24, 48));
        match &v2_asset.source {
            ClipSource::Placeholder { brief, .. } => {
                assert!(brief.contains("media/roll.mov"), "{brief}")
            }
            other => panic!("expected placeholder, got {other:?}"),
        }

        let audio = seq.clips.values().find(|c| c.track_id == "a1").unwrap();
        assert_eq!((audio.start, audio.length), (48000, 48000));

        let title = seq.clips.values().find(|c| c.name == "Card").unwrap();
        match &title.source {
            ClipSource::Text { text, .. } => assert_eq!(text, "Hello <world> & friends"),
            other => panic!("expected text, got {other:?}"),
        }

        let marker = seq
            .markers
            .values()
            .find(|m| m.label == "Hi & Bye")
            .unwrap();
        assert_eq!((marker.frame, marker.length), (48, 24));

        assert!(rep
            .losses
            .iter()
            .any(|l| l.feature == "media.relinkRequired"));
        assert_eq!(rep.preserved_clips, 5);
        assert_eq!(rep.preserved_markers, 1);
    }

    #[test]
    fn retimes_emit_exact_time_maps_with_per_lane_losses() {
        let mut proj = roundtrip_project();
        let seq = proj.sequences.get_mut("main").unwrap();
        // Spine 2x, spine reverse, connected freeze, half-speed audio.
        seq.clips.get_mut("c1").unwrap().speed = WireRational::from_reduced(2, 1);
        let reverse = seq.clips.get_mut("c2").unwrap();
        reverse.speed = WireRational::from_reduced(-1, 1);
        reverse.source_in = WireRational::from_reduced(23023, 24000);
        seq.clips.get_mut("c4").unwrap().speed = WireRational::from_reduced(1, 2);
        seq.clips.get_mut("c3").unwrap().speed = WireRational::from_reduced(0, 1);
        let (xml, rep) = export_fcpxml(&proj, "main").unwrap();
        assert!(
            xml.contains("<timeMap>"),
            "retimed clips carry maps:\n{xml}"
        );
        assert!(
            xml.contains("value=\"1001/250s\""),
            "2x endpoint exact:\n{xml}"
        );
        assert!(
            xml.contains("<timept time=\"1001/1000s\" value=\"0s\" interp=\"linear\"/>")
                && xml.contains("<timept time=\"1s\" value=\"1/2s\" interp=\"linear\"/>")
                && !xml.contains("value=\"-"),
            "reverse endpoint exact:\n{xml}"
        );
        let retimes: Vec<_> = rep
            .losses
            .iter()
            .filter(|l| l.feature == "clip.retiming")
            .collect();
        assert_eq!(retimes.len(), 4, "every lane reports: {retimes:?}");
        assert!(retimes.iter().any(|l| l.detail.contains("reverse")));
        assert!(retimes.iter().any(|l| l.detail.contains("freeze")));
        // Constant 1x footage is byte-identical to the old normal export.
        let proj2 = roundtrip_project();
        let (xml2, rep2) = export_fcpxml(&proj2, "main").unwrap();
        assert!(!xml2.contains("timeMap"));
        assert!(rep2.losses.iter().all(|l| l.feature != "clip.retiming"));
    }

    #[test]
    fn timewarp_ramp_preserves_intermediate_frame_times() {
        let mut proj = roundtrip_project();
        let fx = ovp_format::Effect {
            effect_type: "core.timewarp".into(),
            version: "1.0.0".into(),
            enabled: true,
            params: BTreeMap::from([(
                "rate".to_string(),
                serde_json::json!({"keys": [
                    {"at": 0, "value": 1.0, "toNext": "linear"},
                    {"at": 24, "value": 2.0, "toNext": "hold"}
                ]}),
            )]),
            package_hash: ovp_domain::validate::studio_package("core.timewarp"),
        };
        proj.required_features.push("core.timewarp".into());
        let seq = proj.sequences.get_mut("main").unwrap();
        let c1 = seq.clips.get_mut("c1").unwrap();
        c1.effects.insert("tw".into(), fx);
        c1.effect_order.push("tw".into());
        let (xml, rep) = export_fcpxml(&proj, "main").unwrap();
        assert_eq!(xml.matches("<timept ").count(), 26);
        // At frame 12 the sum is 12 + (0 + ... + 11)/24 = 14.75 frames.
        assert!(
            xml.contains("<timept time=\"1001/2000s\" value=\"59059/96000s\" interp=\"linear\"/>")
        );
        assert!(
            rep.losses
                .iter()
                .any(|l| l.feature == "clip.retiming" && l.detail.contains("variable-rate")),
            "ramp reported: {:?}",
            rep.losses
        );
    }

    #[test]
    fn malformed_xml_returns_error() {
        assert!(import_fcpxml("").is_err());
        assert!(import_fcpxml("just some text").is_err());
        assert!(import_fcpxml("<fcpxml><unclosed>").is_err());
        assert!(import_fcpxml("<otio/>").is_err());
    }

    #[test]
    fn out_of_range_lane_reports_loss_and_defaults() {
        let xml = MULTI_TRACK_XML.replace("lane=\"1\"", "lane=\"99999999999\"");
        let (_, rep) = import_fcpxml(&xml).unwrap();
        assert!(
            rep.losses.iter().any(|l| l.feature == "clip.lane"),
            "lane overflow reported: {:?}",
            rep.losses
        );
    }

    #[test]
    fn empty_names_default() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<fcpxml version="1.11">
  <resources>
    <format id="r1" name="F" frameDuration="1001/24000s" width="1280" height="720"/>
  </resources>
  <library>
    <event name="">
      <project name="">
        <sequence format="r1" duration="10s" tcStart="0s" tcFormat="NDF" audioLayout="stereo" audioRate="48k">
          <spine>
            <asset-clip ref="r9" name="" offset="0s" start="0s" duration="1001/24000s"/>
            <marker start="0s" duration="1s" value=""/>
          </spine>
        </sequence>
      </project>
    </event>
  </library>
</fcpxml>"#;
        let (proj, _) = import_fcpxml(xml).unwrap();
        assert_eq!(proj.name, "Imported FCPXML");
        assert_eq!(proj.sequences["main"].name, "Main Spine");
        let clip = proj.sequences["main"].clips.values().next().unwrap();
        assert_eq!(clip.name, "Clip");
        assert_eq!(proj.sequences["main"].markers["m_1"].label, "Marker");
    }

    #[test]
    fn extras_on_cuts_use_the_incoming_parent_clock() {
        // 23.976 fps gives exactly 2002 audio samples per frame. Distinct
        // source clocks expose wrong parents even when re-import hides them.
        for (second_start, cut, expected) in [(48, 48, "7s"), (72, 48, "0s"), (72, 72, "7s")] {
            let mut project = roundtrip_project();
            let seq = project.sequences.get_mut("main").unwrap();
            seq.clips.get_mut("c1").unwrap().source_in = WireRational::from_reduced(1, 1);
            let next = seq.clips.get_mut("c2").unwrap();
            next.start = second_start;
            next.source_in = WireRational::from_reduced(7, 1);
            let pip = seq.clips.get_mut("c3").unwrap();
            pip.start = cut;
            pip.length = 12;
            seq.clips.get_mut("c4").unwrap().start = cut * 2002;
            seq.markers.get_mut("m1").unwrap().frame = cut;
            let (xml, _) = export_fcpxml(&project, "main").unwrap();
            for child in [
                format!("name=\"Pip\" offset=\"{expected}\""),
                format!("name=\"Line\" offset=\"{expected}\""),
                format!("<marker start=\"{expected}\""),
            ] {
                assert!(
                    xml.contains(&child),
                    "missing {child} at frame {cut}\n{xml}"
                );
            }
            let (back, _) = import_fcpxml(&xml).unwrap();
            let main = &back.sequences["main"];
            assert_eq!(main.markers["m_1"].frame, cut);
            let start = |name: &str| main.clips.values().find(|c| c.name == name).unwrap().start;
            assert_eq!((start("Pip"), start("Line")), (cut, cut * 2002));
        }
    }

    #[test]
    fn non_asset_spine_uses_its_own_clock_for_all_children() {
        for parent in [
            ClipSource::Placeholder {
                brief: "Intro".into(),
                media_kind: ovp_format::PlaceholderKind::Video,
            },
            ClipSource::Generator,
            ClipSource::Text {
                text: "Intro".into(),
                style_id: "s1".into(),
            },
            ClipSource::Sequence {
                sequence_id: "other".into(),
            },
        ] {
            let mut proj = roundtrip_project();
            let seq = proj.sequences.get_mut("main").unwrap();
            seq.clips.get_mut("c1").unwrap().source = parent;
            seq.clips.get_mut("c2").unwrap().start = 48;
            seq.markers.insert(
                "intro".into(),
                Marker {
                    frame: 10,
                    length: 1,
                    kind: MarkerKind::Note,
                    label: "Intro".into(),
                },
            );
            let (xml, _) = export_fcpxml(&proj, "main").unwrap();
            assert!(
                !xml.contains("start=\"-") && !xml.contains("offset=\"-"),
                "{xml}"
            );
            let (back, _) = import_fcpxml(&xml).unwrap();
            let main = &back.sequences["main"];
            let start = |name: &str| main.clips.values().find(|c| c.name == name).unwrap().start;
            assert_eq!((start("Pip"), start("Line")), (24, 48000));
            for (name, frame) in [("Intro", 10), ("Hi & Bye", 48)] {
                assert_eq!(
                    main.markers
                        .values()
                        .find(|m| m.label == name)
                        .unwrap()
                        .frame,
                    frame,
                    "{xml}"
                );
            }
        }
    }

    #[test]
    fn preceding_gap_and_marker_extras_roundtrip() {
        let mut proj = roundtrip_project();
        let seq = proj.sequences.get_mut("main").unwrap();
        seq.clips.get_mut("c1").unwrap().start = 120;
        seq.clips.get_mut("c2").unwrap().start = 240;
        seq.clips.get_mut("c5").unwrap().start = 300;
        let mk = |name: &str, track: &str, start: i64, length: i64| Clip {
            name: name.into(),
            track_id: track.into(),
            source: ClipSource::Asset {
                asset_id: "roll".into(),
                stream_id: "picture".into(),
            },
            start,
            length,
            source_in: WireRational::from_reduced(0, 1),
            speed: WireRational::from_reduced(1, 1),
            enabled: true,
            effects: BTreeMap::new(),
            effect_order: vec![],
            link_group: None,
            extensions: None,
            fades: None,
        };
        seq.clips.insert("early".into(), mk("Early", "v2", 0, 24));
        seq.clips
            .insert("early_a".into(), mk("EarlyAudio", "a1", 0, 48000));
        seq.clips.insert("mid".into(), mk("Mid", "v2", 180, 12));
        seq.markers.insert(
            "pre".into(),
            Marker {
                label: "Pre".into(),
                kind: MarkerKind::Note,
                frame: 0,
                length: 5,
            },
        );
        let (xml, _) = export_fcpxml(&proj, "main").unwrap();
        assert!(
            !xml.contains("offset=\"-"),
            "no negative local offsets:\n{xml}"
        );
        let (back, _) = import_fcpxml(&xml).unwrap();
        let seq = &back.sequences["main"];
        let at = |name: &str| seq.clips.values().find(|c| c.name == name).unwrap().start;
        assert_eq!(at("Early"), 0);
        assert_eq!(at("EarlyAudio"), 0);
        assert_eq!(at("Mid"), 180);
        assert_eq!(at("Line"), 48000);
        assert_eq!(
            seq.markers
                .values()
                .find(|m| m.label == "Pre")
                .unwrap()
                .frame,
            0
        );
        assert_eq!(
            seq.markers
                .values()
                .find(|m| m.label == "Hi & Bye")
                .unwrap()
                .frame,
            48
        );
    }

    #[test]
    fn audio_only_timeline_base_covers_extras() {
        let mut proj = roundtrip_project();
        let seq = proj.sequences.get_mut("main").unwrap();
        seq.tracks.remove("v1");
        seq.tracks.remove("v2");
        seq.track_order = vec!["a1".into()];
        seq.clips.retain(|_, c| c.track_id == "a1");
        seq.markers.clear();
        let (xml, _) = export_fcpxml(&proj, "main").unwrap();
        assert!(
            xml.contains("name=\"TimelineBase\" offset=\"0s\" duration=\"2s\""),
            "covering TimelineBase:\n{xml}"
        );
        let (back, _) = import_fcpxml(&xml).unwrap();
        let audio = back.sequences["main"]
            .clips
            .values()
            .find(|c| c.track_id == "a1")
            .unwrap();
        assert_eq!((audio.start, audio.length), (48000, 48000));
    }
}
