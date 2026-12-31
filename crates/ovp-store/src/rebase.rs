//! Optimistic concurrency for editor agents. A fresh transaction still takes
//! the normal reducer path. Only a stale edit needs a dependency check.
use super::*;
use ovp_format::{ClipSource, TimelineEdit, V5_SCHEMA_VERSION};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Policy {
    Strict,
    Human,
    Agent,
    Review,
}

impl WorkspaceStore {
    /// A dry run does not reserve a revision. Commit repeats the entire check
    /// inside the writer transaction, after authorization and replay lookup.
    pub fn validate_edit(&self, tx: &Transaction, actor: &str) -> OvpResult<Receipt> {
        self.validate_with_guards(tx, actor, &EditGuards::default())
    }

    pub fn validate_with_guards(
        &self,
        tx: &Transaction,
        actor: &str,
        guards: &EditGuards,
    ) -> OvpResult<Receipt> {
        let head = self.shared_head(&tx.branch_id)?;
        let policy = if actor == "human" {
            Policy::Human
        } else {
            Policy::Agent
        };
        let (draft, rc) = self.reduce_edit(&head, tx, actor, None, policy)?;
        guards.check(tx, &head, &draft)?;
        Ok(rc)
    }

    /// Run the same dependency and guard checks as commit. Report only the
    /// guards that actually block this draft, after ruling out stale inputs.
    pub fn inspect_edit(
        &self,
        tx: &Transaction,
        actor: &str,
        protections: &[EditGuards],
    ) -> OvpResult<(Receipt, Vec<usize>)> {
        let head = self.shared_head(&tx.branch_id)?;
        let (draft, receipt) = self.reduce_edit(&head, tx, actor, None, Policy::Agent)?;
        let mut blockers = Vec::new();
        for (index, guards) in protections.iter().enumerate() {
            match guards.check(tx, &head, &draft) {
                Ok(()) => {}
                Err(e) if e.code == ErrorCode::RevisionConflict => blockers.push(index),
                Err(e) => return Err(e),
            }
        }
        Ok((receipt, blockers))
    }

    /// Receipts abbreviate long ripple edits. The journal holds every path.
    pub fn committed_paths(&self, rc: &Receipt) -> OvpResult<BTreeSet<String>> {
        if rc.path_count.unwrap_or(rc.paths.len()) <= rc.paths.len() {
            return Ok(rc.paths.iter().cloned().collect());
        }
        self.paths_since(rc.previous_revision, rc.revision, Policy::Agent)?
            .ok_or_else(|| OvpError::new(ErrorCode::RevisionConflict, "Missing edit history."))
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
            .paths_since(tx.base_revision, head.revision, policy)?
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
            if !independent(
                tx,
                &patch,
                [&base, &planned, head],
                &changes,
                policy != Policy::Human,
            ) {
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
    fn paths_since(
        &self,
        base: i64,
        mut rev: i64,
        policy: Policy,
    ) -> OvpResult<Option<BTreeSet<String>>> {
        let mut paths = BTreeSet::new();
        let mut stmt = self
            .conn
            .prepare("SELECT parent_rev, patches, actor FROM commits WHERE rev=?1")
            .map_err(db_err)?;
        while rev != base {
            if rev <= self.initial.revision || rev < base {
                return Ok(None);
            }
            let (parent, raw, actor): (Option<i64>, String, String) = stmt
                .query_row([rev], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(db_err)?;
            // A gesture can outlive a background edit. Keep strict ordering
            // between foreground edits (including undo and restore).
            if policy == Policy::Human && actor == "human" {
                return Ok(None);
            }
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
    TrackLayout(&'a str),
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
        AssetAdd { asset_id, .. } => out.push(Asset(asset_id)),
        TrackMix {
            sequence_id,
            track_id,
            ..
        } => out.push(Track(sequence_id, track_id)),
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
    infer_inputs: bool,
) -> bool {
    let mut todo = Vec::new();
    if !tx.operations.iter().all(|op| targets(op, &mut todo)) {
        return false;
    }
    analysis_roots(&tx.operations, projects, &mut todo, infer_inputs);
    for PatchEntry(path, ..) in patch {
        let Some(key) = entity(path) else {
            return false;
        };
        todo.push(key);
    }
    disjoint(todo, projects, changes)
}

// Inputs measured to produce an edit can be absent from its saved patches.
fn analysis_roots<'a>(
    ops: &'a [Operation],
    projects: [&'a Project; 3],
    todo: &mut Vec<Entity<'a>>,
    infer_inputs: bool,
) {
    // Studio declares measured sync and ducking references explicitly in
    // V5. A direct human drag has no implicit sequence-wide read set.
    for op in ops {
        if let Operation::ClipRequire {
            sequence_id,
            clip_id,
        } = op
        {
            todo.push(Clip(sequence_id, clip_id));
        }
    }
    if !infer_inputs && projects[0].schema_version == V5_SCHEMA_VERSION {
        return;
    }
    // A track mix may have been calculated from any clip on its lane.
    // Track clips in both snapshots, including ones added or moved away.
    for op in ops {
        if let Operation::TrackMix {
            sequence_id,
            track_id,
            ..
        } = op
        {
            for project in projects {
                if let Some(seq) = project.sequences.get(sequence_id) {
                    todo.extend(
                        seq.clips
                            .iter()
                            .filter(|(_, c)| c.track_id == *track_id)
                            .map(|(id, _)| Clip(sequence_id, id)),
                    );
                }
            }
        }
    }
    // Older sync moves and managed gain curves have no recorded reference.
    // In that case any existing audio clip on the sequence could be the input.
    let declared: BTreeSet<_> = ops
        .iter()
        .filter_map(|op| match op {
            Operation::ClipRequire { sequence_id, .. } => Some(sequence_id),
            _ => None,
        })
        .collect();
    let mut checked = BTreeSet::new();
    for op in ops {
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
        // The inverse may predate the measured clip, or the recovery
        // being undone may have removed it. Use the first state where
        // the move or duck has a subject.
        let Some(seq) = projects
            .iter()
            .filter_map(|p| p.sequences.get(sid))
            .find(|seq| seq.clips.contains_key(id))
        else {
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
}

fn disjoint<'a>(
    todo: Vec<Entity<'a>>,
    projects: [&'a Project; 3],
    changes: &BTreeSet<String>,
) -> bool {
    disjoint_by(todo, projects, changes, entity)
}

fn disjoint_by<'a, 'b>(
    mut todo: Vec<Entity<'a>>,
    projects: [&'a Project; 3],
    changes: impl IntoIterator<Item = &'b String>,
    classify: fn(&str) -> Option<Entity<'_>>,
) -> bool {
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
            Track(s, _) | Marker(s, _) | TrackLayout(s) => todo.push(Format(s)),
            _ => {}
        }
    }
    changes.into_iter().all(|path| {
        let Some(change) = classify(path) else {
            return false;
        };
        if let Clip(s, _) | Track(s, _) | Marker(s, _) | Transition(s, _) | TrackLayout(s) = change
        {
            if seen.contains(&Nested(s)) {
                return false;
            }
        }
        !seen.contains(&change)
    })
}

// A recorded layout change is independent of clip positions on surviving
// tracks. For incoming transactions keep the stricter sequence-wide check.
fn history_entity(path: &str) -> Option<Entity<'_>> {
    match entity(path)? {
        Format(s) if path == format!("/sequences/{s}/trackOrder") => Some(TrackLayout(s)),
        key => Some(key),
    }
}

struct RecordedEdit {
    revision: i64,
    actor: String,
    tx: String,
    ops: Vec<Operation>,
    infer_inputs: bool,
}
fn recorded_edit(store: &WorkspaceStore, revision: i64) -> OvpResult<RecordedEdit> {
    let failure = || {
        OvpError::new(
            ErrorCode::RevertConflict,
            format!("Cannot verify the inputs of r{revision}."),
        )
    };
    let mut query = store
        .conn
        // Studio 0.5 saved sync moves and ducking gain curves before V5
        // gained clip.require. Its canonical request still names the action.
        .prepare_cached("SELECT c.actor,c.tx_id,c.ops,
                    c.actor!='human' OR json_extract(c.receipt,'$.approvedBy') IS NOT NULL OR
                    coalesce(json_extract(r.request,'$.description') IN ('Studio • syncAudio','Studio • duckMusic'),0)
                  FROM commits c LEFT JOIN requests r
                    ON r.branch=c.branch_id AND r.actor=c.actor AND r.tx=c.tx_id
                  WHERE c.rev=?1")
        .map_err(db_err)?;
    let (actor, tx, ops, infer_inputs): (String, String, String, bool) = query
        .query_row([revision], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(db_err)?;
    // Imports carry verified snapshot deltas, not analysis commands.
    // Keep the entry to name its actual writes on a collision.
    let ops = match serde_json::from_str::<Vec<Operation>>(&ops) {
        Ok(ops) => ops,
        Err(_) => {
            let record: Vec<Value> = serde_json::from_str(&ops).map_err(|_| failure())?;
            if !matches!(record.as_slice(), [r] if
                    (r["op"] == "external.import" && r["digest"].is_string()) ||
                    (r["op"] == "history.import" && r["revision"] == revision))
            {
                return Err(failure());
            }
            vec![]
        }
    };
    Ok(RecordedEdit {
        revision,
        actor,
        tx,
        ops,
        infer_inputs,
    })
}

// A verbatim audio move already implies its reference clips at review
// and in history. Don't turn a single move into thousands of operations.
// If one read is missing, preserve every explicit reference for its
// sequence: adding a single clip.require suppresses legacy inference there.
pub(super) fn replay_inputs(
    base: &Project,
    desired: &Project,
    ops: &[Operation],
    required: &BTreeSet<(String, String)>,
) -> BTreeSet<(String, String)> {
    if required.is_empty() {
        return BTreeSet::new();
    }
    let mut explicit = BTreeSet::new();
    for project in [base, desired] {
        let mut roots = vec![];
        analysis_roots(ops, [project; 3], &mut roots, true);
        let covered = roots
            .into_iter()
            .filter_map(|root| match root {
                Clip(s, c) => Some((s, c)),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        for (s, c) in required {
            if !covered.contains(&(s.as_str(), c.as_str())) {
                explicit.insert(s);
            }
        }
    }
    required
        .iter()
        .filter(|(s, _)| explicit.contains(s))
        .cloned()
        .collect()
}

/// A squash can be reconstructed from net patches after Undo, recovery or
/// batching. The rebuilt writes alone cannot say which clips were measured.
/// Preserve live inputs and check them against changes on Original before
/// staging, as well as at review and any later selective undo.
pub(super) fn guard_merge_inputs(
    store: &WorkspaceStore,
    source: &Project,
    desired: &Project,
    edits: &[i64],
) -> OvpResult<BTreeSet<(String, String)>> {
    let snapshots = [source, desired, desired];
    let mut required = BTreeSet::new();
    let mut reads = BTreeSet::new();
    // Even with verbatim replay, analyse each revision separately. A new
    // sync with an explicit reference must not suppress inference for a
    // different, older sync on the same sequence.
    for &revision in edits {
        let edit = recorded_edit(store, revision)?;
        let (mix, other): (Vec<_>, Vec<_>) = edit
            .ops
            .into_iter()
            .partition(|op| matches!(op, Operation::TrackMix { .. }));
        // Lane reads protect the interval between forking and staging.
        // They stay implicit in track.mix at approval, so a large lane
        // does not require an extra operation per clip in the proposal.
        for (operations, explicit) in [(&mix, false), (&other, true)] {
            let mut roots = vec![];
            analysis_roots(operations, snapshots, &mut roots, edit.infer_inputs);
            for root in roots {
                if let Clip(s, c) = root {
                    let id = (s.to_owned(), c.to_owned());
                    if explicit
                        && source
                            .sequences
                            .get(s)
                            .is_some_and(|seq| seq.clips.contains_key(c))
                    {
                        required.insert(id.clone());
                    }
                    reads.insert(id);
                }
            }
        }
    }
    if reads.is_empty() || std::ptr::eq(source, desired) {
        return Ok(required);
    }
    let (a, b) = ovp_domain::diff::project_delta_inputs(source, desired)?;
    let paths = json_patches(&a, &b)
        .into_iter()
        .map(|p| p.0)
        .collect::<BTreeSet<_>>();
    let roots = reads.iter().map(|(s, c)| Clip(s, c)).collect();
    if !disjoint_by(roots, snapshots, &paths, history_entity) {
        return Err(OvpError::new(ErrorCode::RevisionConflict,
            "Original changed a clip used for analysis. Compare the cuts and repeat the measurement before merging."));
    }
    Ok(required)
}

/// Invert only the selected step against today's head. Never restore the
/// whole prior snapshot over a collaborator's later, independent changes.
pub(super) fn invert_step(
    store: &WorkspaceStore,
    branch: &str,
    later_agents: &[HistoryStep],
    source: &Project,
    parent: &Project,
    head: &Project,
) -> OvpResult<Project> {
    let failure = || {
        OvpError::new(
            ErrorCode::RevertConflict,
            "Later work depends on this edit. Review History before reverting it.",
        )
        .with_current_revision(head.revision)
    };
    let (a, b) = ovp_domain::diff::project_delta_inputs(source, parent)?;
    let inverse = json_patches(&a, &b);
    let (a, b) = ovp_domain::diff::project_delta_inputs(source, head)?;
    let later = json_patches(&a, &b);
    if later.is_empty() {
        return Ok(parent.clone());
    }
    let projects = [source, parent, head];
    let inverse_paths: BTreeSet<_> = inverse.iter().map(|p| p.0.clone()).collect();
    let mut inverse_roots = inverse_paths
        .iter()
        .map(|p| history_entity(p))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(failure)?;
    let reinstated = store
        .reinstated_edits(branch, source.revision, parent.revision)?
        .into_iter()
        .map(|rev| recorded_edit(store, rev))
        .collect::<OvpResult<Vec<_>>>()?;
    for edit in &reinstated {
        analysis_roots(&edit.ops, projects, &mut inverse_roots, edit.infer_inputs);
    }
    let later_paths: BTreeSet<_> = later.into_iter().map(|p| p.0).collect();

    // We are applying an inverse patch, not replaying later requests. Their
    // actual writes are in the net delta, including ripple and track changes.
    // Add the inputs of measured edits separately, even for mixed batches.
    let mut edits = Vec::new();
    for step in later_agents.iter().take_while(|s| s.rev > source.revision) {
        let Some(revision) = step.agent_revision else {
            continue;
        };
        edits.push(recorded_edit(store, revision)?);
    }
    let independent = |paths: &BTreeSet<String>, edits: &[RecordedEdit]| {
        let Some(mut roots) = paths
            .iter()
            .map(|p| history_entity(p))
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        for edit in edits {
            analysis_roots(&edit.ops, projects, &mut roots, edit.infer_inputs);
        }
        disjoint_by(inverse_roots.clone(), projects, paths, history_entity)
            && disjoint_by(roots, projects, &inverse_paths, history_entity)
    };
    if !independent(&later_paths, &edits) {
        // Only on a conflict, locate the responsible revision using full
        // patches. The last agent commit may be completely unrelated.
        for edit in &edits {
            let raw: String = store
                .conn
                .query_row(
                    "SELECT patches FROM commits WHERE rev=?1",
                    [edit.revision],
                    |r| r.get(0),
                )
                .map_err(db_err)?;
            type PathOnly = (String, serde::de::IgnoredAny, serde::de::IgnoredAny);
            let writes: Vec<PathOnly> = serde_json::from_str(&raw).map_err(|_| failure())?;
            let paths = writes
                .into_iter()
                .map(|p| p.0)
                .filter(|p| later_paths.contains(p))
                .collect();
            if !independent(&paths, std::slice::from_ref(edit)) {
                let mut error = failure();
                let summary = if edit.ops.is_empty() {
                    "import".to_string()
                } else if let [one] = edit.ops.as_slice() {
                    let op = serde_json::to_value(one).unwrap_or_default();
                    op["op"].as_str().unwrap_or("edit").to_owned()
                } else {
                    format!("{} operations", edit.ops.len())
                };
                error.message = format!(
                    "{} edit “{}” ({summary}) by {} at r{} depends on this edit. Review it in History.",
                    if edit.actor == "human" { "Your" } else { "Agent" }, edit.tx, edit.actor, edit.revision
                );
                return Err(error);
            }
        }
        return Err(failure());
    }
    let mut doc = serde_json::to_value(head).map_err(|_| failure())?;
    for PatchEntry(key, before, after) in inverse {
        if !after_images_equal(&read_pointer(&doc, &key), &before) {
            return Err(failure());
        }
        write_pointer(&mut doc, &key, &after)?;
    }
    let result: Project = serde_json::from_value(doc).map_err(|_| failure())?;
    ovp_domain::validate::validate_change(&result, head).map_err(|_| failure())?;
    Ok(result)
}

#[cfg(test)]
mod tests;

/// Ephemeral editor state captured under the session's writer lock. It is
/// never supplied by a transaction or restored from the project file.
#[derive(Default)]
pub struct EditGuards {
    pub clips: BTreeSet<String>,
    pub ranges: Vec<(i64, i64)>,
    pub run_id: Option<String>,
    pub checkpoint_revision: Option<i64>,
    pub paused: bool,
    /// Only supplied by a paired client opting into a particular activity.
    pub expected_run: Option<String>,
    /// A task may measure a clip that the resulting write never names.
    pub minimum_base_revision: Option<i64>,
}

impl EditGuards {
    fn protected_paths(&self, old: &Project, draft: &Project) -> OvpResult<BTreeSet<String>> {
        let sid = &old.main_sequence_id;
        let path = |id: &str| format!("/sequences/{sid}/clips/{id}");
        let mut protected: BTreeSet<String> = self.clips.iter().map(|id| path(id)).collect();
        // Protect both the clips already in the range and moves/inserts into
        // empty space. Audio clip times are sample positions.
        for p in [old, draft] {
            let seq = p.sequences.get(sid).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::RevisionConflict,
                    "The protected sequence changed.",
                )
            })?;
            let fps = ovp_time::Rational::from_wire_positive(seq.fps)?;
            for &(start, end) in &self.ranges {
                let samples = (
                    ovp_time::frame_sample(start, fps)?,
                    ovp_time::frame_sample(end, fps)?,
                );
                for (id, marker) in &seq.markers {
                    if marker.frame < end
                        && marker.frame.saturating_add(marker.length.max(1)) > start
                    {
                        protected.insert(format!("/sequences/{sid}/markers/{id}"));
                    }
                }
                for (id, c) in &seq.clips {
                    let (lo, hi) = if seq.tracks[&c.track_id].kind == ovp_format::TrackKind::Audio {
                        samples
                    } else {
                        (start, end)
                    };
                    if c.start < hi && c.start.saturating_add(c.length) > lo {
                        protected.insert(path(id));
                    }
                }
            }
        }
        Ok(protected)
    }

    /// A claim on a clip covers its linked and transition partners. Time-only
    /// claims still use half-open intervals, even over an empty gap.
    pub fn overlaps(&self, other: &Self, project: &Project) -> OvpResult<bool> {
        if self
            .ranges
            .iter()
            .any(|&(lo, hi)| other.ranges.iter().any(|&(a, b)| a < hi && lo < b))
        {
            return Ok(true);
        }
        let touches = |source: &Self, target: &Self| -> OvpResult<bool> {
            if source.clips.is_empty() || (target.clips.is_empty() && target.ranges.is_empty()) {
                return Ok(false);
            }
            let roots = source
                .clips
                .iter()
                .map(|id| Clip(&project.main_sequence_id, id))
                .collect();
            Ok(!disjoint(
                roots,
                [project; 3],
                &target.protected_paths(project, project)?,
            ))
        };
        Ok(touches(self, other)? || touches(other, self)?)
    }

    /// Use both sides of a move or deletion so that leaving the watched
    /// range invalidates an analysis just as entering it does.
    pub fn inputs_changed(
        &self,
        old: &Project,
        head: &Project,
        paths: &BTreeSet<String>,
    ) -> OvpResult<bool> {
        if old.main_sequence_id != head.main_sequence_id {
            return Ok(true);
        }
        let protected = self.protected_paths(old, head)?;
        let roots = protected.iter().filter_map(|p| entity(p)).collect();
        // Labels are not measured inputs. Filter only the exact name field
        // here, leaving write conflicts and selective undo unchanged.
        let inputs = paths.iter().filter(|path| {
            !(path.ends_with("/name")
                && matches!(
                    path.split('/').collect::<Vec<_>>().as_slice(),
                    ["", "sequences", _, "clips", _, "name"]
                ))
        });
        Ok(!disjoint_by(
            roots,
            [old, head, old],
            inputs,
            history_entity,
        ))
    }

    pub(super) fn check(&self, tx: &Transaction, old: &Project, draft: &Project) -> OvpResult<()> {
        if self.expected_run.is_some() && self.expected_run != self.run_id {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "The task ended or changed. Inspect the cut before starting new work.",
            )
            .with_current_revision(old.revision));
        }
        if self.paused {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "The editor paused this agent. Wait for the editor to resume it.",
            ));
        }
        if self
            .minimum_base_revision
            .is_some_and(|rev| tx.base_revision < rev)
        {
            return Err(OvpError::new(ErrorCode::RevisionConflict,
                "This task's inputs changed. Inspect the cut, repeat affected analysis and rebuild the edit.")
                .with_current_revision(old.revision));
        }
        if self.clips.is_empty() && self.ranges.is_empty() {
            return Ok(());
        }
        let protected = self.protected_paths(old, draft)?;
        let (a, b) = ovp_domain::diff::project_delta_inputs(old, draft)?;
        let changes = json_patches(&a, &b);
        let written = changes.iter().map(|entry| entry.0.clone()).collect();
        // Check both directions. A nested edit can change the picture in a
        // protected parent even if the edit never names that parent.
        let roots = protected.iter().filter_map(|p| entity(p)).collect();
        if !independent(tx, &changes, [old, draft, old], &protected, true)
            || !disjoint(roots, [old, draft, old], &written)
        {
            return Err(OvpError::new(ErrorCode::RevisionConflict,
                "This edit intersects active timeline work. Check collaboration_status, wait for release and inspect the cut again.")
                .with_current_revision(old.revision));
        }
        Ok(())
    }
}
