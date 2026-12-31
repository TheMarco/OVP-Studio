use super::*;

/// Select whole transactions. A filter may never split a linked edit or leave
/// part of an atomic transaction on the timeline.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RunSelection {
    All,
    Revision(i64),
    AudioMix,
}
impl RunSelection {
    pub(super) fn label(self) -> String {
        match self {
            Self::All => "all".into(),
            Self::Revision(n) => format!("r{n}"),
            Self::AudioMix => "audio".into(),
        }
    }

    pub(super) fn selects(
        self,
        rev: i64,
        patches: &[PatchEntry],
        head: &Project,
    ) -> OvpResult<bool> {
        match self {
            Self::All => return Ok(true),
            Self::Revision(n) => return Ok(n == rev),
            Self::AudioMix => {}
        }
        let mut audio = false;
        let mut other = false;
        for PatchEntry(path, ..) in patches {
            let mut parts = path.trim_start_matches('/').split('/');
            let data = (
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
            );
            let track = match data {
                (
                    Some("sequences"),
                    Some(s),
                    Some("clips"),
                    Some(c),
                    Some("effects" | "effectOrder" | "fades"),
                ) => head.sequences.get(s).and_then(|seq| {
                    seq.clips
                        .get(c)
                        .and_then(|clip| seq.tracks.get(&clip.track_id))
                }),
                (Some("sequences"), Some(s), Some("tracks"), Some(t), Some("mix")) => {
                    head.sequences.get(s).and_then(|seq| seq.tracks.get(t))
                }
                _ => None,
            };
            if let Some(t) = track.filter(|t| t.kind == ovp_format::TrackKind::Audio) {
                if t.locked {
                    return Err(OvpError::new(
                        ErrorCode::TrackLocked,
                        "Unlock the affected audio track before reverting.",
                    ));
                }
                audio = true;
            } else {
                other = true;
            }
        }
        if audio && other {
            return Err(OvpError::new(ErrorCode::RevertConflict,
                format!("Revision {rev} combines mix changes with other edits. Revert the complete transaction or run.")));
        }
        Ok(audio)
    }
}
