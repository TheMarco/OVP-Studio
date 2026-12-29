//! Canonicalize only typed MCP timing fields, after input schema validation
//! and before dry-run, proposal hashing or commit. Extension data is opaque.
use super::*;
use ovp_format::{Clip, Operation, Stream};
use ovp_time::{Rational, WireRational, MAX_SAFE_INT};

fn reduce(r: &mut WireRational) -> OvpResult<()> {
    if !(1..=MAX_SAFE_INT).contains(&r.d) || r.n.unsigned_abs() > MAX_SAFE_INT as u64 {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            "Timing fractions need safe integers and a positive denominator.",
        ));
    }
    *r = Rational::new(r.n.into(), r.d.into())?.to_wire_signed()?;
    Ok(())
}

fn clip_times(clip: &mut Clip) -> OvpResult<()> {
    reduce(&mut clip.source_in)?;
    reduce(&mut clip.speed)
}

pub(super) fn parse(args: &Value) -> OvpResult<Transaction> {
    let mut tx: Transaction = serde_json::from_value(args["transaction"].clone()).map_err(|e| {
        OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("invalid transaction: {e}"),
        )
    })?;
    for op in &mut tx.operations {
        match op {
            Operation::ClipSlip { source_in, .. } | Operation::ClipReplace { source_in, .. } => {
                reduce(source_in)?
            }
            Operation::ClipSpeed { speed, .. } => reduce(speed)?,
            Operation::ClipPlayback {
                source_in, speed, ..
            } => {
                reduce(source_in)?;
                reduce(speed)?;
            }
            Operation::ClipInsert { clip, .. } => clip_times(clip)?,
            Operation::SequenceEditMany { entries, .. } => {
                for entry in entries {
                    if let ovp_format::TimelineEdit::Place { clip, .. } = entry {
                        clip_times(clip)?;
                    }
                }
            }
            Operation::SequenceSettings { fps, .. } | Operation::SequenceConform { fps, .. } => {
                reduce(fps)?
            }
            Operation::SequenceAdd { sequence, .. } => {
                reduce(&mut sequence.fps)?;
                for clip in sequence.clips.values_mut() {
                    clip_times(clip)?;
                }
            }
            Operation::AssetAdd { asset, .. } => {
                if let Some(tc) = &mut asset.source_timecode {
                    reduce(&mut tc.rate)?;
                }
                for stream in asset.streams.values_mut() {
                    if let Stream::Video { nominal_fps, .. } = stream {
                        reduce(nominal_fps)?;
                    }
                    match stream {
                        Stream::Video {
                            time_base,
                            duration,
                            start_offset,
                            ..
                        }
                        | Stream::Audio {
                            time_base,
                            duration,
                            start_offset,
                            ..
                        } => {
                            reduce(time_base)?;
                            reduce(duration)?;
                            if let Some(start) = start_offset {
                                reduce(start)?;
                            }
                        }
                        Stream::Still { .. } => (),
                    }
                }
            }
            _ => (),
        }
    }
    Ok(tx)
}
