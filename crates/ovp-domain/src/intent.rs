//! Host-side editorial intent compiler (`edit_compile`) covering all 5 V4 intents.

use crate::reducer::ProjectReducer;
use crate::validate::clip_end;
use ovp_format::{
    Clip, EditEdge, EditMode, EditorialIntent, ErrorCode, Operation, OvpError, OvpResult, Project,
    RangeUnit, Receipt, TrackKind, Transaction,
};
use ovp_time::{frame_sample, Rational};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompiledChange {
    pub clip_id: String,
    pub unit: RangeUnit,
    pub before: i64,
    pub after: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge: Option<EditEdge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompiledIntent {
    pub transaction: Transaction,
    pub changes: Vec<CompiledChange>,
    pub preview: Receipt,
}

fn linked_members<'a>(
    clips: &'a BTreeMap<String, Clip>,
    primary_id: &str,
) -> OvpResult<Vec<(&'a String, &'a Clip)>> {
    let primary = clips.get(primary_id).ok_or_else(|| {
        OvpError::new(ErrorCode::NotFound, format!("clip {primary_id} not found"))
    })?;
    let lg = primary.link_group.as_deref();
    Ok(clips
        .iter()
        .filter(|(name, v)| {
            name.as_str() == primary_id || (lg.is_some() && v.link_group.as_deref() == lg)
        })
        .collect())
}

pub fn compile_intent(
    project: &Project,
    transaction_id: &str,
    intent: &EditorialIntent,
    branch: &str,
) -> OvpResult<CompiledIntent> {
    let mut ops: Vec<Operation> = Vec::new();
    let mut changes: Vec<CompiledChange> = Vec::new();
    let description: String;

    match intent {
        EditorialIntent::TrimLinked {
            sequence_id,
            clip_id,
            edge,
            to_frame,
            delta_frames,
            mode,
        } => {
            if to_frame.is_some() == delta_frames.is_some() {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "trim.linked needs exactly one of toFrame or deltaFrames",
                ));
            }
            let seq = project
                .sequences
                .get(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let primary = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
            if seq.tracks[&primary.track_id].kind != TrackKind::Video {
                return Err(OvpError::new(
                    ErrorCode::TrackKind,
                    "trim.linked primary clip must be video",
                ));
            }
            let fps = Rational::from_wire_positive(seq.fps)?;
            let edit_mode = mode.unwrap_or(EditMode::Place);
            let old = if *edge == EditEdge::Tail {
                clip_end(primary)?
            } else {
                primary.start
            };
            let (new, fdelta, use_delta) = if let Some(d) = *delta_frames {
                (old.checked_add(d).ok_or_else(intent_overflow)?, d, true)
            } else {
                let t = to_frame.unwrap();
                (t, t.checked_sub(old).ok_or_else(intent_overflow)?, false)
            };
            let sdelta = frame_sample(new, fps)?
                .checked_sub(frame_sample(old, fps)?)
                .ok_or_else(intent_overflow)?;

            for (name, v) in linked_members(&seq.clips, clip_id)? {
                let audio = seq.tracks[&v.track_id].kind == TrackKind::Audio;
                let pos = if *edge == EditEdge::Tail {
                    clip_end(v)?
                } else {
                    v.start
                };
                let d = if audio { sdelta } else { fdelta };
                if use_delta {
                    ops.push(Operation::ClipTrim {
                        sequence_id: sequence_id.clone(),
                        clip_id: name.clone(),
                        edge: *edge,
                        to: None,
                        delta: Some(d),
                        mode: edit_mode,
                    });
                    changes.push(CompiledChange {
                        clip_id: name.clone(),
                        unit: if audio {
                            RangeUnit::Sample
                        } else {
                            RangeUnit::Frame
                        },
                        before: pos,
                        after: (pos.checked_add(d).ok_or_else(intent_overflow)?).max(0),
                        edge: Some(*edge),
                        action: Some("trim".into()),
                    });
                } else {
                    let target = pos.checked_add(d).ok_or_else(intent_overflow)?;
                    if target < 0 {
                        return Err(OvpError::new(
                            ErrorCode::SourceOutOfRange,
                            "linked trim target < 0",
                        ));
                    }
                    ops.push(Operation::ClipTrim {
                        sequence_id: sequence_id.clone(),
                        clip_id: name.clone(),
                        edge: *edge,
                        to: Some(target),
                        delta: None,
                        mode: edit_mode,
                    });
                    changes.push(CompiledChange {
                        clip_id: name.clone(),
                        unit: if audio {
                            RangeUnit::Sample
                        } else {
                            RangeUnit::Frame
                        },
                        before: pos,
                        after: target,
                        edge: Some(*edge),
                        action: Some("trim".into()),
                    });
                }
            }
            description = format!(
                "Trim linked {}",
                if *edge == EditEdge::Head {
                    "head"
                } else {
                    "tail"
                }
            );
        }

        EditorialIntent::MoveLinked {
            sequence_id,
            clip_id,
            to_start_frame,
            target_track_id,
        } => {
            let seq = project
                .sequences
                .get(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let primary = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
            if seq.tracks[&primary.track_id].kind != TrackKind::Video {
                return Err(OvpError::new(
                    ErrorCode::TrackKind,
                    "move.linked primary clip must be video",
                ));
            }
            let fps = Rational::from_wire_positive(seq.fps)?;
            let old = primary.start;
            let fdelta = to_start_frame
                .checked_sub(old)
                .ok_or_else(intent_overflow)?;
            let sdelta = frame_sample(*to_start_frame, fps)?
                .checked_sub(frame_sample(old, fps)?)
                .ok_or_else(intent_overflow)?;
            let primary_target = target_track_id
                .clone()
                .unwrap_or_else(|| primary.track_id.clone());

            for (name, v) in linked_members(&seq.clips, clip_id)? {
                let audio = seq.tracks[&v.track_id].kind == TrackKind::Audio;
                let dest = v
                    .start
                    .checked_add(if audio { sdelta } else { fdelta })
                    .ok_or_else(intent_overflow)?;
                if dest < 0 {
                    return Err(OvpError::new(
                        ErrorCode::NumberRange,
                        format!("move destination < 0 on {name}"),
                    ));
                }
                let trk = if name == clip_id {
                    primary_target.clone()
                } else {
                    v.track_id.clone()
                };
                ops.push(Operation::ClipMove {
                    sequence_id: sequence_id.clone(),
                    clip_id: name.clone(),
                    track_id: trk,
                    start: dest,
                });
                changes.push(CompiledChange {
                    clip_id: name.clone(),
                    unit: if audio {
                        RangeUnit::Sample
                    } else {
                        RangeUnit::Frame
                    },
                    before: v.start,
                    after: dest,
                    edge: None,
                    action: Some("move".into()),
                });
            }
            description = "Move linked clips".into();
        }

        EditorialIntent::SplitLinked {
            sequence_id,
            clip_id,
            at_frame,
            right_ids,
        } => {
            let seq = project
                .sequences
                .get(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let primary = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
            if seq.tracks[&primary.track_id].kind != TrackKind::Video {
                return Err(OvpError::new(
                    ErrorCode::TrackKind,
                    "split.linked primary clip must be video",
                ));
            }
            if !(*at_frame > primary.start && *at_frame < clip_end(primary)?) {
                return Err(OvpError::new(
                    ErrorCode::EmptyClip,
                    "split point outside primary clip",
                ));
            }
            let fps = Rational::from_wire_positive(seq.fps)?;
            let at_sample = frame_sample(*at_frame, fps)?;

            // A raw split copies clip properties. The linked intent must also
            // detach the right side from the left or a later linked delete,
            // move or trim will affect both sides of the cut.
            let right_group = primary.link_group.as_ref().map(|_| {
                let used: std::collections::BTreeSet<_> = seq
                    .clips
                    .values()
                    .filter_map(|c| c.link_group.as_deref())
                    .collect();
                let base = format!(
                    "split_{}",
                    transaction_id.chars().take(48).collect::<String>()
                );
                let mut group = base.clone();
                let mut i = 1;
                while used.contains(group.as_str()) {
                    group = format!("{base}_{i}");
                    i += 1;
                }
                group
            });
            let relink = |id: &str| Operation::ClipLink {
                sequence_id: sequence_id.clone(),
                clip_id: id.to_owned(),
                link_group: right_group.clone(),
            };
            for (name, v) in linked_members(&seq.clips, clip_id)? {
                let audio = seq.tracks[&v.track_id].kind == TrackKind::Audio;
                let cut_pos = if audio { at_sample } else { *at_frame };
                let v_end = clip_end(v)?;
                // A delayed mic wholly on the right follows that side. A
                // member ending at the cut stays with the left side.
                if v.start >= cut_pos {
                    ops.push(relink(name));
                    changes.push(CompiledChange {
                        clip_id: name.clone(),
                        unit: if audio {
                            RangeUnit::Sample
                        } else {
                            RangeUnit::Frame
                        },
                        before: v.start,
                        after: v.start,
                        edge: None,
                        action: Some("link".into()),
                    });
                    continue;
                }
                if cut_pos >= v_end {
                    continue;
                }
                let rid = right_ids.get(name).ok_or_else(|| {
                    OvpError::new(
                        ErrorCode::InvalidInput,
                        format!("missing rightId for split member {name}"),
                    )
                })?;
                ops.push(Operation::ClipSplit {
                    sequence_id: sequence_id.clone(),
                    clip_id: name.clone(),
                    at: cut_pos,
                    right_id: rid.clone(),
                });
                if right_group.is_some() {
                    ops.push(relink(rid));
                }
                changes.push(CompiledChange {
                    clip_id: name.clone(),
                    unit: if audio {
                        RangeUnit::Sample
                    } else {
                        RangeUnit::Frame
                    },
                    before: v_end,
                    after: cut_pos,
                    edge: None,
                    action: Some("split".into()),
                });
            }
            description = "Split linked clips".into();
        }

        EditorialIntent::RemoveLinked {
            sequence_id,
            clip_id,
            mode,
        } => {
            let seq = project
                .sequences
                .get(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let primary = seq
                .clips
                .get(clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, clip_id))?;
            if seq.tracks[&primary.track_id].kind != TrackKind::Video {
                return Err(OvpError::new(
                    ErrorCode::TrackKind,
                    "remove.linked primary clip must be video",
                ));
            }
            let mut members = linked_members(&seq.clips, clip_id)?;
            // Right-to-left per track so ripple indices never double-shift.
            members.sort_by(|a, b| {
                a.1.track_id
                    .cmp(&b.1.track_id)
                    .then_with(|| b.1.start.cmp(&a.1.start))
                    .then_with(|| a.0.cmp(b.0))
            });
            for (name, v) in members {
                let audio = seq.tracks[&v.track_id].kind == TrackKind::Audio;
                ops.push(Operation::ClipRemove {
                    sequence_id: sequence_id.clone(),
                    clip_id: name.clone(),
                    mode: *mode,
                });
                changes.push(CompiledChange {
                    clip_id: name.clone(),
                    unit: if audio {
                        RangeUnit::Sample
                    } else {
                        RangeUnit::Frame
                    },
                    before: v.length,
                    after: 0,
                    edge: None,
                    action: Some("remove".into()),
                });
            }
            description = "Remove linked clips".into();
        }

        EditorialIntent::RollCut {
            sequence_id,
            left_clip_id,
            right_clip_id,
            to_frame,
            include_linked,
        } => {
            let seq = project
                .sequences
                .get(sequence_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
            let left = seq
                .clips
                .get(left_clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, left_clip_id))?;
            let right = seq
                .clips
                .get(right_clip_id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, right_clip_id))?;
            let old_cut = clip_end(left)?;
            if seq.tracks[&left.track_id].kind != TrackKind::Video
                || left.track_id != right.track_id
                || old_cut != right.start
            {
                return Err(OvpError::new(
                    ErrorCode::InvalidTransition,
                    "roll.cut clips must be adjacent video clips",
                ));
            }
            ops.push(Operation::ClipTrim {
                sequence_id: sequence_id.clone(),
                clip_id: left_clip_id.clone(),
                edge: EditEdge::Tail,
                to: Some(*to_frame),
                delta: None,
                mode: EditMode::Place,
            });
            ops.push(Operation::ClipTrim {
                sequence_id: sequence_id.clone(),
                clip_id: right_clip_id.clone(),
                edge: EditEdge::Head,
                to: Some(*to_frame),
                delta: None,
                mode: EditMode::Place,
            });
            changes.push(CompiledChange {
                clip_id: left_clip_id.clone(),
                unit: RangeUnit::Frame,
                before: old_cut,
                after: *to_frame,
                edge: Some(EditEdge::Tail),
                action: Some("trim".into()),
            });
            changes.push(CompiledChange {
                clip_id: right_clip_id.clone(),
                unit: RangeUnit::Frame,
                before: old_cut,
                after: *to_frame,
                edge: Some(EditEdge::Head),
                action: Some("trim".into()),
            });

            if include_linked.unwrap_or(false) {
                let fps = Rational::from_wire_positive(seq.fps)?;
                let sdelta = frame_sample(*to_frame, fps)?
                    .checked_sub(frame_sample(old_cut, fps)?)
                    .ok_or_else(intent_overflow)?;
                if let (Some(lg), Some(rg)) = (&left.link_group, &right.link_group) {
                    if lg != rg {
                        let mut left_audio: BTreeMap<&str, (&String, &Clip)> = BTreeMap::new();
                        let mut right_audio: BTreeMap<&str, (&String, &Clip)> = BTreeMap::new();
                        for (n, v) in &seq.clips {
                            if seq.tracks[&v.track_id].kind == TrackKind::Audio {
                                if v.link_group.as_deref() == Some(lg.as_str()) {
                                    left_audio.insert(&v.track_id, (n, v));
                                } else if v.link_group.as_deref() == Some(rg.as_str()) {
                                    right_audio.insert(&v.track_id, (n, v));
                                }
                            }
                        }
                        for (trk, (la_id, la)) in left_audio {
                            if let Some((ra_id, ra)) = right_audio.get(trk) {
                                let acut = clip_end(la)?;
                                if acut == ra.start {
                                    let anew =
                                        acut.checked_add(sdelta).ok_or_else(intent_overflow)?;
                                    if anew < 0 {
                                        return Err(OvpError::new(
                                            ErrorCode::SourceOutOfRange,
                                            "linked roll cut < 0",
                                        ));
                                    }
                                    ops.push(Operation::ClipTrim {
                                        sequence_id: sequence_id.clone(),
                                        clip_id: la_id.clone(),
                                        edge: EditEdge::Tail,
                                        to: Some(anew),
                                        delta: None,
                                        mode: EditMode::Place,
                                    });
                                    ops.push(Operation::ClipTrim {
                                        sequence_id: sequence_id.clone(),
                                        clip_id: (*ra_id).clone(),
                                        edge: EditEdge::Head,
                                        to: Some(anew),
                                        delta: None,
                                        mode: EditMode::Place,
                                    });
                                    changes.push(CompiledChange {
                                        clip_id: la_id.clone(),
                                        unit: RangeUnit::Sample,
                                        before: acut,
                                        after: anew,
                                        edge: Some(EditEdge::Tail),
                                        action: Some("trim".into()),
                                    });
                                    changes.push(CompiledChange {
                                        clip_id: (*ra_id).clone(),
                                        unit: RangeUnit::Sample,
                                        before: acut,
                                        after: anew,
                                        edge: Some(EditEdge::Head),
                                        action: Some("trim".into()),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            description = "Roll shared cut".into();
        }
    }

    let transaction = Transaction {
        api_version: project.schema_version.clone(),
        project_id: project.project_id.clone(),
        branch_id: branch.to_string(),
        base_revision: project.revision,
        transaction_id: transaction_id.to_string(),
        description,
        operations: ops,
    };
    let mut sim = ProjectReducer::new(project.clone(), branch)?;
    let preview = sim.submit(&transaction, "human", true, None)?;
    Ok(CompiledIntent {
        transaction,
        changes,
        preview,
    })
}

fn intent_overflow() -> OvpError {
    OvpError::new(
        ErrorCode::NumberRange,
        "Timeline edit exceeds the supported range",
    )
}
