//! Turn beat-aligned source ranges into normal clips and equal-power joins.
use super::*;
use ovp_format::{EditEdge, EditMode, Transition, TransitionKind};

/// Check the source without opening it. The editor and agent guidance share this check.
pub fn music_fit_source<'s>(p: &Project, seq: &'s Sequence, id: &str) -> OvpResult<&'s Clip> {
    let clip = clip_of(seq, id, "music")?;
    require_audio(seq, clip, "music")?;
    if seq.tracks[&clip.track_id].locked || !clip.enabled || !seq.tracks[&clip.track_id].enabled {
        return Err(err(
            "Choose an enabled music clip on an enabled, unlocked track.",
        ));
    }
    if clip.link_group.is_some()
        || !matches!(clip.source, ClipSource::Asset { .. })
        || clip.speed.n != clip.speed.d
        || !clip.effects.is_empty()
        || clip.fades.is_some()
        || seq
            .transitions
            .values()
            .any(|t| t.left == id || t.right == id)
    {
        return Err(err("Choose an unlinked music source at normal speed before applying effects, fades or transitions."));
    }
    if clip.length > DUCK_CAP_SAMPLES {
        return Err(err("Choose a music clip of ten minutes or less."));
    }
    if let ClipSource::Asset {
        asset_id,
        stream_id,
    } = &clip.source
    {
        let Some(Stream::Audio { start_offset, .. }) = p
            .assets
            .get(asset_id)
            .and_then(|a| a.streams.get(stream_id))
        else {
            return Err(err("Choose a source with an audio stream."));
        };
        if let Some(origin) = start_offset {
            if Rational::from_wire_nonneg(clip.source_in)?
                .checked_sub(Rational::from_wire_nonneg(*origin)?)?
                .numer()
                < 0
            {
                return Err(err("Trim the clip to the start of the audio stream first."));
            }
        }
    }
    Ok(clip)
}

pub(super) fn compile_remix(
    p: &Project,
    dir: &Path,
    sid: &str,
    seq: &Sequence,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    let id = req_str(a, "clipId")?;
    let clip = music_fit_source(p, seq, id)?;
    let frames = a["length"]
        .as_i64()
        .filter(|v| *v > 0)
        .ok_or_else(|| err("Enter a positive target length in frames."))?;
    let fps = Rational::from_wire_positive(seq.fps)?;
    let target = ovp_time::frame_sample(frames, fps)?;
    if !(1..=DUCK_CAP_SAMPLES).contains(&target) {
        return Err(err("Music and target must each be at most ten minutes."));
    }
    let mut samples = clip_mono(p, dir, sid, fps, clip, clip.length, 0)?;
    let tail = clip.length - samples.len() as i64;
    if tail != 0 {
        // A container may count codec priming (e.g. 312 Opus samples) in
        // the advertised duration. Mirror the mixer's silent EOF, but only
        // within 20 ms of the declared end. Never conceal a short mid-clip read.
        let ClipSource::Asset {
            asset_id,
            stream_id,
        } = &clip.source
        else {
            return Err(err("Missing music source"));
        };
        let Stream::Audio {
            duration,
            start_offset,
            ..
        } = p.assets[asset_id].streams[stream_id]
        else {
            return Err(err("Missing audio stream"));
        };
        let end = Rational::from_wire_positive(duration)?.checked_add(
            start_offset
                .map(Rational::from_wire_nonneg)
                .transpose()?
                .unwrap_or(Rational::ZERO),
        )?;
        let remaining = end
            .checked_sub(Rational::from_wire_nonneg(clip.source_in)?)?
            .checked_mul(Rational::from_i64(48_000))?
            .floor_i64()?
            - samples.len() as i64;
        if !(1..=960).contains(&tail) || !(tail..=960).contains(&remaining) {
            return Err(err("Could not decode the complete music clip."));
        }
        samples.resize(clip.length as usize, 0.);
    }
    let (bpm, plan) = creator::music_plan(&samples, target)?;
    if !plan.is_playable_within(DUCK_CAP_SAMPLES) || plan.pieces.len() > 128 {
        return Err(err(
            "Choose a closer target. The remix exceeds the editing limit.",
        ));
    }
    let length = plan.len();
    let end = clip
        .start
        .checked_add(length)
        .ok_or_else(|| err("Music range overflow"))?;
    if seq.clips.iter().any(|(other, c)| {
        other != id
            && c.track_id == clip.track_id
            && c.start < end
            && c.start + c.length > clip.start
    }) {
        return Err(err(
            "The remix would overlap another clip. Choose a shorter target or an empty track.",
        ));
    }
    let token = &ovp_format::digest_json(&json!([sid, id, p.revision, target]))?[..16];
    let apply = a["apply"] == true && plan.pieces.len() > 1;
    let mut cursor = clip.start;
    let mut previous = id.to_owned();
    let mut ranges = Vec::new();
    for (i, piece) in plan.pieces.iter().enumerate() {
        let offset = Rational::new(piece.src.into(), 48_000)?;
        let source_in = Rational::from_wire_nonneg(clip.source_in)?
            .checked_add(offset)?
            .to_wire_nonneg()?;
        ranges.push(json!({"startSample":cursor,"sourceIn":source_in,"lengthSamples":piece.len}));
        if apply && i == 0 {
            ops.push(Operation::ClipTrim {
                sequence_id: sid.into(),
                clip_id: id.into(),
                edge: EditEdge::Tail,
                to: Some(cursor + piece.len),
                delta: None,
                mode: EditMode::Place,
            });
        } else if apply {
            let next = format!("music_{token}_{i}");
            let join = format!("xfade_{token}_{i}");
            if seq.clips.contains_key(&next) || seq.transitions.contains_key(&join) {
                return Err(err("Remix identifier already exists."));
            }
            let mut segment = clip.clone();
            segment.start = cursor;
            segment.length = piece.len;
            segment.source_in = source_in;
            ops.push(Operation::ClipInsert {
                sequence_id: sid.into(),
                clip_id: next.clone(),
                clip: segment,
                mode: EditMode::Place,
            });
            ops.push(Operation::TransitionPut {
                sequence_id: sid.into(),
                transition_id: join,
                transition: Transition {
                    left: previous,
                    right: next.clone(),
                    kind: TransitionKind::EqualPower,
                    before: plan.xfade / 2,
                    after: plan.xfade - plan.xfade / 2,
                },
            });
            previous = next;
        }
        cursor += piece.len;
    }
    let actual = sample_to_frame(length, fps)?;
    let mut warnings = Vec::new();
    if tail > 0 {
        warnings.push(format!(
            "Used {tail} samples of silence at the end of the source, matching playback."
        ));
    }
    if plan.pieces.len() == 1 {
        warnings.push("Already within half a beat of the target. No changes.".to_string());
    } else if actual != frames {
        warnings.push(format!(
            "Nearest beat fit is {actual} frames. Requested {frames}."
        ));
    }
    Ok(
        json!({"targetFrames":frames,"actualFrames":actual,"lengthSamples":length,"bpm":bpm,"pieces":ranges,
        "joins":plan.pieces.len()-1,"tailPaddingSamples":tail,"warnings":warnings}),
    )
}
