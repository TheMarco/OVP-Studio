//! Portable editorial history is data, never an imported database or a grant.
//! Export the graph as reversible deltas after relocating every reachable asset.
use super::*;
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableHistory {
    version: u32,
    root: Project,
    branches: Vec<BranchInfo>,
    changes: Vec<Change>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    rev: i64,
    parent: i64,
    branch: String,
    patches: Vec<PatchEntry>,
    digest: String,
    timestamp: String,
    step: Option<bool>,
}
fn invalid(message: impl ToString) -> OvpError {
    OvpError::new(ErrorCode::SchemaInvalid, message.to_string())
}
impl WorkspaceStore {
    pub fn export_history(
        &self,
        mut collect: impl FnMut(&Project) -> OvpResult<Project>,
    ) -> OvpResult<PortableHistory> {
        let root = collect(&self.initial)?;
        let branches = self.branches()?;
        let mut heads: BTreeMap<String, Project> = BTreeMap::new();
        let mut changes = Vec::new();
        // V1 carries only a linear undo/redo flag and strips authors. A selective
        // step that would pop a different edit must travel as its actual delta.
        let mut stacks = BTreeMap::<String, (Vec<i64>, Vec<i64>)>::new();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.rev,c.parent_rev,c.branch_id,c.receipt,h.redo,
                    CASE WHEN h.redo IS NOT NULL THEN json_extract(c.ops,'$[0].sourceRevision') END
             FROM commits c LEFT JOIN history_steps h ON h.rev=c.rev ORDER BY c.rev",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<bool>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            })
            .map_err(db_err)?;
        for row in rows {
            let (rev, parent, branch, r, step, source) = row.map_err(db_err)?;
            let (undo, redo) = stacks.entry(branch.clone()).or_default();
            let matches = |stack: &[i64]| {
                !stack.is_empty() && (source.is_none() || stack.last() == source.as_ref())
            };
            let step = match step {
                Some(false) if matches(undo) => {
                    undo.pop();
                    redo.push(rev);
                    step
                }
                Some(true) if matches(redo) => {
                    redo.pop();
                    undo.push(rev);
                    step
                }
                _ => {
                    undo.push(rev);
                    redo.clear();
                    None
                }
            };
            let rc: Receipt = parse_dto(&r)?;
            let old = match heads.remove(&branch) {
                Some(p) => p,
                None if parent == root.revision => root.clone(),
                None => collect(&self.snapshot(Some(parent), &branch)?)?,
            };
            if old.revision != parent {
                return Err(invalid("nonlinear branch history"));
            }
            let new = collect(&self.snapshot(Some(rev), &branch)?)?;
            let (a, b) = ovp_domain::diff::project_delta_inputs(&old, &new)?;
            changes.push(Change {
                rev,
                parent,
                branch: branch.clone(),
                patches: json_patches(&a, &b),
                digest: digest_serialize(&new)?,
                timestamp: rc.timestamp,
                step,
            });
            heads.insert(branch, new);
        }
        if branches != self.branches()? {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "history changed during export",
            ));
        }
        Ok(PortableHistory {
            version: 1,
            root,
            branches,
            changes,
        })
    }
}
impl PortableHistory {
    /// Restore only into a new local journal. A torn or invalid graph is never published.
    pub fn restore(
        &self,
        path: &Path,
        expected: &Project,
        verify: impl Fn(&Project) -> OvpResult<()>,
    ) -> OvpResult<()> {
        if self.version != 1
            || self.root.schema_version != ovp_format::V5_SCHEMA_VERSION
            || path.exists()
        {
            return Err(invalid("requires V5 editorial history and a fresh journal"));
        }
        if self
            .branches
            .iter()
            .any(|b| !matches!(b.status.as_str(), "active" | "merged" | "abandoned"))
        {
            return Err(invalid("invalid branch status"));
        }
        let parent = path
            .parent()
            .ok_or_else(|| invalid("missing journal parent"))?;
        fs::create_dir_all(parent).map_err(io_err)?;
        let tmp = tempfile::NamedTempFile::new_in(parent).map_err(io_err)?;
        verify(&self.root)?;
        let store = WorkspaceStore::open(tmp.path(), Some(&self.root))?;
        store.with_writer(|s| {
            let mut pending = self
                .branches
                .iter()
                .filter(|b| b.branch_id != "main")
                .collect::<Vec<_>>();
            let mut seen = BTreeSet::from(["main".to_string()]);
            if self.branches.len() != pending.len() + 1 {
                return Err(invalid("missing or duplicate main branch"));
            }
            let mut last = self.root.revision;
            for change in self.changes.iter().map(Some).chain(std::iter::once(None)) {
                // A child may fork between any two commits, including off another new branch.
                loop {
                    let Some(i) = pending.iter().position(|b| {
                        b.base_revision == last
                            && b.parent_branch.as_ref().is_some_and(|p| seen.contains(p))
                    }) else {
                        break;
                    };
                    let b = pending.remove(i);
                    let from = b.parent_branch.as_deref().unwrap();
                    if !ovp_format::is_valid_id(&b.branch_id)
                        || !seen.insert(b.branch_id.clone())
                        || s.get_branch_row(from)?.head_revision != last
                    {
                        return Err(invalid("invalid branch ancestry"));
                    }
                    s.conn
                        .execute(
                            "INSERT INTO branches VALUES(?1,?2,?2,?3,'human',NULL,'active')",
                            params![b.branch_id, last, from],
                        )
                        .map_err(db_err)?;
                }
                let Some(c) = change else { break };
                let old = s.snapshot(None, &c.branch)?;
                if c.rev <= last || c.parent != old.revision {
                    return Err(invalid("invalid history order"));
                }
                let mut doc = serde_json::to_value(&old).map_err(invalid)?;
                for PatchEntry(key, before, after) in &c.patches {
                    if after.len() > 1 || before.len() > 1 || !key.starts_with('/') {
                        return Err(invalid("malformed history patch"));
                    }
                    write_pointer(&mut doc, key, after)?;
                }
                let Some(obj) = doc.as_object_mut() else {
                    return Err(invalid("malformed project"));
                };
                obj.insert("revision".into(), Value::from(c.rev));
                let new: Project = serde_json::from_value(doc).map_err(invalid)?;
                let (a, b) = ovp_domain::diff::project_delta_inputs(&old, &new)?;
                if new.project_id != self.root.project_id
                    || new.schema_version != self.root.schema_version
                    || digest_serialize(&new)? != c.digest
                    || json_patches(&a, &b) != c.patches
                {
                    return Err(invalid("history patch or digest mismatch"));
                }
                ovp_domain::validate::validate_snapshot(&new)?;
                verify(&new)?;
                let rc = Receipt {
                    actor: "imported".into(),
                    timestamp: c.timestamp.clone(),
                    result_digest: c.digest.clone(),
                    status: ReceiptStatus::Committed,
                    transaction_id: format!("import_{}", c.rev),
                    previous_revision: c.parent,
                    revision: c.rev,
                    paths: c.patches.iter().take(128).map(|p| p.0.clone()).collect(),
                    rebased_from: None,
                    run_id: None,
                    approved_by: None,
                    path_count: Some(c.patches.len()),
                    branch_id: Some(c.branch.clone()),
                };
                // No executable requests or prior authorization are imported.
                s.store_commit(
                    &old,
                    new,
                    &rc,
                    "imported",
                    &serde_json::json!([{"op":"history.import","revision":c.rev}]),
                    &c.branch,
                    None,
                )?;
                if let Some(redo) = c.step {
                    s.conn
                        .execute(
                            "INSERT INTO history_steps VALUES(?1,?2)",
                            params![c.rev, redo],
                        )
                        .map_err(db_err)?;
                }
                last = c.rev;
            }
            if !pending.is_empty() {
                return Err(invalid("unreachable branch"));
            }
            for b in &self.branches {
                if b.project_id != self.root.project_id
                    || s.get_branch_row(&b.branch_id)?.head_revision != b.head_revision
                    || (b.branch_id == "main"
                        && (b.status != "active"
                            || b.parent_branch.is_some()
                            || b.base_revision != self.root.revision))
                {
                    return Err(invalid("incorrect branch head"));
                }
                s.conn
                    .execute(
                        "UPDATE branches SET status=?1 WHERE branch_id=?2",
                        params![b.status, b.branch_id],
                    )
                    .map_err(db_err)?;
            }
            if s.snapshot(None, "main")? != *expected {
                return Err(invalid("history does not match project.json"));
            }
            // The on-disk file is the exported head, which may be many edits
            // ahead of the journal root. Bind only the snapshot verified above.
            s.conn
                .execute(
                    "INSERT OR REPLACE INTO meta VALUES('last_materialized_digest',?1)",
                    [digest_serialize(expected)?],
                )
                .map_err(db_err)?;
            Ok(())
        })?;
        store
            .conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;")
            .map_err(db_err)?;
        drop(store);
        tmp.as_file().sync_all().map_err(io_err)?;
        tmp.persist_noclobber(path).map_err(|e| io_err(e.error))?;
        Ok(())
    }
}
