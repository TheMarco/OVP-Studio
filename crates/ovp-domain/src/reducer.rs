//! Pure atomic OVP transaction reducer.

use crate::diff::changed_paths;
use crate::validate::{clip_end, clip_handle, validate_snapshot};
use ovp_format::{
    digest_serialize, is_valid_id, now_utc_iso, Clip, ClipFades, ClipSource, EditEdge, EditMode,
    ErrorCode, Operation, OvpError, OvpResult, ParamValue, Project, Receipt, ReceiptStatus,
    RemoveMode, Sequence, Stream, TimeMode, TimelineEdit, TrackKind, TrackMix, Transaction,
    TransitionKind, SCHEMA_VERSION,
};
use ovp_time::{frame_sample, Rational, MAX_SAFE_INT};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn check_audio_speed(kind: TrackKind, numerator: i64, sequence: &str, clip: &str) -> OvpResult<()> {
    if kind == TrackKind::Audio && numerator <= 0 {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            "Audio speed must be positive. Reverse and freeze require video.",
        )
        .with_path(format!("/sequences/{sequence}/clips/{clip}/speed")));
    }
    Ok(())
}

// Rates describe the intervals between displayed frames. Reversing frame L-1
// onto zero therefore reflects rate sample L-2 onto zero, including handles.
fn mirror_active_ramp(clip: &mut Clip) -> OvpResult<()> {
    use ovp_format::{Interpolation, Keyframe};
    for fx in clip
        .effects
        .values_mut()
        .filter(|fx| fx.enabled && fx.effect_type == "core.timewarp")
    {
        let rate = fx
            .params
            .get_mut("rate")
            .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "missing rate"))?;
        let ParamValue::Curve(mut curve) = crate::validate::parse_param_value(rate)? else {
            continue;
        };
        let keys = std::mem::take(&mut curve.keys);
        for (i, b) in keys.iter().enumerate().rev() {
            let a = i.checked_sub(1).map(|prev| &keys[prev]);
            let at = clip.length - 2 - b.at;
            if !(-MAX_SAFE_INT..=MAX_SAFE_INT).contains(&at) {
                return Err(OvpError::new(
                    ErrorCode::InvalidCurve,
                    "reversed rate key outside frame range",
                ));
            }
            curve.keys.push(Keyframe {
                at,
                value: b.value,
                generated: b.generated,
                to_next: a.map_or(Interpolation::Hold, |k| k.to_next),
            });
            // A hold jumps at the right key, so its reflection jumps one
            // sample after that key. Adjacent keys already express the jump.
            if let Some(prev) = a {
                if prev.to_next == Interpolation::Hold
                    && b.at - prev.at > 1
                    && b.value != prev.value
                {
                    curve.keys.push(Keyframe {
                        at: at + 1,
                        value: prev.value,
                        generated: false,
                        to_next: Interpolation::Hold,
                    });
                }
            }
        }
        *rate = serde_json::to_value(curve)
            .map_err(|e| OvpError::new(ErrorCode::InvalidCurve, e.to_string()))?;
    }
    Ok(())
}

fn ensure_unlocked(seq: &Sequence, track_id: &str) -> OvpResult<TrackKind> {
    let tr = seq
        .tracks
        .get(track_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("track {track_id} not found")))?;
    if tr.locked {
        return Err(OvpError::new(
            ErrorCode::TrackLocked,
            format!("track {track_id} is locked"),
        )
        .with_path(track_id));
    }
    Ok(tr.kind)
}

fn shift_clips(
    seq: &mut Sequence,
    track_id: &str,
    at: i64,
    delta: i64,
    ignore: &str,
) -> OvpResult<()> {
    for (cid, c) in &mut seq.clips {
        if cid != ignore && c.track_id == track_id && c.start >= at {
            let moved = (c.start as i128) + (delta as i128);
            if moved < 0 || moved > MAX_SAFE_INT as i128 {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    format!("shift overflow on {cid}"),
                )
                .with_path(cid));
            }
            c.start = moved as i64;
        }
    }
    Ok(())
}

/// Trims and frame-rate conversions must account for the same timed payloads,
/// including keys outside the visible clip and off-screen karaoke cues.
pub(crate) fn map_clip_times(
    clip: &mut Clip,
    map: impl Fn(i64) -> OvpResult<i64>,
) -> OvpResult<()> {
    let update = |value: &mut Value| -> OvpResult<()> {
        let at = value
            .as_i64()
            .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "invalid timed coordinate"))?;
        let moved = map(at)?;
        if !(-MAX_SAFE_INT..=MAX_SAFE_INT).contains(&moved) {
            return Err(OvpError::new(
                ErrorCode::NumberRange,
                "timed coordinate overflow",
            ));
        }
        *value = Value::from(moved);
        Ok(())
    };
    for fx in clip.effects.values_mut() {
        let pair_field = match fx.effect_type.as_str() {
            "motion.type" => Some(("words", 2)),
            "motion.mask" | "motion.depth" => Some(("maps", 1)),
            _ => None,
        };
        if let Some((field, fields)) = pair_field {
            if let Some(rows) = fx.params.get_mut(field).and_then(Value::as_array_mut) {
                for row in rows {
                    for n in row.as_array_mut().into_iter().flatten().take(fields) {
                        update(n)?;
                    }
                }
            }
        }
        for val in fx.params.values_mut() {
            if let Some(keys) = val.get_mut("keys").and_then(Value::as_array_mut) {
                for k in keys {
                    update(k.get_mut("at").ok_or_else(|| {
                        OvpError::new(ErrorCode::SchemaInvalid, "keyframe missing integer at")
                    })?)?;
                }
            }
        }
    }
    Ok(())
}

/// Shift clip-local keyframe coordinates on head trim/split without ever clamping or discarding keys.
pub(crate) fn window_clip(clip: &mut Clip, offset: i64, count: i64) -> OvpResult<()> {
    if offset != 0 {
        map_clip_times(clip, |at| {
            at.checked_sub(offset).ok_or_else(|| {
                OvpError::new(ErrorCode::NumberRange, "keyframe coordinate overflow")
            })
        })?;
    }
    clip.length = count;
    Ok(())
}

fn advance_source_in(p: &Project, seq: &Sequence, clip: &mut Clip, offset: i64) -> OvpResult<()> {
    // Offline placeholders must keep static timing until a stream is chosen.
    // Advance the imported trim instead, using the speed saved for relinking.
    if offset != 0
        && p.schema_version == ovp_format::V5_SCHEMA_VERSION
        && matches!(clip.source, ClipSource::Placeholder { .. })
    {
        let rate = crate::validate::track_rate(seq, clip)?;
        if let Some(meta) = clip
            .extensions
            .as_mut()
            .and_then(|e| e.get_mut("studio.relink"))
        {
            if let Some(origin) = meta.get("sourceIn") {
                let parse = |v: &Value| {
                    serde_json::from_value::<ovp_time::WireRational>(v.clone()).map_err(|_| {
                        OvpError::new(ErrorCode::InvalidInput, "Invalid offline clip timing")
                    })
                };
                let origin = Rational::from_wire_nonneg(parse(origin)?)?;
                let speed = match meta.get("speed") {
                    Some(v) => Rational::from_wire(parse(v)?)?,
                    None => Rational::ONE,
                };
                let next = ovp_time::source_time(origin, offset, rate, speed)?.to_wire_nonneg()?;
                meta.insert("sourceIn".into(), serde_json::json!(next));
            }
        }
        return Ok(());
    }
    if let ClipSource::Asset {
        asset_id,
        stream_id,
    } = &clip.source
    {
        if let Some(Stream::Still { .. }) = p
            .assets
            .get(asset_id)
            .and_then(|a| a.streams.get(stream_id))
        {
            return Ok(());
        }
    }
    let next = clip_handle(seq, clip, offset)?;
    clip.source_in = match next.to_wire_nonneg() {
        Ok(exact) => exact,
        Err(e)
            if next.numer() >= 0
                && clip
                    .effects
                    .values()
                    .any(|fx| fx.enabled && fx.effect_type == "core.timewarp") =>
        {
            // The integrated curve can have a denominator larger than JSON's
            // exact integer range. Only then round to the nearest nanosecond.
            let ticks = (next.to_f64() * 1_000_000_000.).round();
            if ticks > 9_007_199_254_740_991. {
                return Err(e.into());
            }
            Rational::new(ticks as i128, 1_000_000_000)?.to_wire_nonneg()?
        }
        Err(e) => return Err(e.into()),
    };
    Ok(())
}

/// Collapse [start,end) on the marker clock, including range endpoints.
/// The caller has already validated the frame interval.
pub fn extract_markers(markers: &mut BTreeMap<String, ovp_format::Marker>, start: i64, end: i64) {
    let map = |f: i64| {
        if f < start {
            f
        } else {
            f.max(end) - (end - start)
        }
    };
    markers.retain(|_, marker| {
        let out = marker.frame.saturating_add(marker.length);
        if (start..end).contains(&marker.frame) && out <= end {
            return false;
        }
        if marker.frame >= end || out > start {
            marker.frame = map(marker.frame);
            marker.length = map(out) - marker.frame;
        }
        true
    });
}

fn apply_sequence_time(
    seq: &mut Sequence,
    mode: TimeMode,
    at_frame: i64,
    frame_count: i64,
) -> OvpResult<()> {
    if at_frame < 0 || frame_count < 1 {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid sequence.time range",
        ));
    }
    let b = (at_frame as i128) + (frame_count as i128);
    if b > MAX_SAFE_INT as i128 {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            "sequence.time overflow",
        ));
    }
    let b = b as i64;
    let fps = Rational::from_wire_positive(seq.fps)?;
    let (alo, ahi) = (frame_sample(at_frame, fps)?, frame_sample(b, fps)?);
    let insert = mode == TimeMode::Insert;

    let mut shifts: BTreeMap<String, i64> = BTreeMap::new();
    let mut drops: BTreeSet<String> = BTreeSet::new();

    for (cid, clip) in &seq.clips {
        let track_kind = seq
            .tracks
            .get(&clip.track_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("track {}", clip.track_id)))?
            .kind;
        let (lo, hi) = if track_kind == TrackKind::Audio {
            (alo, ahi)
        } else {
            (at_frame, b)
        };
        let c_end = clip_end(clip)?;
        if c_end <= lo || hi == lo {
            continue;
        }
        ensure_unlocked(seq, &clip.track_id)?;
        if clip.start < lo {
            return Err(OvpError::new(
                ErrorCode::TimeCrossing,
                format!("clip {cid} crosses boundary"),
            )
            .with_path(cid));
        }
        if insert {
            shifts.insert(cid.clone(), hi - lo);
        } else if clip.start >= hi {
            shifts.insert(cid.clone(), lo - hi);
        } else {
            if c_end > hi {
                return Err(OvpError::new(
                    ErrorCode::TimeCrossing,
                    format!("clip {cid} crosses removal end"),
                )
                .with_path(cid));
            }
            drops.insert(cid.clone());
        }
    }

    for (tid, tr) in &seq.transitions {
        if drops.contains(&tr.left)
            || drops.contains(&tr.right)
            || shifts.get(&tr.left).copied().unwrap_or(0)
                != shifts.get(&tr.right).copied().unwrap_or(0)
        {
            return Err(OvpError::new(
                ErrorCode::DetachTransition,
                format!("detach transition {tid} first"),
            )
            .with_path(tid));
        }
    }

    for cid in drops {
        seq.clips.remove(&cid);
    }
    for (cid, delta) in shifts {
        let clip = seq.clips.get_mut(&cid).unwrap();
        let moved = (clip.start as i128) + (delta as i128);
        if moved < 0 || moved > MAX_SAFE_INT as i128 {
            return Err(OvpError::new(
                ErrorCode::NumberRange,
                format!("shift overflow on {cid}"),
            ));
        }
        clip.start = moved as i64;
    }
    if mode == TimeMode::Extract {
        extract_markers(&mut seq.markers, at_frame, b);
    }
    Ok(())
}

fn check_format_change(p: &Project, id: &str, empty: bool) -> OvpResult<()> {
    if p.schema_version != ovp_format::V5_SCHEMA_VERSION {
        return Err(OvpError::new(
            ErrorCode::UnsupportedFeature,
            "changing sequence settings requires V5",
        ));
    }
    let seq = p
        .sequences
        .get(id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, id))?;
    if seq.tracks.values().any(|t| t.locked) {
        return Err(OvpError::new(
            ErrorCode::TrackLocked,
            "Unlock all tracks before changing sequence settings.",
        ));
    }
    if empty && (!seq.clips.is_empty() || !seq.transitions.is_empty() || !seq.markers.is_empty()) {
        return Err(OvpError::new(ErrorCode::InUse,
            "sequence.settings requires an empty timeline. To change an existing edit, validate sequence.conform with the frame rate, width and height."));
    }
    if p.sequences
        .values()
        .flat_map(|s| s.clips.values())
        .any(|c| matches!(&c.source, ClipSource::Sequence { sequence_id } if sequence_id == id))
    {
        return Err(OvpError::new(
            ErrorCode::InUse,
            "Cannot change the settings of a nested sequence.",
        ));
    }
    Ok(())
}

pub const MAX_OPERATIONS: usize = 1000;
const MAX_BATCH: usize = 500;

/// Pack only adjacent, non-rippling edits on the same sequence. Never cross
/// a lock, track edit, split or other operation that could change semantics.
/// This is for locally compiled plans, never for rewriting submitted wire data.
pub fn pack_timeline_edits(project: &Project, ops: &mut Vec<Operation>) {
    if project.schema_version != ovp_format::V5_SCHEMA_VERSION || ops.len() <= MAX_OPERATIONS {
        return;
    }
    for op in std::mem::take(ops) {
        let (sequence_id, entry) = match op {
            Operation::ClipInsert {
                sequence_id,
                clip_id,
                clip,
                mode: EditMode::Place,
            } => (
                sequence_id,
                TimelineEdit::Place {
                    clip_id,
                    clip: Box::new(clip),
                },
            ),
            Operation::ClipRemove {
                sequence_id,
                clip_id,
                mode: RemoveMode::Lift,
            } => (sequence_id, TimelineEdit::Lift { clip_id }),
            Operation::TransitionPut {
                sequence_id,
                transition_id,
                transition,
            } => (
                sequence_id,
                TimelineEdit::TransitionPut {
                    transition_id,
                    transition,
                },
            ),
            Operation::TransitionRemove {
                sequence_id,
                transition_id,
            } => (
                sequence_id,
                TimelineEdit::TransitionRemove { transition_id },
            ),
            Operation::MarkerPut {
                sequence_id,
                marker_id,
                marker,
            } => (sequence_id, TimelineEdit::MarkerPut { marker_id, marker }),
            Operation::MarkerRemove {
                sequence_id,
                marker_id,
            } => (sequence_id, TimelineEdit::MarkerRemove { marker_id }),
            other => {
                ops.push(other);
                continue;
            }
        };
        match ops.last_mut() {
            Some(Operation::SequenceEditMany {
                sequence_id: sid,
                entries,
            }) if *sid == sequence_id && entries.len() < MAX_BATCH => entries.push(entry),
            _ => ops.push(Operation::SequenceEditMany {
                sequence_id,
                entries: vec![entry],
            }),
        }
    }
}

/// Expand a single entry through the regular reducer. The transaction works
/// on a private snapshot and publishes only after the last entry validates.
fn timeline_operation(sid: &str, entry: &TimelineEdit) -> Operation {
    let sequence_id = sid.to_owned();
    match entry.clone() {
        TimelineEdit::Place { clip_id, clip } => Operation::ClipInsert {
            sequence_id,
            clip_id,
            clip: *clip,
            mode: EditMode::Place,
        },
        TimelineEdit::Lift { clip_id } => Operation::ClipRemove {
            sequence_id,
            clip_id,
            mode: RemoveMode::Lift,
        },
        TimelineEdit::TransitionPut {
            transition_id,
            transition,
        } => Operation::TransitionPut {
            sequence_id,
            transition_id,
            transition,
        },
        TimelineEdit::TransitionRemove { transition_id } => Operation::TransitionRemove {
            sequence_id,
            transition_id,
        },
        TimelineEdit::MarkerPut { marker_id, marker } => Operation::MarkerPut {
            sequence_id,
            marker_id,
            marker,
        },
        TimelineEdit::MarkerRemove { marker_id } => Operation::MarkerRemove {
            sequence_id,
            marker_id,
        },
    }
}

fn check_batch(p: &Project, len: usize) -> OvpResult<()> {
    if p.schema_version != ovp_format::V5_SCHEMA_VERSION {
        return Err(OvpError::new(
            ErrorCode::UnsupportedFeature,
            "Edit batches require V5",
        ));
    }
    if !(1..=MAX_BATCH).contains(&len) {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "An edit batch must contain 1–500 entries",
        ));
    }
    Ok(())
}

fn split_clip(
    p: &mut Project,
    sequence_id: &str,
    clip_id: &str,
    at: i64,
    right_id: &str,
    right_link_group: Option<&str>,
) -> OvpResult<()> {
    if !is_valid_id(right_id) {
        return Err(OvpError::new(ErrorCode::SchemaInvalid, "invalid rightId"));
    }
    let seq_ro = p
        .sequences
        .get(sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
    let orig = seq_ro
        .clips
        .get(clip_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
    ensure_unlocked(seq_ro, &orig.track_id)?;
    let n = at
        .checked_sub(orig.start)
        .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "invalid split frame"))?;
    if n <= 0 || n >= orig.length {
        return Err(OvpError::new(
            ErrorCode::EmptyClip,
            "split point outside clip interior",
        ));
    }
    if seq_ro
        .transitions
        .values()
        .any(|x| x.left == clip_id || x.right == clip_id)
    {
        return Err(OvpError::new(
            ErrorCode::DetachTransition,
            "detach transitions before splitting clip",
        ));
    }
    if seq_ro.clips.contains_key(right_id) {
        return Err(OvpError::new(
            ErrorCode::IdReuse,
            format!("rightId {right_id} already exists"),
        ));
    }

    let mut left = orig.clone();
    let mut right = orig.clone();
    left.fades = left.fades.and_then(|f| {
        f.head.map(|h| ClipFades {
            head: Some(h),
            tail: None,
        })
    });
    right.fades = right.fades.and_then(|f| {
        f.tail.map(|t| ClipFades {
            head: None,
            tail: Some(t),
        })
    });
    advance_source_in(p, seq_ro, &mut right, n)?;
    right.start = at;
    if let Some(group) = right_link_group {
        if !is_valid_id(group) {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "invalid rightLinkGroup",
            ));
        }
        right.link_group = Some(group.to_owned());
    }
    window_clip(&mut right, n, orig.length - n)?;
    window_clip(&mut left, 0, n)?;

    let seq = p.sequences.get_mut(sequence_id).unwrap();
    seq.clips.insert(clip_id.to_owned(), left);
    seq.clips.insert(right_id.to_owned(), right);
    Ok(())
}

fn put_effect(
    p: &mut Project,
    sequence_id: &str,
    clip_id: &str,
    effect_id: &str,
    effect: &ovp_format::Effect,
    index: i64,
) -> OvpResult<()> {
    let seq = p
        .sequences
        .get_mut(sequence_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
    let lane = seq
        .clips
        .get(clip_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
        .track_id
        .clone();
    ensure_unlocked(seq, &lane)?;
    let c = seq.clips.get_mut(clip_id).unwrap();
    c.effect_order.retain(|id| id != effect_id);
    if index < 0 || (index as usize) > c.effect_order.len() {
        return Err(OvpError::new(
            ErrorCode::InvalidOrder,
            "effect index out of bounds",
        ));
    }
    c.effects.insert(effect_id.to_owned(), effect.clone());
    c.effect_order.insert(index as usize, effect_id.to_owned());
    Ok(())
}

pub fn apply_operation(p: &mut Project, op: &Operation) -> OvpResult<()> {
    match op {
        Operation::ProjectRename { name } => {
            if name.is_empty() || name.chars().count() > 4096 {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "invalid project name",
                ));
            }
            p.name = name.clone();
            Ok(())
        }
        Operation::AssetAdd { asset_id, asset } => {
            if !is_valid_id(asset_id) {
                return Err(OvpError::new(ErrorCode::SchemaInvalid, "invalid assetId"));
            }
            if p.assets.contains_key(asset_id) {
                return Err(OvpError::new(
                    ErrorCode::IdReuse,
                    format!("asset {asset_id} already exists"),
                ));
            }
            p.assets.insert(asset_id.clone(), asset.clone());
            Ok(())
        }
        Operation::AssetOrganize { asset_id, library } => {
            let asset = p
                .assets
                .get_mut(asset_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, asset_id))?;
            let invalid = || {
                OvpError::new(
                    ErrorCode::InvalidInput,
                    "Invalid media organization or source range",
                )
            };
            for (name, value) in library {
                match name.as_str() {
                    "bin" | "tags" if value.as_str().is_some_and(|s| s.len() <= 1024) => {}
                    "favorites" => {
                        let favorites = value
                            .as_array()
                            .filter(|a| a.len() <= 256)
                            .ok_or_else(invalid)?;
                        for range in favorites {
                            let parse = |key: &str| -> OvpResult<Rational> {
                                Ok(Rational::from_wire_nonneg(
                                    serde_json::from_value(range[key].clone())
                                        .map_err(|_| invalid())?,
                                )?)
                            };
                            if !range["label"]
                                .as_str()
                                .is_some_and(|s| !s.is_empty() && s.len() <= 256)
                                || parse("start")? >= parse("end")?
                                || range.as_object().map(|o| o.len()) != Some(3)
                            {
                                return Err(invalid());
                            }
                        }
                    }
                    _ => return Err(invalid()),
                }
            }
            let ext = asset.extensions.get_or_insert_with(Default::default);
            if library.is_empty() {
                ext.remove("ovp.library");
                if ext.is_empty() {
                    asset.extensions = None;
                }
            } else {
                ext.insert("ovp.library".into(), library.clone());
            }
            Ok(())
        }
        Operation::AssetRelink {
            asset_id,
            expected_hash,
            uri,
        } => {
            let asset = p.assets.get_mut(asset_id).ok_or_else(|| {
                OvpError::new(ErrorCode::NotFound, format!("asset {asset_id} not found"))
            })?;
            if &asset.sha256 != expected_hash {
                return Err(OvpError::new(
                    ErrorCode::HashMismatch,
                    "expectedHash does not match asset sha256",
                ));
            }
            if uri.is_empty() {
                return Err(OvpError::new(ErrorCode::SchemaInvalid, "empty uri"));
            }
            asset.uri = uri.clone();
            Ok(())
        }
        Operation::AssetRemove { asset_id } => {
            if !p.assets.contains_key(asset_id) {
                return Err(OvpError::new(
                    ErrorCode::NotFound,
                    format!("asset {asset_id} not found"),
                ));
            }
            for seq in p.sequences.values() {
                if seq
                    .transitions
                    .values()
                    .any(|t| matches!(&t.kind, TransitionKind::Mask(m) if &m.asset_id == asset_id))
                {
                    return Err(OvpError::new(
                        ErrorCode::InUse,
                        format!("asset {asset_id} is a transition mask"),
                    ));
                }
                for clip in seq.clips.values() {
                    if let ClipSource::Asset { asset_id: used, .. } = &clip.source {
                        if used == asset_id {
                            return Err(OvpError::new(
                                ErrorCode::InUse,
                                format!("asset {asset_id} is referenced by clip"),
                            ));
                        }
                    }
                }
            }
            for asset in p.assets.values() {
                if asset.provenance.parents.iter().any(|pid| pid == asset_id) {
                    return Err(OvpError::new(
                        ErrorCode::InUse,
                        format!("asset {asset_id} is referenced by provenance"),
                    ));
                }
            }
            p.assets.remove(asset_id);
            Ok(())
        }
        Operation::SequenceAdd {
            sequence_id,
            sequence,
        } => {
            if !is_valid_id(sequence_id) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "invalid sequenceId",
                ));
            }
            if p.sequences.contains_key(sequence_id) {
                return Err(OvpError::new(
                    ErrorCode::IdReuse,
                    format!("sequence {sequence_id} already exists"),
                ));
            }
            p.sequences.insert(sequence_id.clone(), sequence.clone());
            Ok(())
        }
        Operation::SequenceRemove { sequence_id } => {
            let seq = p.sequences.get(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            if sequence_id == &p.main_sequence_id {
                return Err(OvpError::new(ErrorCode::InUse,
                    "Cannot remove the main sequence. On an empty V5 timeline, use sequence.settings before inserting clips."));
            }
            if seq.tracks.values().any(|t| t.locked) {
                return Err(OvpError::new(
                    ErrorCode::TrackLocked,
                    "sequence contains a locked track",
                ));
            }
            for other in p.sequences.values() {
                for clip in other.clips.values() {
                    if let ClipSource::Sequence { sequence_id: used } = &clip.source {
                        if used == sequence_id {
                            return Err(OvpError::new(
                                ErrorCode::InUse,
                                format!("sequence {sequence_id} is nested"),
                            ));
                        }
                    }
                }
            }
            p.sequences.remove(sequence_id);
            Ok(())
        }
        Operation::StylePut { style_id, style } => {
            if !is_valid_id(style_id) {
                return Err(OvpError::new(ErrorCode::SchemaInvalid, "invalid styleId"));
            }
            p.styles.insert(style_id.clone(), style.clone());
            Ok(())
        }
        Operation::StyleRemove { style_id } => {
            if !p.styles.contains_key(style_id) {
                return Err(OvpError::new(
                    ErrorCode::NotFound,
                    format!("style {style_id} not found"),
                ));
            }
            for seq in p.sequences.values() {
                for clip in seq.clips.values() {
                    if let ClipSource::Text { style_id: used, .. } = &clip.source {
                        if used == style_id {
                            return Err(OvpError::new(
                                ErrorCode::InUse,
                                format!("style {style_id} is in use"),
                            ));
                        }
                    }
                }
            }
            p.styles.remove(style_id);
            Ok(())
        }
        Operation::SequenceSettings {
            sequence_id,
            fps,
            width,
            height,
        } => {
            check_format_change(p, sequence_id, true)?;
            Rational::from_wire_positive(*fps)?;
            let seq = p.sequences.get_mut(sequence_id).unwrap();
            match (width, height) {
                (Some(w @ 16..=16384), Some(h @ 16..=16384)) => {
                    seq.width = *w;
                    seq.height = *h;
                }
                (None, None) => (),
                _ => {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "Supply both width and height, between 16 and 16384, or omit both.",
                    ))
                }
            }
            seq.fps = *fps;
            Ok(())
        }
        Operation::SequenceConform {
            sequence_id,
            fps,
            width,
            height,
        } => {
            check_format_change(p, sequence_id, false)?;
            crate::conform::sequence(
                p.sequences.get_mut(sequence_id).unwrap(),
                *fps,
                *width,
                *height,
            )
        }
        Operation::SequenceRouting {
            sequence_id,
            routing,
        } => {
            if p.schema_version != ovp_format::V5_SCHEMA_VERSION {
                return Err(OvpError::new(
                    ErrorCode::UnsupportedFeature,
                    "audio routing requires V5",
                ));
            }
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            for (id, t) in &seq.tracks {
                if t.kind == TrackKind::Audio {
                    ensure_unlocked(seq, id)?;
                }
            }
            if routing.is_empty() {
                if let Some(e) = &mut seq.extensions {
                    e.remove("ovp.routing");
                    if e.is_empty() {
                        seq.extensions = None;
                    }
                }
            } else {
                seq.extensions
                    .get_or_insert_with(Default::default)
                    .insert("ovp.routing".into(), routing.clone());
            }
            Ok(())
        }
        Operation::ClipPlayback {
            sequence_id,
            clip_id,
            source_in,
            speed,
        } => {
            if p.schema_version != ovp_format::V5_SCHEMA_VERSION {
                return Err(OvpError::new(
                    ErrorCode::UnsupportedFeature,
                    "clip.playback requires V5",
                ));
            }
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let c = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
            check_audio_speed(
                ensure_unlocked(seq, &c.track_id)?,
                speed.n,
                sequence_id,
                clip_id,
            )?;
            let c = seq.clips.get_mut(clip_id).unwrap();
            if c.speed.n.signum() * speed.n.signum() == -1 {
                mirror_active_ramp(c)?;
            }
            c.source_in = *source_in;
            c.speed = *speed;
            Ok(())
        }
        Operation::SequenceTime {
            sequence_id,
            mode,
            at_frame,
            frame_count,
        } => {
            if *mode == TimeMode::Extract && p.schema_version != ovp_format::V5_SCHEMA_VERSION {
                return Err(OvpError::new(
                    ErrorCode::UnsupportedFeature,
                    "extract requires V5",
                ));
            }
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            apply_sequence_time(seq, *mode, *at_frame, *frame_count)
        }
        Operation::TrackAdd {
            sequence_id,
            track_id,
            track,
            index,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            if *index < 0 || (*index as usize) > seq.track_order.len() {
                return Err(OvpError::new(
                    ErrorCode::InvalidOrder,
                    "track insert index out of bounds",
                ));
            }
            if seq.tracks.contains_key(track_id) {
                return Err(OvpError::new(
                    ErrorCode::IdReuse,
                    format!("track {track_id} already exists"),
                ));
            }
            seq.tracks.insert(track_id.clone(), track.clone());
            seq.track_order.insert(*index as usize, track_id.clone());
            Ok(())
        }
        Operation::TrackRemove {
            sequence_id,
            track_id,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            ensure_unlocked(seq, track_id)?;
            if seq.clips.values().any(|c| &c.track_id == track_id) {
                return Err(OvpError::new(
                    ErrorCode::InUse,
                    format!("track {track_id} is not empty"),
                ));
            }
            seq.track_order.retain(|t| t != track_id);
            seq.tracks.remove(track_id);
            if p.schema_version == ovp_format::V5_SCHEMA_VERSION {
                if let Some(routes) = seq
                    .extensions
                    .as_mut()
                    .and_then(|e| e.get_mut("ovp.routing"))
                    .and_then(|r| r.get_mut("tracks"))
                    .and_then(Value::as_object_mut)
                {
                    routes.remove(track_id);
                }
            }
            Ok(())
        }
        Operation::TrackLock {
            sequence_id,
            track_id,
            locked,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            let tr = seq.tracks.get_mut(track_id).ok_or_else(|| {
                OvpError::new(ErrorCode::NotFound, format!("track {track_id} not found"))
            })?;
            tr.locked = *locked;
            Ok(())
        }
        Operation::TrackOrder { sequence_id, order } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            let existing: BTreeSet<&String> = seq.tracks.keys().collect();
            let next: BTreeSet<&String> = order.iter().collect();
            if order.len() != seq.tracks.len() || existing != next {
                return Err(OvpError::new(
                    ErrorCode::InvalidOrder,
                    "trackOrder is not a permutation",
                ));
            }
            seq.track_order = order.clone();
            Ok(())
        }
        Operation::TrackMix {
            sequence_id,
            track_id,
            gain_db,
            pan,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            ensure_unlocked(seq, track_id)?;
            seq.tracks.get_mut(track_id).unwrap().mix = Some(TrackMix {
                gain_db: *gain_db,
                pan: *pan,
            });
            Ok(())
        }
        Operation::TrackEnable {
            sequence_id,
            track_id,
            enabled,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            ensure_unlocked(seq, track_id)?;
            seq.tracks.get_mut(track_id).unwrap().enabled = *enabled;
            Ok(())
        }
        Operation::MarkerPut {
            sequence_id,
            marker_id,
            marker,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            seq.markers.insert(marker_id.clone(), marker.clone());
            Ok(())
        }
        Operation::MarkerRemove {
            sequence_id,
            marker_id,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            if seq.markers.remove(marker_id).is_none() {
                return Err(OvpError::new(
                    ErrorCode::NotFound,
                    format!("marker {marker_id} not found"),
                ));
            }
            Ok(())
        }
        Operation::TransitionPut {
            sequence_id,
            transition_id,
            transition,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            if let Some(old) = seq.transitions.get(transition_id).cloned() {
                for cid in [&old.left, &old.right] {
                    let lane = seq
                        .clips
                        .get(cid)
                        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, cid))?
                        .track_id
                        .clone();
                    ensure_unlocked(seq, &lane)?;
                }
            }
            for cid in [&transition.left, &transition.right] {
                let lane = seq
                    .clips
                    .get(cid)
                    .ok_or_else(|| OvpError::new(ErrorCode::NotFound, cid))?
                    .track_id
                    .clone();
                ensure_unlocked(seq, &lane)?;
            }
            seq.transitions
                .insert(transition_id.clone(), transition.clone());
            Ok(())
        }
        Operation::TransitionRemove {
            sequence_id,
            transition_id,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            let old = seq.transitions.get(transition_id).cloned().ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("transition {transition_id} not found"),
                )
            })?;
            for cid in [&old.left, &old.right] {
                let lane = seq
                    .clips
                    .get(cid)
                    .ok_or_else(|| OvpError::new(ErrorCode::NotFound, cid))?
                    .track_id
                    .clone();
                ensure_unlocked(seq, &lane)?;
            }
            seq.transitions.remove(transition_id);
            Ok(())
        }
        Operation::CaptionStyle {
            sequence_id,
            track_id,
            mode,
            accent,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            if ensure_unlocked(seq, track_id)? != TrackKind::Caption {
                return Err(OvpError::new(
                    ErrorCode::TrackKind,
                    "Choose a caption track",
                ));
            }
            crate::subtitles::apply_style(seq, track_id, mode, accent)
        }
        Operation::CaptionInsert {
            sequence_id,
            track_id,
            style_id,
            cues,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            if ensure_unlocked(seq, track_id)? != TrackKind::Caption {
                return Err(OvpError::new(
                    ErrorCode::TrackKind,
                    "Requires a caption track",
                ));
            }
            if !(1..=500).contains(&cues.len()) {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "Expected 1–500 caption cues",
                ));
            }
            for cue in cues {
                if seq.clips.contains_key(&cue.clip_id) {
                    return Err(OvpError::new(
                        ErrorCode::IdReuse,
                        format!("clip {} already exists", cue.clip_id),
                    ));
                }
                if cue.text.trim().is_empty() {
                    return Err(OvpError::new(ErrorCode::InvalidInput, "Empty caption text"));
                }
                seq.clips.insert(
                    cue.clip_id.clone(),
                    crate::subtitles::cue_clip(track_id, style_id, cue),
                );
            }
            Ok(())
        }
        Operation::ClipInsert {
            sequence_id,
            clip_id,
            clip,
            mode,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            check_audio_speed(
                ensure_unlocked(seq, &clip.track_id)?,
                clip.speed.n,
                sequence_id,
                clip_id,
            )?;
            if seq.clips.contains_key(clip_id) {
                return Err(OvpError::new(
                    ErrorCode::IdReuse,
                    format!("clip {clip_id} already exists"),
                ));
            }
            if *mode == EditMode::Ripple {
                shift_clips(seq, &clip.track_id, clip.start, clip.length, clip_id)?;
            }
            seq.clips.insert(clip_id.clone(), clip.clone());
            Ok(())
        }
        Operation::SequenceEditMany {
            sequence_id,
            entries,
        } => {
            check_batch(p, entries.len())?;
            for (index, entry) in entries.iter().enumerate() {
                apply_operation(p, &timeline_operation(sequence_id, entry)).map_err(
                    |mut error| {
                        error.message = format!("Timeline entry {index}: {}", error.message);
                        error
                    },
                )?;
            }
            Ok(())
        }
        Operation::ClipShift {
            sequence_id,
            track_id,
            clip_ids,
            delta,
        } => {
            if p.schema_version != ovp_format::V5_SCHEMA_VERSION {
                return Err(OvpError::new(
                    ErrorCode::UnsupportedFeature,
                    "clip.shift requires V5",
                ));
            }
            if !(1..=500).contains(&clip_ids.len())
                || *delta == 0
                || delta.unsigned_abs() > MAX_SAFE_INT as u64
            {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "Shift 1–500 clips by a nonzero amount",
                ));
            }
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            ensure_unlocked(seq, track_id)?;
            let mut seen = BTreeSet::new();
            for id in clip_ids {
                let clip = seq
                    .clips
                    .get(id)
                    .ok_or_else(|| OvpError::new(ErrorCode::NotFound, id))?;
                if !seen.insert(id) || &clip.track_id != track_id {
                    return Err(OvpError::new(
                        ErrorCode::InvalidInput,
                        "Choose distinct clips on the specified track",
                    ));
                }
                if !clip
                    .start
                    .checked_add(*delta)
                    .is_some_and(|n| (0..=MAX_SAFE_INT).contains(&n))
                {
                    return Err(OvpError::new(
                        ErrorCode::NumberRange,
                        "Shift outside timeline",
                    ));
                }
            }
            for id in clip_ids {
                seq.clips.get_mut(id).unwrap().start += delta;
            }
            Ok(())
        }
        Operation::ClipRequire {
            sequence_id,
            clip_id,
        } => {
            if p.schema_version != ovp_format::V5_SCHEMA_VERSION {
                return Err(OvpError::new(
                    ErrorCode::UnsupportedFeature,
                    "clip.require requires V5",
                ));
            }
            // A locked reference can still be read. It never receives a write.
            p.sequences
                .get(sequence_id)
                .and_then(|s| s.clips.get(clip_id))
                .map(|_| ())
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))
        }
        Operation::ClipMove {
            sequence_id,
            clip_id,
            track_id,
            start,
        } => {
            let seq = p.sequences.get_mut(sequence_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("sequence {sequence_id} not found"),
                )
            })?;
            let src_track = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            let src_kind = ensure_unlocked(seq, &src_track)?;
            let dst_kind = ensure_unlocked(seq, track_id)?;
            if src_kind != dst_kind {
                return Err(OvpError::new(
                    ErrorCode::TrackKind,
                    "cannot move clip across different track kinds",
                ));
            }
            let c = seq.clips.get_mut(clip_id).unwrap();
            c.track_id = track_id.clone();
            c.start = *start;
            Ok(())
        }
        Operation::ClipEnable {
            sequence_id,
            clip_id,
            enabled,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            ensure_unlocked(seq, &lane)?;
            seq.clips.get_mut(clip_id).unwrap().enabled = *enabled;
            Ok(())
        }
        Operation::ClipSlip {
            sequence_id,
            clip_id,
            source_in,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            ensure_unlocked(seq, &lane)?;
            seq.clips.get_mut(clip_id).unwrap().source_in = *source_in;
            Ok(())
        }
        Operation::ClipReplace {
            sequence_id,
            clip_id,
            source,
            source_in,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            ensure_unlocked(seq, &lane)?;
            let c = seq.clips.get_mut(clip_id).unwrap();
            c.source = source.clone();
            c.source_in = *source_in;
            Ok(())
        }
        Operation::ClipRename {
            sequence_id,
            clip_id,
            name,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            ensure_unlocked(seq, &lane)?;
            seq.clips.get_mut(clip_id).unwrap().name = name.clone();
            Ok(())
        }
        Operation::ClipSpeed {
            sequence_id,
            clip_id,
            speed,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            check_audio_speed(ensure_unlocked(seq, &lane)?, speed.n, sequence_id, clip_id)?;
            seq.clips.get_mut(clip_id).unwrap().speed = *speed;
            Ok(())
        }
        Operation::ClipLink {
            sequence_id,
            clip_id,
            link_group,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            ensure_unlocked(seq, &lane)?;
            seq.clips.get_mut(clip_id).unwrap().link_group = link_group.clone();
            Ok(())
        }
        Operation::ClipInterpolation {
            sequence_id,
            clip_id,
            mode,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            if ensure_unlocked(seq, &lane)? != TrackKind::Video {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "Frame interpolation requires picture.",
                ));
            }
            let c = seq.clips.get_mut(clip_id).unwrap();
            if *mode != ovp_format::FrameInterpolation::Sample {
                c.extensions.get_or_insert_with(Default::default).insert(
                    "ovp.interpolation".into(),
                    BTreeMap::from([("mode".into(), serde_json::json!(mode))]),
                );
            } else if let Some(e) = c.extensions.as_mut() {
                e.remove("ovp.interpolation");
                if e.is_empty() {
                    c.extensions = None;
                }
            }
            Ok(())
        }
        Operation::ClipFade {
            sequence_id,
            clip_id,
            edge,
            length,
        } => {
            if *length < 0 {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "negative fade length",
                ));
            }
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            ensure_unlocked(seq, &lane)?;
            let c = seq.clips.get_mut(clip_id).unwrap();
            let mut fades = c.fades.clone().unwrap_or(ClipFades {
                head: None,
                tail: None,
            });
            let slot = match edge {
                EditEdge::Head => &mut fades.head,
                EditEdge::Tail => &mut fades.tail,
            };
            *slot = if *length > 0 { Some(*length) } else { None };
            c.fades = if fades.head.is_none() && fades.tail.is_none() {
                None
            } else {
                Some(fades)
            };
            Ok(())
        }
        Operation::ClipTrim {
            sequence_id,
            clip_id,
            edge,
            to,
            delta,
            mode,
        } => {
            // Mutually exclusive `to` vs `delta`.
            if to.is_some() == delta.is_some() {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "clip.trim requires exactly one of 'to' or 'delta'",
                ));
            }
            if let Some(t) = to {
                if *t < 0 {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "clip.trim 'to' must be nonnegative",
                    ));
                }
            }
            let seq_ro = p
                .sequences
                .get(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?
                .clone();
            let orig = seq_ro
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
            ensure_unlocked(&seq_ro, &orig.track_id)?;
            let old = clip_end(orig)?;
            let head = *edge == EditEdge::Head;
            let ripple = *mode == EditMode::Ripple;

            let (off, count, new_start) = if let Some(d) = *delta {
                let off = if head { d } else { 0 };
                let count = if head {
                    (orig.length as i128) - (d as i128)
                } else {
                    (orig.length as i128) + (d as i128)
                };
                let ns = if head && !ripple {
                    (orig.start as i128) + (d as i128)
                } else {
                    orig.start as i128
                };
                (off, count, ns)
            } else {
                let target = to.unwrap();
                let off = if head { target - orig.start } else { 0 };
                let count = if head {
                    (old as i128) - (target as i128)
                } else {
                    (target as i128) - (orig.start as i128)
                };
                let ns = if head && !ripple {
                    target as i128
                } else {
                    orig.start as i128
                };
                (off, count, ns)
            };

            if count <= 0 {
                return Err(OvpError::new(
                    ErrorCode::EmptyClip,
                    "trim leaves empty clip",
                ));
            }
            if count > MAX_SAFE_INT as i128 || new_start < 0 || new_start > MAX_SAFE_INT as i128 {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    "trim result out of safe range",
                ));
            }
            let mut updated = orig.clone();
            advance_source_in(p, &seq_ro, &mut updated, off)?;
            updated.start = new_start as i64;
            window_clip(&mut updated, off, count as i64)?;
            let new_end = clip_end(&updated)?;
            let lane = updated.track_id.clone();

            let seq = p.sequences.get_mut(sequence_id).unwrap();
            seq.clips.insert(clip_id.clone(), updated);
            if ripple {
                shift_clips(seq, &lane, old, new_end - old, clip_id)?;
            }
            Ok(())
        }
        Operation::ClipSplit {
            sequence_id,
            clip_id,
            at,
            right_id,
        } => split_clip(p, sequence_id, clip_id, *at, right_id, None),
        Operation::ClipSplitMany {
            sequence_id,
            splits,
        } => {
            check_batch(p, splits.len())?;
            for cut in splits {
                split_clip(
                    p,
                    sequence_id,
                    &cut.clip_id,
                    cut.at,
                    &cut.right_id,
                    cut.right_link_group.as_deref(),
                )?;
            }
            Ok(())
        }
        Operation::ClipRemove {
            sequence_id,
            clip_id,
            mode,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let c = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .clone();
            ensure_unlocked(seq, &c.track_id)?;
            if *mode == RemoveMode::Ripple {
                shift_clips(seq, &c.track_id, clip_end(&c)?, -c.length, clip_id)?;
            }
            seq.transitions
                .retain(|_, x| x.left != *clip_id && x.right != *clip_id);
            seq.clips.remove(clip_id);
            Ok(())
        }
        Operation::EffectPut {
            sequence_id,
            clip_id,
            effect_id,
            effect,
            index,
        } => put_effect(p, sequence_id, clip_id, effect_id, effect, *index),
        Operation::EffectPutMany {
            sequence_id,
            entries,
        } => {
            check_batch(p, entries.len())?;
            for entry in entries {
                put_effect(
                    p,
                    sequence_id,
                    &entry.clip_id,
                    &entry.effect_id,
                    &entry.effect,
                    entry.index,
                )?;
            }
            Ok(())
        }
        Operation::EffectRemove {
            sequence_id,
            clip_id,
            effect_id,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            ensure_unlocked(seq, &lane)?;
            let c = seq.clips.get_mut(clip_id).unwrap();
            if c.effects.remove(effect_id).is_none() {
                return Err(OvpError::new(
                    ErrorCode::NotFound,
                    format!("effect {effect_id} not found"),
                ));
            }
            c.effect_order.retain(|id| id != effect_id);
            Ok(())
        }
        Operation::EffectParam {
            sequence_id,
            clip_id,
            effect_id,
            param,
            value,
        } => {
            let seq = p
                .sequences
                .get_mut(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let lane = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?
                .track_id
                .clone();
            ensure_unlocked(seq, &lane)?;
            let c = seq.clips.get_mut(clip_id).unwrap();
            let fx = c
                .effects
                .get_mut(effect_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, effect_id))?;
            if !fx.params.contains_key(param) {
                return Err(OvpError::new(
                    ErrorCode::NotFound,
                    format!("param {param} not found"),
                ));
            }
            let encoded = match value {
                ParamValue::Scalar(v) => {
                    if !v.is_finite() || *v < -3600.0 || *v > 3600.0 {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            "param scalar out of bounds",
                        ));
                    }
                    serde_json::to_value(v).unwrap()
                }
                ParamValue::Curve(cv) => serde_json::to_value(cv).unwrap(),
            };
            fx.params.insert(param.clone(), encoded);
            Ok(())
        }
    }
}

/// Report the matching operation's constraint instead of the generic
/// "no oneOf variant" from the operation union. Do not echo project data.
fn transaction_error(e: &jsonschema::ValidationError<'_>) -> OvpError {
    use jsonschema::error::ValidationErrorKind;
    if let ValidationErrorKind::OneOfNotValid { context } = &e.kind {
        let discriminator = ["op", "type", "kind", "edge", "mode"]
            .into_iter()
            .find(|key| e.instance.get(key).is_some());
        fn excludes(errors: &[jsonschema::ValidationError<'_>], tag: &str) -> bool {
            errors.iter().any(|err| match &err.kind {
                // Registered effects are also excluded from the external
                // effect fallback with a "not" constraint on their type.
                ValidationErrorKind::Constant { .. } | ValidationErrorKind::Not { .. } => {
                    err.instance_path.to_string() == tag
                }
                ValidationErrorKind::OneOfNotValid { context } => {
                    context.iter().all(|nested| excludes(nested, tag))
                }
                _ => false,
            })
        }
        let tag = discriminator.map(|key| format!("{}/{key}", e.instance_path));
        let matched = context
            .iter()
            .filter(|errors| {
                !errors.is_empty() && !tag.as_ref().is_some_and(|key| excludes(errors, key))
            })
            .min_by_key(|errors| {
                // For a scalar-or-curve value prefer the branch that accepts
                // the input's JSON type even when several keys are invalid.
                let wrong_shape = errors.iter().any(|err| {
                    err.instance_path == e.instance_path
                        && matches!(err.kind, ValidationErrorKind::Type { .. })
                });
                (wrong_shape, errors.len())
            });
        if let Some(errors) = matched {
            return transaction_error(&errors[0]);
        }
    }
    let path = e.instance_path.to_string();
    let schema_path = e.schema_path.to_string();
    let keyword = schema_path.rsplit('/').next().unwrap_or("schema");
    let mut problem = OvpError::new(
        ErrorCode::SchemaInvalid,
        format!("Invalid transaction at {path} ({keyword}): {}", e.masked()),
    )
    .with_path(&path);
    if let Some(idx) = path
        .strip_prefix("/operations/")
        .and_then(|s| s.split('/').next()?.parse().ok())
    {
        problem = problem.with_op_index(idx);
    }
    problem
}

// The first edit can arrive on a macOS dispatch queue with a 512 KiB stack.
// Resolving the nested bundled schema on that thread overflows it in a debug
// build. Only compilation needs the larger stack, once per schema version.
fn transaction_validator(source: &'static str) -> OvpResult<jsonschema::Validator> {
    std::thread::Builder::new()
        .name("ovp-transaction-schema".into())
        .stack_size(4 * 1024 * 1024)
        .spawn(move || {
            let schema = serde_json::from_str(source).expect("bundled transaction schema");
            jsonschema::validator_for(&schema).expect("valid transaction schema")
        })
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?
        .join()
        .map_err(|_| {
            OvpError::new(
                ErrorCode::WorkerCrash,
                "Transaction schema compilation failed",
            )
        })
}

pub fn validate_transaction_value(value: &Value) -> OvpResult<()> {
    // Check the entire batch before revision or entity lookup. A later malformed
    // operation must not be hidden by an earlier semantic error.
    use std::sync::LazyLock;
    static V4: LazyLock<OvpResult<jsonschema::Validator>> = LazyLock::new(|| {
        transaction_validator(include_str!(
            "../../../OVP-Developer-Kit-v4/schemas/transaction.schema.json"
        ))
    });
    static V5: LazyLock<OvpResult<jsonschema::Validator>> = LazyLock::new(|| {
        transaction_validator(include_str!(
            "../../../OVP-Developer-Kit-v5/schemas/transaction.schema.json"
        ))
    });
    let schema = if value["apiVersion"] == ovp_format::V5_SCHEMA_VERSION {
        &V5
    } else {
        &V4
    };
    let validator = schema.as_ref().map_err(Clone::clone)?;
    validator.validate(value).map_err(|e| transaction_error(&e))
}

pub fn validate_transaction_header(tx: &Transaction) -> OvpResult<()> {
    let value = serde_json::to_value(tx)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()))?;
    validate_transaction_value(&value)?;
    if tx.api_version != SCHEMA_VERSION && tx.api_version != ovp_format::V5_SCHEMA_VERSION {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "unsupported transaction apiVersion",
        ));
    }
    if !is_valid_id(&tx.project_id)
        || !is_valid_id(&tx.branch_id)
        || !is_valid_id(&tx.transaction_id)
    {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid transaction identifier",
        ));
    }
    if tx.base_revision < 0 || tx.base_revision > MAX_SAFE_INT {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            "baseRevision out of range",
        ));
    }
    if tx.description.is_empty() || tx.description.chars().count() > 500 {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "description must be 1..500 chars",
        ));
    }
    if tx.operations.is_empty() || tx.operations.len() > MAX_OPERATIONS {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "operations must have 1..1000 items",
        ));
    }
    Ok(())
}

/// Pure single-writer in-memory reducer matching `tools/reference.py::Project`.
#[derive(Debug, Clone)]
pub struct ProjectReducer {
    pub project: Project,
    pub branch: String,
    log: HashMap<(String, String, String), (Transaction, Receipt)>,
    undo: Vec<Project>,
}

impl ProjectReducer {
    pub fn new(project: Project, branch: impl Into<String>) -> OvpResult<Self> {
        validate_snapshot(&project)?;
        Ok(Self {
            project,
            branch: branch.into(),
            log: HashMap::new(),
            undo: Vec::new(),
        })
    }

    pub fn submit(
        &mut self,
        tx: &Transaction,
        actor: &str,
        dry: bool,
        next_rev: Option<i64>,
    ) -> OvpResult<Receipt> {
        validate_transaction_header(tx)?;
        if tx.project_id != self.project.project_id || tx.branch_id != self.branch {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "projectId or branchId mismatch",
            ));
        }
        let ledger_key = (
            actor.to_string(),
            tx.branch_id.clone(),
            tx.transaction_id.clone(),
        );
        if let Some((prev_tx, prev_receipt)) = self.log.get(&ledger_key) {
            if prev_tx != tx {
                return Err(OvpError::new(
                    ErrorCode::IdReuse,
                    "transactionId reused with different payload",
                ));
            }
            return Ok(prev_receipt.clone());
        }
        let (draft, receipt) =
            Self::reduce_snapshot(&self.project, &self.branch, tx, actor, dry, next_rev)?;
        if !dry {
            if receipt.status == ReceiptStatus::Committed {
                self.undo.push(std::mem::replace(&mut self.project, draft));
            }
            self.log.insert(ledger_key, (tx.clone(), receipt.clone()));
        }
        Ok(receipt)
    }

    /// Apply one transaction to a validated, immutable head. The persistent
    /// store owns its idempotency log and undo history, so needs only the draft.
    pub fn reduce_snapshot(
        project: &Project,
        branch: &str,
        tx: &Transaction,
        actor: &str,
        dry: bool,
        next_rev: Option<i64>,
    ) -> OvpResult<(Project, Receipt)> {
        validate_transaction_header(tx)?;
        if tx.project_id != project.project_id || tx.branch_id != branch {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "projectId or branchId mismatch",
            ));
        }
        if tx.base_revision != project.revision {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                format!(
                    "expected revision {}, got {}",
                    project.revision, tx.base_revision
                ),
            )
            .with_current_revision(project.revision));
        }

        let mut draft = project.clone();
        for (idx, op) in tx.operations.iter().enumerate() {
            // Removing clips or unlocking tracks earlier in this batch must
            // not bypass the empty-timeline restriction on the reviewed head.
            if let Operation::SequenceSettings { sequence_id, .. }
            | Operation::SequenceConform { sequence_id, .. } = op
            {
                if project.sequences.contains_key(sequence_id) {
                    check_format_change(
                        project,
                        sequence_id,
                        matches!(op, Operation::SequenceSettings { .. }),
                    )
                    .map_err(|e| e.with_op_index(idx))?;
                }
            }
            apply_operation(&mut draft, op).map_err(|e| e.with_op_index(idx))?;
        }
        // A reader that does not implement variable speed must never silently
        // render this clip at constant speed. Maintain the feature on edits.
        let warp = crate::validate::uses_timewarp(&draft);
        if warp
            && !draft
                .required_features
                .iter()
                .any(|id| id == "core.timewarp")
        {
            draft.required_features.push("core.timewarp".into());
        } else if !warp && crate::validate::uses_timewarp(project) {
            draft.required_features.retain(|id| id != "core.timewarp");
        }
        let motion = crate::motion::required(&draft);
        if motion
            && !draft
                .required_features
                .iter()
                .any(|id| id == crate::motion::FEATURE)
        {
            draft.required_features.push(crate::motion::FEATURE.into());
        } else if !motion && crate::motion::required(project) {
            draft
                .required_features
                .retain(|id| id != crate::motion::FEATURE);
        }
        // Renaming cannot change timing, dependencies or rendering. Validate
        // only final names on a previously validated V5 head. All topology,
        // external, mixed or unsupported edits use the full validator.
        if project.schema_version == ovp_format::V5_SCHEMA_VERSION
            && crate::validate::missing_features(project).is_empty()
            && tx
                .operations
                .iter()
                .all(|op| matches!(op, Operation::ClipRename { .. }))
        {
            for op in &tx.operations {
                if let Operation::ClipRename {
                    sequence_id,
                    clip_id,
                    ..
                } = op
                {
                    if !crate::validate::valid_text(
                        &draft.sequences[sequence_id].clips[clip_id].name,
                        4096,
                    ) {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            format!("invalid clip {clip_id}"),
                        ));
                    }
                }
            }
        } else {
            crate::validate::validate_reduced(&draft, project)?;
        }

        let (old_val, new_val) = crate::diff::project_delta_inputs(project, &draft)?;
        let delta = changed_paths(&old_val, &new_val);
        let changed = !delta.is_empty();
        if !changed {
            draft = project.clone();
        }
        let target_rev = if changed {
            next_rev.unwrap_or(project.revision + 1)
        } else {
            project.revision
        };
        if target_rev > MAX_SAFE_INT {
            return Err(OvpError::new(ErrorCode::NumberRange, "revision overflow"));
        }
        draft.revision = target_rev;

        let status = if !changed {
            ReceiptStatus::Unchanged
        } else if dry {
            ReceiptStatus::Valid
        } else {
            ReceiptStatus::Committed
        };

        let receipt = Receipt {
            actor: actor.to_string(),
            timestamp: now_utc_iso(),
            result_digest: digest_serialize(&draft)?,
            status,
            transaction_id: tx.transaction_id.clone(),
            previous_revision: project.revision,
            revision: draft.revision,
            paths: delta.iter().take(128).cloned().collect(),
            rebased_from: None,
            run_id: None,
            approved_by: None,
            path_count: Some(delta.len()),
            branch_id: if branch != "main" {
                Some(branch.to_owned())
            } else {
                None
            },
        };

        Ok((draft, receipt))
    }

    pub fn restore(&mut self, expected: i64) -> OvpResult<()> {
        if self.project.revision != expected {
            return Err(
                OvpError::new(ErrorCode::RevisionConflict, "revision mismatch on restore")
                    .with_current_revision(self.project.revision),
            );
        }
        if self.undo.is_empty() || expected >= MAX_SAFE_INT {
            return Err(OvpError::new(ErrorCode::NoUndo, "nothing to undo"));
        }
        let mut prev = self.undo.pop().unwrap();
        prev.revision = expected + 1;
        self.project = prev;
        Ok(())
    }
}
