//! Optimistic concurrency for editor agents. A fresh transaction still takes
//! the normal reducer path. Only a stale edit needs a dependency check.
use super::*;
use ovp_format::{ClipSource, TimelineEdit, V5_SCHEMA_VERSION};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Policy {
    Strict,
    Agent,
    Review,
}

impl WorkspaceStore {
    /// A dry run does not reserve a revision. Commit repeats the entire check
    /// inside the writer transaction, after authorization and replay lookup.
    pub fn validate_edit(&self, tx: &Transaction, actor: &str) -> OvpResult<Receipt> {
        let head = self.shared_head(&tx.branch_id)?;
        let policy = if actor == "human" {
            Policy::Strict
        } else {
            Policy::Agent
        };
        self.reduce_edit(&head, tx, actor, None, policy)
            .map(|(_, rc)| rc)
    }

    pub(super) fn reduce_edit(
        &self,
        head: &Project,
        tx: &Transaction,
        actor: &str,
        next: Option<i64>,
        policy: Policy,
    ) -> OvpResult<(Project, Receipt)> {
        if next.is_none() || policy == Policy::Review {
            ovp_domain::validate::validate_snapshot(head)?;
        }
        let reduce = |project: &Project, request: &Transaction| {
            ProjectReducer::reduce_snapshot(
                project,
                &tx.branch_id,
                request,
                actor,
                next.is_none(),
                next,
            )
        };
        let v5 = head.schema_version == V5_SCHEMA_VERSION;
        if tx.base_revision == head.revision
            || policy == Policy::Strict
            || (!v5 && policy != Policy::Review)
        {
            return reduce(head, tx);
        }
        let conflict = || {
            OvpError::new(
                ErrorCode::RevisionConflict,
                "The cut changed. Inspect the current revision and rebuild this edit.",
            )
            .with_current_revision(head.revision)
        };
        if tx.project_id != head.project_id {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "transaction projectId mismatch",
            ));
        }
        ovp_domain::validate_transaction_header(tx)?;
        let changes = self
            .paths_since(tx.base_revision, head.revision)?
            .ok_or_else(conflict)?;
        let base = self.snapshot(Some(tx.base_revision), &tx.branch_id)?;
        // Never let an edit that was invalid at its claimed base become valid
        // because someone subsequently created a missing clip or unlocked a track.
        let (planned, _) =
            ProjectReducer::reduce_snapshot(&base, &tx.branch_id, tx, actor, true, None)?;
        let legacy = policy == Policy::Review && review_exception(&base, head, tx, &changes);
        let delta = |a: &Project, b: &Project| -> OvpResult<Vec<PatchEntry>> {
            let (old, new) = ovp_domain::diff::project_delta_inputs(a, b)?;
            Ok(json_patches(&old, &new))
        };
        let expected = if legacy {
            None
        } else {
            if !v5 {
                return Err(conflict());
            }
            let patch = delta(&base, &planned)?;
            if !independent(tx, &patch, [&base, &planned, head], &changes) {
                return Err(conflict());
            }
            Some(patch)
        };
        let mut request = tx.clone();
        request.base_revision = head.revision;
        // Revalidate occupancy, source bounds, transition handles, locks etc.
        // An otherwise valid edit that no longer fits is a concurrency conflict.
        let (draft, mut receipt) = reduce(head, &request).map_err(|_| conflict())?;
        if let Some(expected) = expected {
            // Compare full before/after patches, never the first 128 receipt
            // paths. This also catches *new* implicit ripple victims.
            if delta(head, &draft)? != expected {
                return Err(conflict());
            }
        }
        receipt.rebased_from = Some(tx.base_revision);
        Ok((draft, receipt))
    }

    /// Walk real parents, not global revision ranges. Keep intermediate writes
    /// even if the editor later restored the original value (including Undo).
    fn paths_since(&self, base: i64, mut rev: i64) -> OvpResult<Option<BTreeSet<String>>> {
        let mut paths = BTreeSet::new();
        let mut stmt = self
            .conn
            .prepare("SELECT parent_rev, patches FROM commits WHERE rev=?1")
            .map_err(db_err)?;
        while rev != base {
            if rev <= self.initial.revision || rev < base {
                return Ok(None);
            }
            let (parent, raw): (Option<i64>, String) = stmt
                .query_row([rev], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db_err)?;
            let prev = parent.unwrap_or(self.initial.revision);
            if prev >= rev {
                return Err(OvpError::new(
                    ErrorCode::IoFailure,
                    "invalid history ancestry",
                ));
            }
            // Avoid materializing both copies of large masks and curves.
            type PathOnly = (String, serde::de::IgnoredAny, serde::de::IgnoredAny);
            let patches: Vec<PathOnly> = serde_json::from_str(&raw)
                .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
            paths.extend(patches.into_iter().map(|p| p.0));
            rev = prev;
        }
        Ok(Some(paths))
    }
}

// Preserve the original review-only rules, including the V4 rehearsal.
fn review_exception(
    base: &Project,
    head: &Project,
    tx: &Transaction,
    changes: &BTreeSet<String>,
) -> bool {
    let mut edits = changes.iter().filter(|p| p.as_str() != "/name");
    let Some(first) = edits.next() else {
        return changes.is_empty()
            || !tx
                .operations
                .iter()
                .any(|op| matches!(op, Operation::ProjectRename { .. }));
    };
    let [Operation::EffectPut {
        sequence_id,
        clip_id,
        effect,
        ..
    }] = tx.operations.as_slice()
    else {
        return false;
    };
    effect.effect_type == "color.exposure"
        && edits.next().is_none()
        && first == &format!("/sequences/{sequence_id}/clips/{clip_id}/length")
        && head.sequences[sequence_id].clips[clip_id].length
            > base.sequences[sequence_id].clips[clip_id].length
}

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq)]
enum Entity<'a> {
    Clip(&'a str, &'a str),
    Group(&'a str, &'a str),
    Transition(&'a str, &'a str),
    Marker(&'a str, &'a str),
    Track(&'a str, &'a str),
    Asset(&'a str),
    Style(&'a str),
    Format(&'a str),
    Nested(&'a str),
    RequiredFeatures,
    Name,
}
use Entity::*;

// IDs have a restricted alphabet, so the first four JSON Pointer components
// can be interpreted directly. Unknown project-wide changes fail closed.
fn entity(path: &str) -> Option<Entity<'_>> {
    let mut p = path.strip_prefix('/')?.split('/');
    Some(match p.next()? {
        "name" => Name,
        "requiredFeatures" => RequiredFeatures,
        "assets" => Asset(p.next()?),
        "styles" => Style(p.next()?),
        "sequences" => {
            let sid = p.next()?;
            match p.next() {
                Some("clips") => Clip(sid, p.next()?),
                Some("transitions") => Transition(sid, p.next()?),
                Some("tracks") => Track(sid, p.next()?),
                Some("markers") => Marker(sid, p.next()?),
                _ => Format(sid),
            }
        }
        _ => return None,
    })
}

/// Include explicit targets even if a write had no effect at the old base.
/// Other operations (conform, sequence-wide time edits, routing, etc.) still
/// require an exact head. New operation kinds must opt in deliberately.
fn targets<'a>(op: &'a Operation, out: &mut Vec<Entity<'a>>) -> bool {
    use Operation::*;
    match op {
        ClipMove {
            sequence_id: s,
            clip_id: c,
            track_id: t,
            ..
        } => out.extend([Clip(s, c), Track(s, t)]),
        ClipRequire {
            sequence_id: s,
            clip_id: c,
        }
        | ClipInsert {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipRemove {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipTrim {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipLink {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipEnable {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipRename {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipSpeed {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipFade {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipInterpolation {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipSlip {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipPlayback {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | ClipReplace {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | EffectPut {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | EffectRemove {
            sequence_id: s,
            clip_id: c,
            ..
        }
        | EffectParam {
            sequence_id: s,
            clip_id: c,
            ..
        } => out.push(Clip(s, c)),
        ClipShift {
            sequence_id: s,
            clip_ids,
            ..
        } => out.extend(clip_ids.iter().map(|c| Clip(s, c))),
        ClipSplit {
            sequence_id: s,
            clip_id: c,
            right_id,
            ..
        } => out.extend([Clip(s, c), Clip(s, right_id)]),
        ClipSplitMany {
            sequence_id: s,
            splits,
        } => {
            for entry in splits {
                out.extend([Clip(s, &entry.clip_id), Clip(s, &entry.right_id)]);
            }
        }
        EffectPutMany {
            sequence_id: s,
            entries,
        } => out.extend(entries.iter().map(|e| Clip(s, &e.clip_id))),
        MarkerPut {
            sequence_id: s,
            marker_id: m,
            ..
        }
        | MarkerRemove {
            sequence_id: s,
            marker_id: m,
        } => out.push(Marker(s, m)),
        TransitionPut {
            sequence_id: s,
            transition_id: t,
            ..
        }
        | TransitionRemove {
            sequence_id: s,
            transition_id: t,
        } => out.push(Transition(s, t)),
        SequenceEditMany {
            sequence_id: s,
            entries,
        } => {
            for e in entries {
                out.push(match e {
                    TimelineEdit::Place { clip_id, .. } | TimelineEdit::Lift { clip_id } => {
                        Clip(s, clip_id)
                    }
                    TimelineEdit::TransitionPut { transition_id, .. }
                    | TimelineEdit::TransitionRemove { transition_id } => {
                        Transition(s, transition_id)
                    }
                    TimelineEdit::MarkerPut { marker_id, .. }
                    | TimelineEdit::MarkerRemove { marker_id } => Marker(s, marker_id),
                })
            }
        }
        CaptionInsert {
            sequence_id: s,
            track_id: t,
            style_id,
            cues,
        } => {
            out.extend([Track(s, t), Style(style_id)]);
            out.extend(cues.iter().map(|cue| Clip(s, &cue.clip_id)));
        }
        ProjectRename { .. } => out.push(Name),
        _ => return false,
    }
    true
}

fn independent<'a>(
    tx: &'a Transaction,
    patch: &'a [PatchEntry],
    projects: [&'a Project; 3],
    changes: &BTreeSet<String>,
) -> bool {
    let mut todo = Vec::new();
    if !tx.operations.iter().all(|op| targets(op, &mut todo)) {
        return false;
    }
    // Older sync moves and managed gain curves have no recorded reference.
    // In that case any existing audio clip on the sequence could be the input.
    let declared: BTreeSet<_> = tx
        .operations
        .iter()
        .filter_map(|op| match op {
            Operation::ClipRequire { sequence_id, .. } => Some(sequence_id),
            _ => None,
        })
        .collect();
    let mut checked = BTreeSet::new();
    for op in &tx.operations {
        let (sid, id) = match op {
            Operation::ClipMove {
                sequence_id,
                clip_id,
                ..
            } => (sequence_id, clip_id),
            Operation::EffectPut {
                sequence_id,
                clip_id,
                effect_id,
                effect,
                ..
            } if effect.effect_type == "audio.gain" && effect_id.starts_with("duck_") => {
                (sequence_id, clip_id)
            }
            _ => continue,
        };
        if declared.contains(sid) || checked.contains(sid) {
            continue;
        }
        let Some(seq) = projects[0].sequences.get(sid) else {
            continue;
        };
        let audio = |clip: &ovp_format::Clip| {
            seq.tracks[&clip.track_id].kind == ovp_format::TrackKind::Audio
        };
        if seq.clips.get(id).is_some_and(audio) {
            checked.insert(sid);
            todo.extend(
                seq.clips
                    .iter()
                    .filter(|(_, c)| audio(c))
                    .map(|(cid, _)| Clip(sid, cid)),
            );
        }
    }
    for PatchEntry(path, ..) in patch {
        let Some(key) = entity(path) else {
            return false;
        };
        todo.push(key);
    }

    // Read links both ways, across the old, proposed and current states.
    // A newly linked partner, transition or shader input is a dependency too.
    let mut edges = BTreeMap::<Entity, Vec<Entity>>::new();
    let mut connect = |a, b| {
        edges.entry(a).or_default().push(b);
        edges.entry(b).or_default().push(a);
    };
    for p in projects {
        for (s, seq) in &p.sequences {
            for (id, c) in &seq.clips {
                if let Some(group) = &c.link_group {
                    connect(Clip(s, id), Group(s, group));
                }
                for fx in c.effects.values() {
                    if let Some(aux) = fx.params.get("ovpAux").and_then(Value::as_str) {
                        connect(Clip(s, id), Clip(s, aux));
                    }
                }
            }
            for (id, t) in &seq.transitions {
                connect(Transition(s, id), Clip(s, &t.left));
                connect(Transition(s, id), Clip(s, &t.right));
            }
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(key) = todo.pop() {
        if !seen.insert(key) {
            continue;
        }
        if let Some(peers) = edges.get(&key) {
            todo.extend(peers);
        }
        match key {
            Clip(s, id) => {
                todo.push(Format(s));
                for p in projects {
                    let Some(c) = p.sequences.get(s).and_then(|seq| seq.clips.get(id)) else {
                        continue;
                    };
                    todo.push(Track(s, &c.track_id));
                    match &c.source {
                        ClipSource::Asset { asset_id, .. } => todo.push(Asset(asset_id)),
                        ClipSource::Text { style_id, .. } => todo.push(Style(style_id)),
                        ClipSource::Sequence { sequence_id } => todo.push(Nested(sequence_id)),
                        _ => {}
                    }
                    for fx in c.effects.values() {
                        if let Some(asset) = fx.params.get("assetId").and_then(Value::as_str) {
                            todo.push(Asset(asset));
                        }
                    }
                }
            }
            Nested(s) => {
                todo.push(Format(s));
                for p in projects {
                    if let Some(seq) = p.sequences.get(s) {
                        todo.extend(seq.clips.keys().map(|c| Clip(s, c)));
                    }
                }
            }
            Transition(s, id) => {
                todo.push(Format(s));
                for p in projects {
                    if let Some(ovp_format::TransitionKind::Mask(m)) = p
                        .sequences
                        .get(s)
                        .and_then(|seq| seq.transitions.get(id))
                        .map(|t| &t.kind)
                    {
                        todo.push(Asset(&m.asset_id));
                    }
                }
            }
            Track(s, _) | Marker(s, _) => todo.push(Format(s)),
            _ => {}
        }
    }
    changes.iter().all(|path| {
        let Some(change) = entity(path) else {
            return false;
        };
        if let Clip(s, _) | Track(s, _) | Marker(s, _) | Transition(s, _) = change {
            if seen.contains(&Nested(s)) {
                return false;
            }
        }
        !seen.contains(&change)
    })
}

#[cfg(test)]
mod tests;
