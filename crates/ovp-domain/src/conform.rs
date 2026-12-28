//! Explicit V5 picture-rate conversion. Audio is already on the 48 kHz clock.
//! Map absolute boundaries once so adjacent cuts cannot drift apart.
use crate::reducer::map_clip_times;
use ovp_format::{ErrorCode, OvpError, OvpResult, Sequence, TrackKind};
use ovp_time::{Rational, WireRational, MAX_SAFE_INT};
use serde_json::Value;

fn overflow() -> OvpError {
    OvpError::new(ErrorCode::NumberRange, "Frame coordinate out of range")
}

/// Match a timeline position to the closest frame on another picture clock.
pub fn frame_at_rate(at: i64, from: WireRational, to: WireRational) -> OvpResult<i64> {
    let ratio =
        Rational::from_wire_positive(to)?.checked_div(Rational::from_wire_positive(from)?)?;
    frame(at, ratio)
}

fn frame(at: i64, ratio: Rational) -> OvpResult<i64> {
    let exact = Rational::from_i64(at).checked_mul(ratio)?;
    let remainder = exact.numer().rem_euclid(exact.denom());
    // Round to nearest, breaking exact half-frame ties toward the later frame.
    exact
        .floor_i64()?
        .checked_add(i64::from(remainder >= exact.denom() - remainder))
        .filter(|n| (-MAX_SAFE_INT..=MAX_SAFE_INT).contains(n))
        .ok_or_else(overflow)
}

fn span(start: i64, length: i64, ratio: Rational, id: &str) -> OvpResult<i64> {
    let end = start.checked_add(length).ok_or_else(overflow)?;
    let mapped = frame(end, ratio)? - frame(start, ratio)?;
    if length > 0 && mapped == 0 {
        return Err(OvpError::new(ErrorCode::InUse, format!(
            "The new frame rate would remove a timed edit on {id}. Choose a higher frame rate or lengthen the edit."
        )));
    }
    Ok(mapped)
}

// These built-in controls express durations in frames, including when animated.
fn scale_duration(value: &mut Value, ratio: Rational) -> OvpResult<()> {
    let scale = |v: &mut Value| -> OvpResult<()> {
        let n = v
            .as_f64()
            .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "Invalid motion duration"))?;
        *v = Value::from((n * ratio.to_f64()).max(1.0));
        Ok(())
    };
    if let Some(keys) = value.get_mut("keys").and_then(Value::as_array_mut) {
        for key in keys {
            scale(key.get_mut("value").ok_or_else(|| {
                OvpError::new(ErrorCode::InvalidCurve, "Missing duration value")
            })?)?;
        }
    } else {
        scale(value)?;
    }
    Ok(())
}

/// Operates on a transaction draft or a private copy used for merge planning.
/// The reducer also checks track locks, nesting and the final project invariants.
pub fn sequence(seq: &mut Sequence, fps: WireRational, width: i64, height: i64) -> OvpResult<()> {
    if !(16..=16384).contains(&width) || !(16..=16384).contains(&height) {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "Width and height must be between 16 and 16384.",
        ));
    }
    let ratio =
        Rational::from_wire_positive(fps)?.checked_div(Rational::from_wire_positive(seq.fps)?)?;
    seq.width = width;
    seq.height = height;
    if ratio == Rational::ONE {
        return Ok(());
    }

    for (id, transition) in &mut seq.transitions {
        let right = seq
            .clips
            .get(&transition.right)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &transition.right))?;
        if seq
            .tracks
            .get(&right.track_id)
            .is_some_and(|t| t.kind == TrackKind::Audio)
        {
            continue;
        }
        let cut = right.start;
        transition.before = span(
            cut.checked_sub(transition.before).ok_or_else(overflow)?,
            transition.before,
            ratio,
            id,
        )?;
        transition.after = span(cut, transition.after, ratio, id)?;
    }
    for (id, clip) in &mut seq.clips {
        if seq
            .tracks
            .get(&clip.track_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &clip.track_id))?
            .kind
            == TrackKind::Audio
        {
            continue;
        }
        let start = clip.start;
        let mapped = frame(start, ratio)?;
        if let Some(fades) = &mut clip.fades {
            if let Some(n) = fades.head {
                fades.head = Some(span(start, n, ratio, id)?);
            }
            if let Some(n) = fades.tail {
                let at = start
                    .checked_add(clip.length)
                    .and_then(|end| end.checked_sub(n))
                    .ok_or_else(overflow)?;
                fades.tail = Some(span(at, n, ratio, id)?);
            }
        }
        map_clip_times(clip, |offset| {
            Ok(frame(start.checked_add(offset).ok_or_else(overflow)?, ratio)? - mapped)
        })?;
        for fx in clip.effects.values_mut() {
            let field = match fx.effect_type.as_str() {
                "motion.trail" => "step",
                "motion.transition" => "frames",
                _ => continue,
            };
            let duration = fx.params.entry(field.to_string()).or_insert_with(|| {
                crate::motion::definition(&fx.effect_type).unwrap()["params"][field]["default"]
                    .clone()
            });
            scale_duration(duration, ratio)?;
        }
        clip.length = span(start, clip.length, ratio, id)?;
        clip.start = mapped;
    }
    for (id, marker) in &mut seq.markers {
        marker.length = span(marker.frame, marker.length, ratio, id)?;
        marker.frame = frame(marker.frame, ratio)?;
    }
    seq.fps = fps;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProjectReducer;
    use ovp_format::*;
    use serde_json::json;

    fn project() -> Project {
        let mut p: Project = parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v4/fixture/project.json"
        ))
        .unwrap();
        p.schema_version = V5_SCHEMA_VERSION.into();
        p
    }

    fn change(p: &Project, fps: WireRational) -> Transaction {
        Transaction {
            api_version: p.schema_version.clone(),
            project_id: p.project_id.clone(),
            branch_id: "main".into(),
            base_revision: p.revision,
            transaction_id: "conform".into(),
            description: "Change project settings".into(),
            operations: vec![Operation::SequenceConform {
                sequence_id: "main".into(),
                fps,
                width: 1080,
                height: 1920,
            }],
        }
    }

    #[test]
    fn populated_cut_keeps_shared_edges_and_sample_timing() {
        let mut p = project();
        let s = p.sequences.get_mut("main").unwrap();
        let mut audio = s.clips["opening"].clone();
        audio.track_id = "a1".into();
        audio.source = ClipSource::Placeholder {
            brief: "music".into(),
            media_kind: PlaceholderKind::Audio,
        };
        audio.source_in = WireRational::from_reduced(0, 1);
        audio.start = 2002;
        audio.length = 576_576;
        s.tracks.insert(
            "a1".into(),
            Track {
                name: "Audio".into(),
                kind: TrackKind::Audio,
                locked: false,
                enabled: true,
                mix: Some(TrackMix {
                    gain_db: 0.,
                    pan: 0.,
                }),
                extensions: None,
            },
        );
        s.track_order.push("a1".into());
        s.clips.insert("music".into(), audio.clone());
        let mut next = s.clips["opening"].clone();
        next.start = 144;
        next.fades = Some(ClipFades {
            head: None,
            tail: Some(12),
        });
        next.effects.insert("zoom".into(), Effect {
            effect_type: "core.transform".into(), version: "1.0.0".into(), enabled: true, package_hash: None,
            params: [("x".into(), json!(0)), ("y".into(), json!(0)), ("rotation".into(), json!(0)), ("scale".into(), json!({"keys":[{"at":0,"value":1.,"toNext":"linear"},{"at":48,"value":1.2,"toNext":"hold"}]}))].into(),
        });
        next.effect_order.push("zoom".into());
        s.clips.insert("next".into(), next);
        s.transitions.insert(
            "cross".into(),
            Transition {
                kind: TransitionKind::Dissolve,
                left: "opening".into(),
                right: "next".into(),
                before: 4,
                after: 4,
            },
        );
        s.markers.insert(
            "chorus".into(),
            Marker {
                label: "Chorus".into(),
                kind: MarkerKind::Note,
                frame: 144,
                length: 24,
            },
        );
        let tx = change(&p, WireRational::from_reduced(30000, 1001));
        let (changed, _) =
            ProjectReducer::reduce_snapshot(&p, "main", &tx, "human", false, None).unwrap();
        let result = &changed.sequences["main"];
        assert_eq!((result.width, result.height), (1080, 1920));
        assert_eq!(result.clips["music"], audio);
        assert_eq!(result.clips["opening"].length, 180);
        let c = &result.clips["next"];
        assert_eq!((c.start, c.length), (180, 180));
        assert_eq!(c.source_in, p.sequences["main"].clips["next"].source_in);
        assert_eq!(c.effects["zoom"].params["scale"]["keys"][1]["at"], 60);
        assert_eq!(c.fades.as_ref().unwrap().tail, Some(15));
        assert_eq!(result.markers["chorus"].frame, 180);
        assert_eq!(result.markers["chorus"].length, 30);
        assert_eq!(
            (
                result.transitions["cross"].before,
                result.transitions["cross"].after
            ),
            (5, 5)
        );
    }

    #[test]
    fn failure_is_atomic_and_locks_cannot_be_bypassed() {
        let mut p = project();
        p.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .length = 1;
        let mut tx = change(&p, WireRational::from_reduced(10, 1));
        let mut reducer = ProjectReducer::new(p.clone(), "main").unwrap();
        assert_eq!(
            reducer.submit(&tx, "human", false, None).unwrap_err().code,
            ErrorCode::InUse
        );
        assert_eq!(reducer.project, p);
        p.sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("v1")
            .unwrap()
            .locked = true;
        tx.operations.insert(
            0,
            Operation::TrackLock {
                sequence_id: "main".into(),
                track_id: "v1".into(),
                locked: false,
            },
        );
        assert_eq!(
            ProjectReducer::reduce_snapshot(&p, "main", &tx, "human", false, None)
                .unwrap_err()
                .code,
            ErrorCode::TrackLocked
        );
    }

    #[test]
    fn local_cues_follow_absolute_time_including_offscreen_words() {
        let mut p = project();
        let seq = p.sequences.get_mut("main").unwrap();
        seq.fps = WireRational::from_reduced(24, 1);
        let clip = seq.clips.get_mut("opening").unwrap();
        clip.start = 1;
        clip.effects.insert(
            "type".into(),
            crate::motion::effect("motion.type", json!({"words":[[-2,1],[1,7]]})).unwrap(),
        );
        sequence(seq, WireRational::from_reduced(30, 1), 320, 180).unwrap();
        assert_eq!(
            seq.clips["opening"].effects["type"].params["words"],
            json!([[-2, 2], [2, 9]])
        );
        assert_eq!(frame(-1, Rational::new(1, 2).unwrap()).unwrap(), 0);
        assert_eq!(frame(1, Rational::new(1, 2).unwrap()).unwrap(), 1);
    }
}
