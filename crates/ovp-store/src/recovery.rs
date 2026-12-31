//! Human recovery uses the cut's full journal, never the bounded History UI
//! or the truncated paths in a receipt. Preview and apply share one planner.
use super::*;
use serde_json::json;

struct Entry {
    rev: i64,
    parent: i64,
    actor: String,
    run: Option<String>,
    op: String,
    approved: bool,
    active: bool,
}
impl Entry {
    fn control(&self) -> bool {
        matches!(self.op.as_str(), "history.restore" | "run.revert")
    }

    fn executable(&self) -> bool {
        self.active
            && !self.control()
            && !matches!(self.op.as_str(), "history.import" | "external.import")
    }

    fn agent(&self) -> bool {
        !matches!(self.actor.as_str(), "human" | "imported")
    }
}

#[derive(Clone, Copy)]
enum Review<'a> {
    Editor {
        mode: &'a str,
        revision: Option<i64>,
        confirmation: Option<&'a str>,
    },
    Agent {
        actor: &'a str,
        run: &'a str,
        selection: RunSelection,
    },
}

enum Plan {
    Restore(i64),
    Compare {
        subject: String,
        start: i64,
        end: i64,
    },
    Reverse {
        subject: String,
        revisions: Vec<i64>,
    },
}

fn no_undo() -> OvpError {
    OvpError::new(ErrorCode::NoUndo, "This edit has already been reversed.")
}

fn invalid(message: &str) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, message)
}

impl WorkspaceStore {
    // Keep the activity's starting head, even if a human committed between
    // the announcement and the agent's first save. Written in the same WAL
    // transaction as the edit. Older journals fall back to the first parent.
    pub(super) fn remember_checkpoint(&self, rc: &Receipt, guards: &EditGuards) -> OvpResult<()> {
        if let (Some(id), Some(rev)) = (&rc.run_id, guards.checkpoint_revision) {
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO meta(key,value) VALUES(?1,?2)",
                    params![format!("checkpoint:{id}"), rev],
                )
                .map_err(db_err)?;
        }
        Ok(())
    }

    // Before exact revision lists were journalled the native command always
    // selected by run ID on Original, optionally filtering by revision or by
    // mix-only edits. Reconstruct that filter against the head it actually saw.
    fn reversed_revisions(&self, branch: &str, entry: &Entry, op: &Value) -> OvpResult<Vec<i64>> {
        if let Some(ids) = op.get("revisions") {
            return serde_json::from_value(ids.clone())
                .map_err(|_| invalid("Invalid recovery record."));
        }
        let run = op["runId"]
            .as_str()
            .ok_or_else(|| invalid("Missing run ID."))?;
        let selection = match op["selection"].as_str() {
            None | Some("all") => RunSelection::All,
            Some("audio") => RunSelection::AudioMix,
            Some(label) => RunSelection::Revision(
                label
                    .strip_prefix('r')
                    .and_then(|n| n.parse().ok())
                    .ok_or_else(|| invalid("Unknown recovery selection."))?,
            ),
        };
        let head = if selection == RunSelection::AudioMix {
            Some(self.snapshot(Some(entry.parent), branch)?)
        } else {
            None
        };
        let mut query = self
            .conn
            .prepare("SELECT rev FROM commits WHERE branch_id=?1 AND run_id=?2 AND rev<?3")
            .map_err(db_err)?;
        let mut rows = query
            .query(params![branch, run, entry.rev])
            .map_err(db_err)?;
        let mut ids = vec![];
        while let Some(row) = rows.next().map_err(db_err)? {
            let rev = row.get(0).map_err(db_err)?;
            if let Some(project) = &head {
                if !self.mix_only(rev, project)? {
                    continue;
                }
            } else if let RunSelection::Revision(n) = selection {
                if n != rev {
                    continue;
                }
            }
            ids.push(rev);
        }
        Ok(ids)
    }

    fn mix_only(&self, rev: i64, project: &Project) -> OvpResult<bool> {
        let raw: String = self
            .conn
            .query_row("SELECT patches FROM commits WHERE rev=?1", [rev], |r| {
                r.get(0)
            })
            .map_err(db_err)?;
        let patches: Vec<PatchEntry> =
            serde_json::from_str(&raw).map_err(|_| invalid("Invalid patch."))?;
        RunSelection::AudioMix.selects(rev, &patches, project)
    }

    fn active_edits_at(&self, branch: &str, revision: i64) -> OvpResult<BTreeSet<i64>> {
        Ok(self
            .recovery_history(branch, None, revision)?
            .into_iter()
            .filter(Entry::executable)
            .map(|e| e.rev)
            .collect())
    }

    // Inverting a recovery can bring back an analysis whose input clips
    // never appear in the inverse patch itself.
    pub(super) fn reinstated_edits(
        &self,
        branch: &str,
        source: i64,
        parent: i64,
    ) -> OvpResult<Vec<i64>> {
        let control: bool = self
            .conn
            .query_row(
                "SELECT coalesce(json_extract(ops,'$[0].op') IN ('history.restore','run.revert'),0)
             FROM commits WHERE rev=?1",
                [source],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        if !control {
            return Ok(vec![]);
        }
        let from = self.active_edits_at(branch, source)?;
        let to = self.active_edits_at(branch, parent)?;
        Ok(to.difference(&from).copied().collect())
    }

    // Assign each surviving edit to the exact range which introduced it.
    // A pick of a Redo can reactivate an earlier, unselected sync. A later
    // pick of its inverse must also remove that dependency.
    pub(super) fn merge_inputs_by_range(
        &self,
        branch: &str,
        selected: &[i64],
        ranges: &[(i64, i64)],
        cherry_pick: bool,
    ) -> OvpResult<std::collections::BTreeMap<i64, Vec<i64>>> {
        use std::collections::BTreeMap;
        let entries = self.recovery_history(branch, Some(selected), i64::MAX)?;
        let mut origins = BTreeMap::new();
        let mut remaining = entries.as_slice();
        for &(parent, tip) in ranges {
            // Entries are newest first, ranges oldest first. Consume the
            // suffix whose complete ancestry was selected for this range.
            let at = remaining.partition_point(|e| e.rev > tip);
            let (later, range) = remaining.split_at(at);
            remaining = later;
            if cherry_pick && range.iter().any(Entry::control) {
                let before = self.active_edits_at(branch, parent)?;
                let after = self.active_edits_at(branch, tip)?;
                for rev in before.difference(&after) {
                    origins.remove(rev);
                }
                for &rev in after.difference(&before) {
                    origins.insert(rev, tip);
                }
            } else {
                // A squash includes the exact ancestry even for a nested cut.
                for e in range.iter().filter(|e| e.executable()) {
                    origins.insert(e.rev, tip);
                }
            }
        }
        let mut grouped = BTreeMap::new();
        for (rev, tip) in origins {
            grouped.entry(tip).or_insert_with(Vec::new).push(rev);
        }
        Ok(grouped)
    }

    fn recovery_history(
        &self,
        branch: &str,
        selected: Option<&[i64]>,
        through: i64,
    ) -> OvpResult<Vec<Entry>> {
        let (predicate, key) = match selected {
            None => ("branch_id=?1", branch.to_string()),
            Some(ids) => (
                "rev IN (SELECT value FROM json_each(?1))",
                canonical_serialize(&ids)?,
            ),
        };
        let mut query = self
            .conn
            .prepare(&format!(
                "SELECT rev,parent_rev,actor,json_extract(receipt,'$.runId'),
             coalesce(json_extract(ops,'$[0].op'),''), json_extract(receipt,'$.approvedBy'),
             json_extract(ops,'$[0].sourceRevision'),json_extract(ops,'$[0].targetRevision'),
             CASE WHEN json_extract(ops,'$[0].op')='run.revert' THEN json_extract(ops,'$[0]') END
             FROM commits WHERE {predicate} AND rev<=?2 ORDER BY rev DESC"
            ))
            .map_err(db_err)?;
        let mut rows = query.query(params![key, through]).map_err(db_err)?;
        let mut masked = BTreeSet::new();
        let mut ceiling = i64::MAX;
        let mut entries = vec![];
        while let Some(row) = rows.next().map_err(db_err)? {
            let rev = row.get(0).map_err(db_err)?;
            let entry = Entry {
                rev,
                parent: row.get(1).map_err(db_err)?,
                actor: row.get(2).map_err(db_err)?,
                run: row.get(3).map_err(db_err)?,
                op: row.get(4).map_err(db_err)?,
                approved: row.get::<_, Option<String>>(5).map_err(db_err)?.as_deref()
                    == Some("human"),
                active: rev <= ceiling && !masked.contains(&rev),
            };
            // Undoing a recovery (or redoing an agent edit) masks the
            // inverse, making the original edits eligible again.
            if entry.active {
                match entry.op.as_str() {
                    "history.restore" => {
                        if let Some(source) = row.get::<_, Option<i64>>(6).map_err(db_err)? {
                            masked.insert(source);
                        } else if let Some(target) = row.get::<_, Option<i64>>(7).map_err(db_err)? {
                            ceiling = ceiling.min(target);
                        }
                    }
                    "run.revert" => {
                        let raw: String = row.get(8).map_err(db_err)?;
                        let op = serde_json::from_str(&raw)
                            .map_err(|_| invalid("Invalid recovery record."))?;
                        masked.extend(self.reversed_revisions(branch, &entry, &op)?);
                    }
                    _ => {}
                }
            }
            entries.push(entry);
        }
        Ok(entries)
    }

    fn plan_recovery(
        &self,
        entries: &[Entry],
        base: i64,
        old: &Project,
        mode: &str,
        revision: Option<i64>,
    ) -> OvpResult<Plan> {
        let local = |n| n == base || entries.iter().any(|e| e.rev == n);
        if mode == "restore" {
            let n = revision
                .filter(|&n| local(n))
                .ok_or_else(|| invalid("Choose a revision on this cut."))?;
            return Ok(Plan::Restore(n));
        }
        let anchor = entries
            .iter()
            .find(|e| match mode {
                "latest" => e.agent() && e.active,
                _ => Some(e.rev) == revision && (e.agent() || (e.approved && e.run.is_some())),
            })
            .ok_or_else(|| OvpError::new(ErrorCode::NoUndo, "No matching edit on this cut."))?;
        if matches!(mode, "latest" | "revision") {
            if !anchor.active {
                return Err(no_undo());
            }
            return Ok(Plan::Reverse {
                subject: format!("{} at r{}", anchor.actor, anchor.rev),
                revisions: vec![anchor.rev],
            });
        }
        let run = anchor
            .run
            .as_deref()
            .ok_or_else(|| invalid("Choose a task in History."))?;
        let group: Vec<_> = entries
            .iter()
            .filter(|e| e.actor == anchor.actor && e.run == anchor.run)
            .collect();
        let subject = format!("{} · {run}", anchor.actor);
        match mode {
            "checkpoint" | "compare" => {
                // The anchor always belongs to its group. Never restore
                // before the fork, including in journals with nested cuts.
                let first = group.last().unwrap().parent;
                let start = self
                    .conn
                    .query_row(
                        "SELECT CAST(value AS INTEGER) FROM meta WHERE key=?1",
                        [format!("checkpoint:{run}")],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_err)?
                    .filter(|&n| n <= first && local(n))
                    .unwrap_or(first);
                if mode == "compare" {
                    Ok(Plan::Compare {
                        subject,
                        start,
                        end: group[0].rev,
                    })
                } else {
                    Ok(Plan::Restore(start))
                }
            }
            "run" | "audio" => {
                let mut revisions = vec![];
                for entry in group.iter().filter(|e| e.active) {
                    if mode != "audio" || self.mix_only(entry.rev, old)? {
                        revisions.push(entry.rev);
                    }
                }
                if revisions.is_empty() {
                    return Err(if mode == "audio" {
                        OvpError::new(
                            ErrorCode::NoUndo,
                            "No remaining mix-only edits in this task.",
                        )
                    } else {
                        no_undo()
                    });
                }
                Ok(Plan::Reverse { subject, revisions })
            }
            _ => Err(invalid("Choose a recovery action.")),
        }
    }

    pub fn review_recovery(
        &self,
        branch: &str,
        expected: i64,
        mode: &str,
        revision: Option<i64>,
        confirmation: Option<&str>,
        actor: &str,
    ) -> OvpResult<Value> {
        if actor != "human" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Only the editor can recover history.",
            ));
        }
        let review = Review::Editor {
            mode,
            revision,
            confirmation,
        };
        self.with_writer(|s| s.recovery_locked(branch, expected, review))
    }

    /// Agents can only ask about their own edits. Share the editor's planner
    /// but never return a confirmation or accept an apply flag.
    pub fn preview_agent_recovery(
        &self,
        branch: &str,
        expected: i64,
        run: &str,
        selection: RunSelection,
        actor: &str,
    ) -> OvpResult<Value> {
        let review = Review::Agent {
            actor,
            run,
            selection,
        };
        self.with_writer(|s| s.recovery_locked(branch, expected, review))
    }

    fn recovery_locked(&self, branch: &str, expected: i64, review: Review<'_>) -> OvpResult<Value> {
        let info = self.get_branch_row(branch)?;
        if info.status != "active" || info.head_revision != expected {
            return Err(OvpError::new(
                ErrorCode::StaleReview,
                "The cut changed or closed. Review History again.",
            )
            .with_current_revision(info.head_revision));
        }
        let entries = self.recovery_history(branch, None, expected)?;
        let (mode, revision, confirmation) = match review {
            Review::Editor {
                mode,
                revision,
                confirmation,
            } => (mode, revision, confirmation),
            Review::Agent {
                actor,
                run,
                selection,
            } => {
                let mut owned = entries.iter().filter(|e| e.run.as_deref() == Some(run));
                let (mode, anchor) = match selection {
                    RunSelection::All => ("run", None),
                    RunSelection::AudioMix => ("audio", None),
                    RunSelection::Revision(n) => ("revision", Some(n)),
                };
                let chosen = owned.clone().find(|e| anchor.is_none_or(|n| e.rev == n));
                let Some(entry) =
                    chosen.filter(|e| e.agent() && owned.all(|row| row.actor == actor))
                else {
                    return Err(OvpError::new(
                        ErrorCode::PermissionDenied,
                        "Only your own runs can be previewed.",
                    ));
                };
                (mode, Some(entry.rev), None)
            }
        };
        let old = self.shared_head(branch)?;
        let plan = self.plan_recovery(&entries, info.base_revision, &old, mode, revision)?;
        let (mut draft, title, note, ops) = match plan {
            Plan::Compare {
                subject,
                start,
                end,
            } => {
                if confirmation.is_some() {
                    return Err(invalid("Comparison is read-only."));
                }
                let from = self.snapshot(Some(start), branch)?;
                let to = self.snapshot(Some(end), branch)?;
                let (a, b) = ovp_domain::diff::project_delta_inputs(&from, &to)?;
                let details = describe(&json_patches(&a, &b));
                let summary = format!(
                    "{subject}\nIncludes everyone’s edits during this interval.\n\n{details}"
                );
                return Ok(json!({"title":format!("Compare r{start} → r{end}"),"summary":summary}));
            }
            Plan::Restore(n) => {
                let note=format!("Replace the entire cut at r{expected}. This rolls back everyone’s edits after r{n}.");
                let ops = json!([{"op":"history.restore","targetRevision":n}]);
                (
                    self.snapshot(Some(n), branch)?,
                    format!("Restore r{n}"),
                    note,
                    ops,
                )
            }
            Plan::Reverse { subject, revisions } => {
                let draft = self.invert_selection(branch, &entries, &revisions, &old)?;
                check_locks(&old, &draft)?;
                let title = match mode {
                    "run" => "Revert task",
                    "audio" => "Revert mix",
                    "revision" => "Undo revision",
                    _ => "Undo agent edit",
                };
                let count = revisions.len();
                let edits = if count == 1 { "edit" } else { "edits" };
                let note = format!(
                    "{subject}\nReverse {count} {edits} at r{expected}. Independent edits stay."
                );
                let ops = json!([{"op":"run.revert","revisions":revisions}]);
                (draft, title.to_owned(), note, ops)
            }
        };
        let (a, b) = ovp_domain::diff::project_delta_inputs(&old, &draft)?;
        let delta = json_patches(&a, &b);
        if delta.is_empty() {
            return Err(OvpError::new(
                ErrorCode::NoUndo,
                "No timeline changes to apply.",
            ));
        }
        draft.revision = expected;
        ovp_domain::validate::validate_change(&draft, &old)?;
        let (actor, status, transaction_id) = match review {
            Review::Agent { actor, run, .. } => (
                actor,
                ReceiptStatus::Valid,
                format!("revert_{run}_{expected}"),
            ),
            Review::Editor { .. } => {
                let token = digest_json(&json!([
                    self.project_id(),
                    branch,
                    expected,
                    mode,
                    revision,
                    ops,
                    digest_serialize(&*old)?,
                    digest_serialize(&draft)?
                ]))?;
                let Some(confirmation) = confirmation else {
                    let summary = format!("{note}\n\n{}", describe(&delta));
                    return Ok(json!({"title":title,"summary":summary,"confirmation":token}));
                };
                if token != confirmation {
                    return Err(OvpError::new(
                        ErrorCode::StaleReview,
                        "Recovery preview changed. Review again.",
                    ));
                }
                (
                    "human",
                    ReceiptStatus::Committed,
                    format!("recovery_{mode}_{}", self.next_rev()?),
                )
            }
        };
        draft.revision = self.next_rev()?;
        let rc = Receipt {
            actor: actor.into(),
            timestamp: now_utc_iso(),
            result_digest: digest_serialize(&draft)?,
            status,
            transaction_id,
            previous_revision: expected,
            revision: draft.revision,
            paths: delta.iter().take(128).map(|p| p.0.clone()).collect(),
            rebased_from: None,
            run_id: None,
            approved_by: None,
            path_count: Some(delta.len()),
            branch_id: Some(branch.into()),
        };
        if matches!(review, Review::Editor { .. }) {
            self.store_commit(&old, draft, &rc, "human", &ops, branch, None)?;
        }
        Ok(json!(rc))
    }

    fn invert_selection(
        &self,
        branch: &str,
        entries: &[Entry],
        selected: &[i64],
        head: &Project,
    ) -> OvpResult<Project> {
        let mut draft = head.clone();
        let mut later = vec![];
        let mut cursor = entries.iter().peekable();
        while let Some(e) = cursor.next() {
            if e.rev < *selected.last().unwrap() {
                break;
            }
            if selected.binary_search_by(|r| e.rev.cmp(r)).is_err() {
                if e.active && !matches!(e.op.as_str(), "history.restore" | "run.revert") {
                    later.push(HistoryStep {
                        rev: e.rev,
                        parent: e.parent,
                        agent_revision: Some(e.rev),
                    });
                }
                continue;
            }
            // Adjacent selected edits are one inverse, including long runs.
            let mut parent = e.parent;
            while let Some(next) =
                cursor.next_if(|next| selected.binary_search_by(|r| next.rev.cmp(r)).is_ok())
            {
                parent = next.parent;
            }
            let source = self.snapshot(Some(e.rev), branch)?;
            let original = self.snapshot(Some(parent), branch)?;
            draft = rebase::invert_step(self, branch, &later, &source, &original, &draft)?;
            draft.revision = head.revision;
        }
        Ok(draft)
    }
}

fn check_locks(old: &Project, draft: &Project) -> OvpResult<()> {
    for (sid, seq) in &old.sequences {
        let next = draft.sequences.get(sid);
        for (id, track) in seq.tracks.iter().filter(|(_, t)| t.locked) {
            let changed =
                next.is_none_or(|n| {
                    n.tracks.get(id) != Some(track)
                        || seq.clips.iter().chain(n.clips.iter()).any(|(cid, c)| {
                            c.track_id == *id && seq.clips.get(cid) != n.clips.get(cid)
                        })
                });
            if changed {
                return Err(OvpError::new(
                    ErrorCode::TrackLocked,
                    format!("Unlock track {id} before reverting."),
                ));
            }
        }
    }
    Ok(())
}

fn describe(delta: &[PatchEntry]) -> String {
    fn short(s: &str) -> String {
        if s.chars().count() > 64 {
            format!("{}…", s.chars().take(63).collect::<String>())
        } else {
            s.into()
        }
    }
    fn show(values: &[Value]) -> String {
        match values.first() {
            None => "absent".into(),
            Some(Value::Object(o)) => {
                let label = o
                    .get("name")
                    .or_else(|| o.get("type"))
                    .or_else(|| o.get("trackId"));
                let value = if let (Some(start), Some(length)) = (o.get("start"), o.get("length")) {
                    format!(
                        "{} at {start}, length {length}",
                        label.and_then(Value::as_str).unwrap_or("clip")
                    )
                } else {
                    label
                        .map(Value::to_string)
                        .unwrap_or_else(|| format!("{{{} fields}}", o.len()))
                };
                short(&value)
            }
            Some(v) => short(&v.to_string()),
        }
    }
    let mut lines = vec![match delta.len() {
        0 => "No changes".to_owned(),
        1 => "1 change".to_owned(),
        n => format!("{n} changes"),
    }];
    for PatchEntry(path, old, new) in delta.iter().take(10) {
        let path = path.strip_prefix("/sequences/").unwrap_or(path);
        lines.push(format!("{}   {} → {}", short(path), show(old), show(new)));
    }
    if delta.len() > 10 {
        lines.push(format!("… and {} more.", delta.len() - 10));
    }
    lines.join("\n")
}
