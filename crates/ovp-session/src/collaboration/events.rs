//! Per-cut events carry transient work as well as durable timeline revisions.
//! Keep the cursor separate from the revision. Multiple gestures can begin and
//! end between two reads without producing a single journal entry.
use super::*;
use std::collections::VecDeque;

const WINDOW: usize = 256;
const MAX_TARGETS: usize = 24;
pub(super) struct Events {
    stream: uuid::Uuid,
    sequence: u64,
    revision: Option<i64>,
    recent: VecDeque<Value>,
}

impl Default for Events {
    fn default() -> Self {
        Self {
            stream: uuid::Uuid::new_v4(),
            sequence: 0,
            revision: None,
            recent: VecDeque::new(),
        }
    }
}

impl Events {
    pub(super) fn push(&mut self, name: &str, actor: &str, mut fields: Value) {
        self.sequence += 1;
        fields["event"] = json!(name);
        fields["sequence"] = json!(self.sequence);
        fields["revision"] = json!(self.revision);
        fields["actor"] = json!(actor);
        if self.recent.len() == WINDOW {
            self.recent.pop_front();
        }
        self.recent.push_back(fields);
    }

    pub(super) fn attach(&self, response: &mut Value, since: Option<&str>) {
        response["eventCursor"] = json!(format!("{}:{}", self.stream.simple(), self.sequence));
        let Some(cursor) = since else { return };
        let offset = cursor.split_once(':').and_then(|(stream, n)| {
            if stream != self.stream.simple().to_string() {
                return None;
            }
            let count = self.sequence.checked_sub(n.parse::<u64>().ok()?)?;
            self.recent.len().checked_sub(usize::try_from(count).ok()?)
        });
        response["eventsResyncRequired"] = json!(offset.is_none());
        // Never serve a partial tail after a gap. The durable changes array
        // can still be useful when the ephemeral stream has been replaced.
        response["events"] = Value::Array(
            self.recent
                .iter()
                .skip(offset.unwrap_or(self.recent.len()))
                .cloned()
                .collect(),
        );
    }

    pub(super) fn activity(&mut self, actor: &str, a: &Activity, action: &str) {
        let mut fields = json!({"action":action,"runId":a.run,"task":a.task,"progress":a.progress,
            "reserved":a.reserved,"targetsChanged":a.targets_changed,"paused":a.paused,"clipIds":a.ids.iter().take(MAX_TARGETS).collect::<Vec<_>>(),
            "targetsTruncated":a.ids.len()>MAX_TARGETS});
        if let Some((lo, hi)) = a.range {
            fields["startFrame"] = json!(lo);
            fields["endFrame"] = json!(hi);
        }
        if let Some(rev) = a.minimum_base_revision {
            fields["minimumBaseRevision"] = json!(rev);
        }
        fields["colorIndex"] = json!(a.color_index);
        fields["previewCount"] = json!(a.preview.len());
        self.push("agent.activity", actor, fields);
    }

    pub(super) fn gesture(&mut self, name: &str, id: &str, ids: &BTreeSet<String>) {
        self.push(name,"human",json!({"gestureId":id,
            "clipIds":ids.iter().take(MAX_TARGETS).collect::<Vec<_>>(),"targetsTruncated":ids.len()>MAX_TARGETS}));
    }
}

// Report changed media inputs, not an assertion that a particular cached
// result is stale. Receipts are bounded, so never give a partial target list.
fn analysis_impact(paths: &[String], clipped: bool) -> Option<Value> {
    if clipped {
        return Some(json!({"scope":"cut","reason":"truncated"}));
    }
    let mut inputs = Vec::new();
    for path in paths {
        let parts = path.splitn(7, '/').collect::<Vec<_>>();
        let input = match parts.as_slice() {
            ["", "name"]
            | ["", "assets", _, "name"]
            | ["", "sequences", _, "name"]
            | ["", "sequences", _, "markers", ..]
            | ["", "sequences", _, "clips", _, "name"]
            | ["", "sequences", _, "tracks", _, "name" | "locked"] => continue,
            ["", "sequences", seq, "clips", id, rest @ ..] => {
                let aspect = match rest.first().copied() {
                    Some("start" | "length" | "speed" | "sourceIn") => "timing",
                    Some("source") => "source",
                    Some("effects" | "effectOrder" | "fades") => "effects",
                    _ => "clip",
                };
                json!({"sequenceId":seq,"clipId":id,"aspect":aspect})
            }
            ["", "sequences", seq, "tracks", id, rest @ ..] => {
                let aspect = if rest.first() == Some(&"mix") {
                    "mix"
                } else {
                    "track"
                };
                json!({"sequenceId":seq,"trackId":id,"aspect":aspect})
            }
            ["", "sequences", seq, "transitions", id, ..] => {
                json!({"sequenceId":seq,"transitionId":id,"aspect":"transition"})
            }
            ["", "assets", id, ..] => json!({"assetId":id,"aspect":"source"}),
            _ => return Some(json!({"scope":"cut","reason":"structural"})),
        };
        if !inputs.contains(&input) {
            inputs.push(input);
        }
    }
    (!inputs.is_empty()).then(|| json!({"scope":"inputs","inputs":inputs}))
}

impl Cut {
    pub(super) fn observe_targets(&mut self, head: &Arc<Project>) {
        self.observed = self
            .agents
            .values()
            .any(|a| !a.ids.is_empty() || a.range.is_some())
            .then(|| Arc::clone(head));
    }

    // A saved change can affect a linked partner, a dependency in a nested
    // sequence, or an unnamed ripple victim. Never infer safety from the
    // abbreviated paths in notifications. If history is missing, fail closed
    // for the hint without reporting a failed save after the journal commit.
    fn invalidate_targets(
        &mut self,
        store: &WorkspaceStore,
        branch: &str,
        receipt: Option<&Receipt>,
    ) {
        let Some(old) = self.observed.take() else {
            return;
        };
        let head = store.shared_head(branch).ok();
        let paths = receipt
            .filter(|rc| {
                rc.previous_revision == old.revision
                    && head.as_ref().is_some_and(|p| p.revision == rc.revision)
            })
            .and_then(|rc| store.committed_paths(rc).ok());
        for (actor, a) in &mut self.agents {
            if (a.ids.is_empty() && a.range.is_none())
                || receipt.is_some_and(|rc| &rc.actor == actor)
            {
                continue;
            }
            if let (Some(p), Some(paths)) = (&head, &paths) {
                if matches!(a.targets().inputs_changed(&old, p, paths), Ok(false)) {
                    continue;
                }
            }
            a.targets_changed = true;
            a.minimum_base_revision = self.events.revision;
            a.reserved = false;
            self.events.activity(actor, a, "targetsChanged");
        }
        if let Some(p) = head {
            self.observe_targets(&p);
        }
    }

    // Reconcile changes made outside the regular commit path (including
    // external project-file reconciliation). Ordinary status reads are O(1)
    // in timeline size. Journal ancestry handles interleaved private cuts.
    pub(super) fn observe(
        &mut self,
        store: &WorkspaceStore,
        branch: &str,
        revision: i64,
    ) -> OvpResult<()> {
        match self.events.revision {
            None => self.events.revision = Some(revision),
            Some(current) if current != revision => {
                for rc in store.history_list(branch, None, 100)? {
                    self.record(store, branch, &rc, None);
                }
                if self.events.revision != Some(revision) {
                    for agent in self.agents.values_mut() {
                        agent.preview.clear();
                    }
                    self.events = Events {
                        revision: Some(revision),
                        ..Events::default()
                    };
                    self.invalidate_targets(store, branch, None);
                }
            }
            _ => {}
        }
        Ok(())
    }

    // Native clients reserve a transaction ID when a drag starts. For older
    // clients only match an unambiguous, explicit edit target. A ripple's
    // receipt can omit the handle and list hundreds of unrelated clips.
    fn saved_gesture(&mut self, rc: &Receipt, tx: Option<&Transaction>) -> Option<&str> {
        use ovp_format::Operation::*;
        if rc.actor != "human" {
            return None;
        }
        let mut legacy = None;
        let mut ambiguous = false;
        for (id, g) in &mut self.gestures {
            if let Some(bound) = &g.transaction_id {
                if bound == &rc.transaction_id {
                    g.saved = true;
                    return Some(id);
                }
            } else if !g.saved
                && tx.is_some_and(|tx| {
                    tx.operations.iter().any(|op| match op {
                        ClipMove { clip_id, .. }
                        | ClipTrim { clip_id, .. }
                        | ClipSlip { clip_id, .. }
                        | ClipPlayback { clip_id, .. } => g.ids.contains(clip_id),
                        _ => false,
                    })
                })
            {
                ambiguous |= legacy.is_some();
                legacy = Some((id, g));
            }
        }
        if ambiguous {
            return None;
        }
        let (id, g) = legacy?;
        g.saved = true;
        Some(id)
    }

    fn record(
        &mut self,
        store: &WorkspaceStore,
        branch: &str,
        rc: &Receipt,
        tx: Option<&Transaction>,
    ) {
        if rc.status != ovp_format::ReceiptStatus::Committed
            || self.events.revision != Some(rc.previous_revision)
            || rc.revision <= rc.previous_revision
        {
            return;
        }
        // Proposed positions are relative to a specific head. This includes
        // history steps, accepted proposals and commits by other actors.
        for agent in self.agents.values_mut() {
            agent.preview.clear();
        }
        self.events.revision = Some(rc.revision);
        let clipped = rc.path_count.unwrap_or(rc.paths.len()) > rc.paths.len().min(MAX_TARGETS);
        let affected = rc.paths.iter().take(MAX_TARGETS).collect::<Vec<_>>();
        let mut commit = json!({"transactionId":rc.transaction_id,"runId":rc.run_id,
            "previousRevision":rc.previous_revision,"approvedBy":rc.approved_by});
        if let Some(id) = self.saved_gesture(rc, tx) {
            commit["gestureId"] = json!(id);
        }
        self.events.push("edit.committed", &rc.actor, commit);
        self.events.push(
            "timeline.changed",
            &rc.actor,
            json!({
            "previousRevision":rc.previous_revision,"paths":affected,"pathsTruncated":clipped}),
        );
        if let Some(mut impact) = analysis_impact(&rc.paths, clipped) {
            impact["previousRevision"] = json!(rc.previous_revision);
            impact["paths"] = json!(affected);
            impact["pathsTruncated"] = json!(clipped);
            self.events.push("analysis.invalidated", &rc.actor, impact);
        }
        self.invalidate_targets(store, branch, Some(rc));
    }
}

impl Collaboration {
    pub(crate) fn recorded(
        &mut self,
        store: &WorkspaceStore,
        branch: &str,
        rc: &Receipt,
        tx: Option<&Transaction>,
    ) {
        if let Some(cut) = self.0.get_mut(branch) {
            cut.record(store, branch, rc, tx);
        }
    }

    pub(crate) fn conflict(
        &mut self,
        branch: &str,
        actor: &str,
        tx: Option<&Transaction>,
        error: &OvpError,
    ) {
        if !matches!(
            error.code,
            ErrorCode::RevisionConflict | ErrorCode::RevertConflict
        ) {
            return;
        }
        if let Some(cut) = self.0.get_mut(branch) {
            cut.events.push("conflict.detected",actor,json!({"code":error.code.as_str(),
                "transactionId":tx.map(|t|&t.transaction_id),"baseRevision":tx.map(|t|t.base_revision)}));
        }
    }
}
