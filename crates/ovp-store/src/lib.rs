//! Single-writer local SQLite WAL journal (branch-ready, scoped proposals,
//! namespaced notes, idempotent requests, smart/semantic run_revert, atomic snapshot flush).

mod external;
mod merge;
mod rebase;
mod recovery;
mod run_selection;
pub use rebase::EditGuards;
use rebase::Policy;
pub use run_selection::RunSelection;
pub mod portable_history;
#[cfg(test)]
fn crash_at(point: &str) {
    if std::env::var("OVP_STORE_TEST_CRASH").as_deref() == Ok(point) {
        // Exit without unwinding or running the connection's destructor.
        std::process::exit(75);
    }
}
use chrono::{Duration, Utc};
use ovp_domain::{
    json_equal, json_patches, read_pointer, write_pointer, PatchEntry, ProjectReducer,
};
use ovp_format::{
    canonical_json, canonical_serialize, digest_json, digest_serialize, now_utc_iso, parse_dto,
    parse_strict_json, sha256_hex, BranchInfo, ErrorCode, Operation, OvpError, OvpResult, Project,
    Proposal, ProposalStatus, Receipt, ReceiptStatus, ReviewResult, Transaction,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

const SCHEMA_SQL: &str = r#"
PRAGMA foreign_keys=ON;
PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
CREATE TABLE IF NOT EXISTS root(id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS external_edits(digest TEXT PRIMARY KEY, body BLOB NOT NULL, base_rev INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS pairing_ids(id TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS pairing_challenges(id TEXT PRIMARY KEY, digest TEXT NOT NULL, expires INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS pairing_labels(id TEXT PRIMARY KEY, label TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS merge_sources(proposal TEXT PRIMARY KEY, branch TEXT NOT NULL, head INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS branches(
    branch_id TEXT PRIMARY KEY,
    head_rev INTEGER NOT NULL,
    base_rev INTEGER NOT NULL,
    parent_branch TEXT,
    author TEXT NOT NULL,
    run_id TEXT,
    status TEXT NOT NULL CHECK(status IN ('active','merged','abandoned'))
);
CREATE TABLE IF NOT EXISTS commits(
    rev INTEGER PRIMARY KEY,
    branch_id TEXT NOT NULL,
    parent_rev INTEGER,
    actor TEXT NOT NULL,
    run_id TEXT,
    tx_id TEXT NOT NULL,
    patches TEXT NOT NULL,
    ops TEXT NOT NULL,
    receipt TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS history_steps(rev INTEGER PRIMARY KEY, redo INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS checkpoint_budget(branch TEXT PRIMARY KEY, commits INTEGER, bytes INTEGER);
CREATE TABLE IF NOT EXISTS checkpoints(
    rev INTEGER PRIMARY KEY,
    branch_id TEXT NOT NULL,
    body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS requests(
    actor TEXT NOT NULL,
    branch TEXT NOT NULL,
    tx TEXT NOT NULL,
    request TEXT NOT NULL,
    response TEXT NOT NULL,
    PRIMARY KEY(actor,branch,tx)
);
CREATE TABLE IF NOT EXISTS proposals(
    project_id TEXT NOT NULL,
    branch_id TEXT NOT NULL,
    id TEXT NOT NULL,
    author TEXT NOT NULL,
    run_id TEXT NOT NULL,
    request TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','accepted','rejected')),
    reviewer TEXT,
    reason TEXT,
    receipt TEXT,
    review_digest TEXT,
    PRIMARY KEY(project_id,branch_id,id)
);
CREATE TABLE IF NOT EXISTS notes(
    namespace TEXT NOT NULL,
    id TEXT NOT NULL,
    actor TEXT NOT NULL,
    rev INTEGER NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY(namespace,id)
);
CREATE TABLE IF NOT EXISTS claims(
    id TEXT PRIMARY KEY,
    actor TEXT NOT NULL,
    rev INTEGER NOT NULL,
    seq TEXT NOT NULL,
    start_frame INTEGER NOT NULL,
    end_frame INTEGER NOT NULL,
    expires_utc INTEGER NOT NULL
);
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteRecord {
    pub project_id: String,
    pub branch_id: String,
    pub namespace: String,
    pub note_id: String,
    pub revision: i64,
    pub actor: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimRecord {
    pub claim_id: String,
    pub owner: String,
    pub project_id: String,
    pub branch_id: String,
    pub revision: i64,
    pub sequence_id: String,
    pub start_frame: i64,
    pub end_frame: i64,
    pub expires_utc: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchCompare {
    pub project_id: String,
    pub branch_id: String,
    pub target_branch_id: String,
    pub base_revision: i64,
    pub branch_head_revision: i64,
    pub target_head_revision: i64,
    pub path_count: usize,
    pub changes: Vec<DiffEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffEntry {
    pub path: String,
    pub before: Vec<Value>,
    pub after: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BranchMergeMode {
    Squash,
    CherryPick(Vec<i64>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchMergeStaged {
    pub proposal: Proposal,
    pub source_branch: String,
    pub target_branch: String,
    pub commit_revisions: Vec<i64>,
    pub operation_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalSyncState {
    InSync,
    NoFileOnDisk,
    MaterializationPending,
    ExternalDivergence {
        disk_digest: String,
        expected_digest: String,
    },
}

#[derive(Clone, Copy)]
struct HistoryStep {
    rev: i64,
    parent: i64,
    // Redo writes a new revision. Keep the original agent operation for
    // dependency checks only while the edit is on the active Undo stack.
    agent_revision: Option<i64>,
}
struct HistoryTarget {
    selected: HistoryStep,
    fallback: Option<HistoryStep>,
    later_agents: Vec<HistoryStep>,
}

struct CommitRow {
    _rev: i64,
    _branch_id: String,
    parent_rev: Option<i64>,
    _actor: String,
    run_id: Option<String>,
    patches: String,
}

struct ProposalRow {
    id: String,
    author: String,
    run_id: String,
    request: String,
    state: String,
    reviewer: Option<String>,
    reason: Option<String>,
    receipt: Option<String>,
    review_digest: Option<String>,
}

fn db_err(e: rusqlite::Error) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, format!("sqlite error: {e}"))
}

fn io_err(e: std::io::Error) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, format!("io error: {e}"))
}

fn is_order_path(path: &str) -> bool {
    path.ends_with("/effectOrder") || path.ends_with("/trackOrder")
}

fn after_images_equal(current: &[Value], after: &[Value]) -> bool {
    current.len() == after.len()
        && current
            .iter()
            .zip(after.iter())
            .all(|(a, b)| json_equal(a, b))
}

fn merge_tx_id(proposal_id: &str) -> String {
    let base = format!("merge_{proposal_id}");
    if base.len() <= 80 {
        return base;
    }
    let hash = sha256_hex(proposal_id.as_bytes());
    format!("merge_{hash}")
}

fn invert_order_array(current: &[Value], before: &[Value], after: &[Value]) -> Option<Vec<Value>> {
    let added: Vec<&Value> = after.iter().filter(|x| !before.contains(x)).collect();
    let removed: Vec<&Value> = before.iter().filter(|x| !after.contains(x)).collect();
    if !removed.is_empty() || added.is_empty() {
        return None;
    }
    let kept_in_after: Vec<&Value> = after.iter().filter(|x| before.contains(x)).collect();
    let before_refs: Vec<&Value> = before.iter().collect();
    if kept_in_after != before_refs {
        return None;
    }
    if !added.iter().all(|x| current.contains(x)) {
        return None;
    }
    Some(
        current
            .iter()
            .filter(|x| !added.contains(x))
            .cloned()
            .collect(),
    )
}

// One committed snapshot per connection. SQLite's data_version changes after
// another writer commits. total_changes also covers local repair operations.
struct CachedHead {
    version: i64,
    changes: u64,
    project: Arc<Project>,
    digest: String,
}

pub struct WorkspaceStore {
    conn: Connection,
    initial: Project,
    initial_shared: std::cell::OnceCell<Arc<Project>>,
    head_cache: RefCell<Option<CachedHead>>,
    pending_head: RefCell<Option<(Project, String)>>,
    write_pairing: Option<(String, chrono::DateTime<Utc>)>,
}

impl WorkspaceStore {
    /// Old versions could leave an empty database after a failed first open.
    /// Corrupt or unreadable journals must never be treated as a fresh project.
    pub fn initialized(path: &Path) -> OvpResult<bool> {
        if !path.try_exists().map_err(io_err)? {
            return Ok(false);
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_err)?;
        let schema: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='root')",
                [],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if !schema {
            return Ok(false);
        }
        db.query_row("SELECT EXISTS(SELECT 1 FROM root WHERE id=1)", [], |r| {
            r.get(0)
        })
        .map_err(db_err)
    }

    /// A pre-file-ID Windows journal may only follow the exact document it
    /// last published (or its initial snapshot if never saved). Read only:
    /// an unrelated directory must not inherit local approvals by path.
    pub fn matches_legacy_document(path: &Path, project: &Project) -> OvpResult<bool> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_err)?;
        let last: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key='last_materialized_digest'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let digest = digest_serialize(project)?;
        if let Some(expected) = last {
            return Ok(digest == expected);
        }
        let body: String = conn
            .query_row("SELECT body FROM root WHERE id=1", [], |r| r.get(0))
            .map_err(db_err)?;
        Ok(digest == digest_serialize(&parse_dto::<Project>(&body)?)?)
    }

    pub fn journal_path(&self) -> Option<std::path::PathBuf> {
        self.conn.path().filter(|s| !s.is_empty()).map(Into::into)
    }

    pub fn open(db_path: impl AsRef<Path>, initial: Option<&Project>) -> OvpResult<Self> {
        if let Some(proj) = initial {
            if ovp_domain::validate::missing_features(proj).is_empty() {
                ovp_domain::validate::validate_snapshot(proj)?;
            } else {
                // Inspection validates all known structure, preserving unknown
                // feature declarations verbatim in the immutable snapshot.
                let mut known = proj.clone();
                let missing = ovp_domain::validate::missing_features(proj);
                known.required_features.retain(|f| !missing.contains(f));
                ovp_domain::validate::validate_snapshot(&known)?;
            }
        } else if !db_path.as_ref().try_exists().map_err(io_err)? {
            return Err(OvpError::new(
                ErrorCode::NotFound,
                "Open a project folder containing project.json",
            ));
        }
        if let Some(parent) = db_path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(io_err)?;
            }
        }
        let mut conn = Connection::open(db_path).map_err(db_err)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(db_err)?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(db_err)?;
        if !(0..=1).contains(&version) {
            return Err(OvpError::new(
                ErrorCode::UnsupportedFeature,
                "This journal needs a newer version of OVP Studio",
            ));
        }
        conn.execute_batch(SCHEMA_SQL).map_err(db_err)?;
        if version == 0 {
            conn.pragma_update(None, "user_version", 1)
                .map_err(db_err)?;
        }

        if let Some(proj) = initial {
            let body = canonical_serialize(proj)?;
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(db_err)?;
            let inserted = tx
                .execute("INSERT OR IGNORE INTO root VALUES(1, ?1)", params![body])
                .map_err(db_err)?;
            if inserted != 0 {
                let occupied: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM branches) OR EXISTS(SELECT 1 FROM commits) OR EXISTS(SELECT 1 FROM pairing_ids) OR EXISTS(SELECT 1 FROM proposals)",
                    [], |r| r.get(0)).map_err(db_err)?;
                if occupied {
                    return Err(OvpError::new(
                        ErrorCode::Scope,
                        "Journal has history without a root. Restore its backup.",
                    ));
                }
                tx.execute(
                    "INSERT INTO branches VALUES('main', ?1, ?1, NULL, 'system', NULL, 'active')",
                    params![proj.revision],
                )
                .map_err(db_err)?;
            }
            tx.commit().map_err(db_err)?;
        }

        let stored_root: Option<String> = conn
            .query_row("SELECT body FROM root WHERE id=1", [], |r| r.get(0))
            .optional()
            .map_err(db_err)?;
        let root_str = stored_root
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "journal has no root snapshot"))?;
        let stored_proj: Project = parse_dto(&root_str)?;
        if let Some(proj) = initial {
            if digest_serialize(proj)? != digest_serialize(&stored_proj)? {
                return Err(OvpError::new(
                    ErrorCode::Scope,
                    "initial snapshot digest mismatch",
                ));
            }
        }
        Ok(Self {
            conn,
            initial: stored_proj,
            initial_shared: Default::default(),
            head_cache: RefCell::new(None),
            pending_head: RefCell::new(None),
            write_pairing: None,
        })
    }

    pub fn protect_main(&self) -> OvpResult<()> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO meta(key,value) VALUES('editor_review','1')",
                [],
            )
            .map_err(db_err)?;
        Ok(())
    }

    pub fn main_protected(&self) -> OvpResult<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM meta WHERE key='editor_review')",
                [],
                |r| r.get(0),
            )
            .map_err(db_err)
    }

    /// Display data only. The ID and the credential in the OS vault still
    /// have to match independently before a client can use a grant.
    pub fn register_pairing(
        &self,
        id: &str,
        label: &serde_json::Value,
        challenge: Option<(&str, i64)>,
    ) -> OvpResult<()> {
        let mut public = serde_json::Map::new();
        for key in [
            "actor",
            "desktopClient",
            "access",
            "projectId",
            "allowedBranches",
            "capabilities",
            "expiresAt",
            "revoked",
        ] {
            if let Some(value) = label.get(key) {
                public.insert(key.to_owned(), value.clone());
            }
        }
        let body = serde_json::Value::Object(public).to_string();
        self.with_writer(|store| {
            store
                .conn
                .execute(
                    "INSERT INTO pairing_labels VALUES(?1,?2)",
                    params![id, body],
                )
                .map_err(db_err)?;
            if let Some((digest, expires)) = challenge {
                store
                    .conn
                    .execute(
                        "INSERT INTO pairing_challenges VALUES(?1,?2,?3)",
                        params![id, digest, expires],
                    )
                    .map_err(db_err)?;
            } else {
                store.set_pairing(id, true)?;
            }
            Ok(())
        })
    }

    pub fn pairing_labels(&self) -> OvpResult<Vec<(String, bool, Option<String>)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.id, p.pending, l.label FROM (
                SELECT id, 0 AS pending FROM pairing_ids
                UNION ALL SELECT id, 1 FROM pairing_challenges WHERE expires > ?1
             ) p LEFT JOIN pairing_labels l ON l.id = p.id ORDER BY p.pending, p.id",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([Utc::now().timestamp()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(db_err)?;
        rows.collect::<Result<_, _>>().map_err(db_err)
    }

    pub fn confirm_pairing(&self, id: &str, digest: &str, now: i64) -> OvpResult<()> {
        self.with_writer(|store| {
            let n = store
                .conn
                .execute(
                    "DELETE FROM pairing_challenges WHERE id=?1 AND digest=?2 AND expires>?3",
                    params![id, digest, now],
                )
                .map_err(db_err)?;
            if n != 1 {
                return Err(OvpError::new(
                    ErrorCode::PermissionDenied,
                    "Incorrect, expired or already used challenge",
                ));
            }
            store.set_pairing(id, true)?;
            Ok(())
        })
    }

    pub fn expired_challenges(&self, now: i64) -> OvpResult<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM pairing_challenges WHERE expires<=?1")
            .map_err(db_err)?;
        let rows = stmt.query_map([now], |r| r.get(0)).map_err(db_err)?;
        rows.collect::<Result<_, _>>().map_err(db_err)
    }

    pub fn pending_pairings(&self) -> OvpResult<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM pairing_challenges ORDER BY id")
            .map_err(db_err)?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(db_err)?;
        rows.collect::<Result<_, _>>().map_err(db_err)
    }

    pub fn revoke_pairing(&self, id: &str) -> OvpResult<bool> {
        self.with_writer(|store| {
            store
                .conn
                .execute("DELETE FROM pairing_labels WHERE id=?1", [id])
                .map_err(db_err)?;
            let pending = store
                .conn
                .execute("DELETE FROM pairing_challenges WHERE id=?1", params![id])
                .map_err(db_err)?;
            Ok(store.set_pairing(id, false)? || pending != 0)
        })
    }

    // The session checks a grant before preparing a write. Another open
    // instance of this project can still disconnect the agent while this
    // connection waits for SQLite. Bind the check to each actual transaction.
    pub fn paired_write<T>(
        &mut self,
        id: String,
        expires: chrono::DateTime<Utc>,
        save: impl FnOnce(&Self) -> OvpResult<T>,
    ) -> OvpResult<T> {
        struct Reset<'a>(&'a mut WorkspaceStore);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.write_pairing = None;
            }
        }
        self.write_pairing = Some((id, expires));
        let guard = Reset(self);
        save(guard.0)
    }

    pub fn require_pairing(&self, id: &str) -> OvpResult<()> {
        let active: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pairing_ids WHERE id=?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if active {
            Ok(())
        } else {
            Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "The editor disconnected this agent.",
            ))
        }
    }

    pub fn pairings(&self) -> OvpResult<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM pairing_ids ORDER BY id")
            .map_err(db_err)?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(db_err)?;
        rows.collect::<Result<_, _>>().map_err(db_err)
    }

    pub fn set_pairing(&self, id: &str, active: bool) -> OvpResult<bool> {
        let sql = if active {
            "INSERT OR IGNORE INTO pairing_ids VALUES(?1)"
        } else {
            "DELETE FROM pairing_ids WHERE id=?1"
        };
        Ok(self.conn.execute(sql, params![id]).map_err(db_err)? != 0)
    }

    pub fn project_id(&self) -> &str {
        &self.initial.project_id
    }

    pub fn schema_version(&self) -> &str {
        &self.initial.schema_version
    }

    fn data_version(&self) -> OvpResult<i64> {
        self.conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .map_err(db_err)
    }

    fn with_writer<T, F: FnOnce(&WorkspaceStore) -> OvpResult<T>>(&self, f: F) -> OvpResult<T> {
        // Roll back on a failed COMMIT or unwinding as well as on an edit error.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(db_err)?;
        if let Some((id, expires)) = &self.write_pairing {
            if *expires <= Utc::now() {
                return Err(OvpError::new(
                    ErrorCode::PermissionDenied,
                    "Agent access expired.",
                ));
            }
            self.require_pairing(id)?;
        }
        // Read this cookie while the immediate transaction excludes other writers.
        let version = self.data_version()?;
        let changes = self.conn.total_changes();
        self.pending_head.take();
        let value = f(self)?;
        #[cfg(test)]
        crash_at("before_commit");
        tx.commit().map_err(db_err)?;
        #[cfg(test)]
        crash_at("after_commit");
        let mut cache = self.head_cache.borrow_mut();
        if let Some((project, digest)) = self.pending_head.take() {
            *cache = Some(CachedHead {
                version,
                changes: self.conn.total_changes(),
                project: Arc::new(project),
                digest,
            });
        } else if let Some(head) = cache.as_mut() {
            // Metadata-only writes, such as recording the atomic portable save.
            if head.version == version && head.changes == changes {
                head.changes = self.conn.total_changes();
            }
        }
        Ok(value)
    }

    fn get_branch_row(&self, branch_id: &str) -> OvpResult<BranchInfo> {
        self.conn
            .query_row(
                "SELECT branch_id, head_rev, base_rev, parent_branch, author, run_id, status FROM branches WHERE branch_id=?1",
                params![branch_id],
                |r| {
                    Ok(BranchInfo {
                        project_id: self.initial.project_id.clone(),
                        branch_id: r.get(0)?,
                        head_revision: r.get(1)?,
                        base_revision: r.get(2)?,
                        parent_branch: r.get(3)?,
                        author: r.get(4)?,
                        run_id: r.get(5)?,
                        status: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("branch {branch_id} not found")))
    }

    pub fn branches(&self) -> OvpResult<Vec<BranchInfo>> {
        let mut stmt = self
            .conn
            .prepare("SELECT branch_id, head_rev, base_rev, parent_branch, author, run_id, status FROM branches ORDER BY branch_id")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(BranchInfo {
                    project_id: self.initial.project_id.clone(),
                    branch_id: r.get(0)?,
                    head_revision: r.get(1)?,
                    base_revision: r.get(2)?,
                    parent_branch: r.get(3)?,
                    author: r.get(4)?,
                    run_id: r.get(5)?,
                    status: r.get(6)?,
                })
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(db_err)?);
        }
        Ok(out)
    }

    fn next_rev(&self) -> OvpResult<i64> {
        let max_rev: Option<i64> = self
            .conn
            .query_row("SELECT MAX(rev) FROM commits", [], |r| r.get(0))
            .map_err(db_err)?;
        Ok(max_rev.map_or(self.initial.revision, |m| m.max(self.initial.revision)) + 1)
    }

    fn chain_to(&self, head_rev: i64) -> OvpResult<Vec<CommitRow>> {
        let mut chain = Vec::new();
        let mut cur = head_rev;
        while cur != self.initial.revision {
            let row = self
                .conn
                .query_row(
                    "SELECT rev, branch_id, parent_rev, actor, run_id, patches FROM commits WHERE rev=?1",
                    params![cur],
                    |r| {
                        Ok(CommitRow {
                            _rev: r.get(0)?,
                            _branch_id: r.get(1)?,
                            parent_rev: r.get(2)?,
                            _actor: r.get(3)?,
                            run_id: r.get(4)?,
                            patches: r.get(5)?,
                        })
                    },
                )
                .optional()
                .map_err(db_err)?
                .ok_or_else(|| OvpError::new(ErrorCode::RevisionConflict, format!("missing commit {cur}")))?;
            let previous = row.parent_rev.unwrap_or(self.initial.revision);
            if previous >= cur {
                return Err(OvpError::new(
                    ErrorCode::IoFailure,
                    "invalid history ancestry",
                ));
            }
            cur = previous;
            chain.push(row);
        }
        chain.reverse();
        Ok(chain)
    }

    fn parent_of(&self, rev: i64) -> OvpResult<Option<i64>> {
        if rev == self.initial.revision {
            return Ok(None);
        }
        let parent: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT parent_rev FROM commits WHERE rev=?1",
                params![rev],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        match parent {
            Some(p) if p.unwrap_or(self.initial.revision) >= rev => Err(OvpError::new(
                ErrorCode::IoFailure,
                "invalid history ancestry",
            )),
            Some(p) => Ok(p.or(Some(self.initial.revision))),
            None => Err(OvpError::new(
                ErrorCode::RevisionConflict,
                format!("missing commit {rev}"),
            )),
        }
    }

    fn verified_checkpoint_value(&self, rev: i64) -> Option<Value> {
        let body: Option<String> = self
            .conn
            .query_row(
                "SELECT body FROM checkpoints WHERE rev=?1",
                params![rev],
                |r| r.get(0),
            )
            .optional()
            .ok()?;
        let body = body?;
        let val: Value = serde_json::from_str(&body).ok()?;
        let receipt_raw: Option<String> = self
            .conn
            .query_row(
                "SELECT receipt FROM commits WHERE rev=?1",
                params![rev],
                |r| r.get(0),
            )
            .optional()
            .ok()??;
        let rc: Receipt = parse_dto(&receipt_raw?).ok()?;
        if digest_json(&val).ok()? == rc.result_digest {
            Some(val)
        } else {
            None
        }
    }

    /// Share immutable heads with preview consumers. A foreign SQLite writer
    /// invalidates this cache even when a workspace remains open.
    pub fn shared_head(&self, branch: &str) -> OvpResult<Arc<Project>> {
        let target = self.get_branch_row(branch)?.head_revision;
        if target == self.initial.revision {
            return Ok(self
                .initial_shared
                .get_or_init(|| Arc::new(self.initial.clone()))
                .clone());
        }
        if let Some(head) = self.head_cache.borrow().as_ref() {
            if head.project.revision == target
                && head.version == self.data_version()?
                && head.changes == self.conn.total_changes()
            {
                return Ok(head.project.clone());
            }
        }
        let snapshot = self.snapshot(None, branch)?;
        if let Some(head) = self.head_cache.borrow().as_ref() {
            if head.project.revision == snapshot.revision {
                return Ok(head.project.clone());
            }
        }
        Ok(Arc::new(snapshot))
    }

    pub fn storage_required(&self, size: i64) -> OvpResult<bool> {
        let threshold: Option<i64> = self
            .conn
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key='history_next_prompt'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        Ok(size >= threshold.unwrap_or(2_i64 << 30))
    }

    /// Preserve the live lineage, including all receipts and undo paths.
    /// An archive is an independent SQLite snapshot, never a portable project.
    pub fn choose_storage(&self, archive: bool) -> OvpResult<Option<String>> {
        let mut archived = None;
        if archive {
            let path = self.conn.path().filter(|p| !p.is_empty()).ok_or_else(|| {
                OvpError::new(ErrorCode::IoFailure, "History has no archive directory")
            })?;
            let name = format!(
                "{path}.{}.archive.sqlite",
                chrono::Utc::now().timestamp_micros()
            );
            self.conn
                .execute("VACUUM INTO ?1", [&name])
                .map_err(db_err)?;
            let db = rusqlite::Connection::open_with_flags(
                &name,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(db_err)?;
            let integrity: String = db
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .map_err(db_err)?;
            if integrity != "ok" {
                return Err(OvpError::new(
                    ErrorCode::IoFailure,
                    "History archive verification failed",
                ));
            }
            // Preserve the most recent replay anchor on every branch.
            // Older checkpoint pages are reusable. A live VACUUM would
            // rewrite the entire database while preventing other writers.
            self.conn
                .execute_batch(
                    "DELETE FROM checkpoints WHERE rev NOT IN
                (SELECT MAX(rev) FROM checkpoints GROUP BY branch_id);
                PRAGMA wal_checkpoint(PASSIVE);",
                )
                .map_err(db_err)?;
            archived = Some(name);
        }
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta(key,value) VALUES('history_storage',?1)",
                [if archive { "archive" } else { "keep" }],
            )
            .map_err(db_err)?;
        let next = self
            .journal_bytes()?
            .max(2_i64 << 30)
            .saturating_add(2_i64 << 30);
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta VALUES('history_next_prompt',?1)",
                [next.to_string()],
            )
            .map_err(db_err)?;
        Ok(archived)
    }

    pub fn journal_bytes(&self) -> OvpResult<i64> {
        self.conn
            .query_row(
                "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
                [],
                |r| r.get(0),
            )
            .map_err(db_err)
    }

    /// Gather original inputs across every branch and undo point. A normal
    /// import has the entire asset in its add patch. Only reconstruct snapshots
    /// for partial relinks, whole-bin replacements and changes involving LUTs.
    pub fn retained_inputs(&self) -> OvpResult<BTreeSet<(String, Option<String>)>> {
        let mut inputs = BTreeSet::new();
        let collect = |out: &mut BTreeSet<_>, p: &Project| {
            out.extend(
                ovp_format::media_path::project_inputs(p)
                    .map(|(uri, hash)| (uri.to_owned(), hash.map(str::to_owned))),
            );
        };
        collect(&mut inputs, &self.initial);
        // Commit patches are canonical JSON with RFC 6901 paths. Ordinary
        // trims, moves and other timeline-only edits need no JSON decoding.
        let mut stmt = self
            .conn
            .prepare(
                "SELECT rev,branch_id,patches FROM commits
             WHERE instr(patches, '/assets') OR instr(patches, 'lutPath')",
            )
            .map_err(db_err)?;
        let mut rows = stmt.query([]).map_err(db_err)?;
        while let Some(row) = rows.next().map_err(db_err)? {
            let raw: String = row.get(2).map_err(db_err)?;
            let mut need_snapshot = raw.contains("lutPath");
            for PatchEntry(path, _, after) in parse_dto::<Vec<PatchEntry>>(&raw)? {
                let Some(value) = after.first() else { continue };
                if path == "/assets" {
                    need_snapshot = true;
                } else if let Some(tail) = path.strip_prefix("/assets/") {
                    if !tail.contains('/') {
                        if let (Some(uri), Some(hash)) =
                            (value["uri"].as_str(), value["sha256"].as_str())
                        {
                            inputs.insert((uri.to_owned(), Some(hash.to_owned())));
                        } else {
                            need_snapshot = true;
                        }
                    } else if tail.ends_with("/uri") || tail.ends_with("/sha256") {
                        need_snapshot = true;
                    }
                }
            }
            if need_snapshot {
                let revision = row.get(0).map_err(db_err)?;
                let branch: String = row.get(1).map_err(db_err)?;
                collect(&mut inputs, &self.snapshot(Some(revision), &branch)?);
            }
        }
        Ok(inputs)
    }

    pub fn snapshot(&self, rev: Option<i64>, branch: &str) -> OvpResult<Project> {
        let br = self.get_branch_row(branch)?;
        let head = br.head_revision;
        let target = rev.unwrap_or(head);
        if target == self.initial.revision {
            return Ok(self.initial.clone());
        }
        if let Some(wanted) = rev {
            if wanted != head {
                let mut cur = head;
                let mut found = false;
                while cur != self.initial.revision {
                    if cur == wanted {
                        found = true;
                        break;
                    }
                    cur = self.parent_of(cur)?.unwrap_or(self.initial.revision);
                }
                if !found {
                    return Err(OvpError::new(
                        ErrorCode::RevisionConflict,
                        format!("revision {wanted} not in branch {branch}"),
                    ));
                }
            } else if head != self.initial.revision {
                // Ensure head commit exists.
                self.parent_of(head)?;
            }
        }
        let version = self.data_version()?;
        if let Some(cached) = self.head_cache.borrow().as_ref() {
            if cached.project.revision == target
                && cached.version == version
                && cached.changes == self.conn.total_changes()
            {
                return Ok((*cached.project).clone());
            }
        }
        // Walk only the suffix. Checkpoint membership is an indexed point query,
        // including when unrelated branches have much longer histories.
        let mut suffix_desc = Vec::new();
        let mut cur = target;
        let (mut val, mut current_rev) = loop {
            if cur == self.initial.revision {
                break (serde_json::to_value(&self.initial).unwrap(), cur);
            }
            if let Some(base) = self.verified_checkpoint_value(cur) {
                break (base, cur);
            }
            suffix_desc.push(cur);
            let parent = self.parent_of(cur)?.unwrap_or(self.initial.revision);
            if parent >= cur {
                return Err(OvpError::new(
                    ErrorCode::IoFailure,
                    "invalid commit ancestry",
                ));
            }
            cur = parent;
        };
        suffix_desc.reverse();
        for wanted_rev in suffix_desc {
            let row = self
                .conn
                .query_row(
                    "SELECT rev, patches, receipt FROM commits WHERE rev=?1",
                    params![wanted_rev],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(db_err)?
                .ok_or_else(|| {
                    OvpError::new(
                        ErrorCode::RevisionConflict,
                        format!("missing commit {wanted_rev}"),
                    )
                })?;
            let patch_list: Vec<PatchEntry> = serde_json::from_str(&row.1).map_err(|e| {
                OvpError::new(ErrorCode::IoFailure, format!("corrupt patches: {e}"))
            })?;
            for PatchEntry(k, _, after) in patch_list {
                write_pointer(&mut val, &k, &after)?;
            }
            val.as_object_mut()
                .unwrap()
                .insert("revision".into(), Value::from(row.0));
            let rc: Receipt = parse_dto(&row.2)?;
            if digest_json(&val)? != rc.result_digest {
                return Err(OvpError::new(
                    ErrorCode::HashMismatch,
                    format!("digest mismatch replaying r{}", row.0),
                ));
            }
            current_rev = row.0;
        }
        if current_rev != target {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                format!("revision {target} not in branch {branch}"),
            ));
        }
        let project: Project = serde_json::from_value(val).map_err(|e| {
            OvpError::new(
                ErrorCode::SchemaInvalid,
                format!("replayed snapshot invalid: {e}"),
            )
        })?;
        if target == head && self.conn.is_autocommit() {
            let raw: String = self
                .conn
                .query_row("SELECT receipt FROM commits WHERE rev=?1", [target], |r| {
                    r.get(0)
                })
                .map_err(db_err)?;
            let receipt: Receipt = parse_dto(&raw)?;
            self.head_cache.replace(Some(CachedHead {
                version,
                changes: self.conn.total_changes(),
                project: Arc::new(project.clone()),
                digest: receipt.result_digest,
            }));
        }
        Ok(project)
    }

    pub fn history_list(
        &self,
        branch: &str,
        before_rev: Option<i64>,
        limit: usize,
    ) -> OvpResult<Vec<Receipt>> {
        let br = self.get_branch_row(branch)?;
        let mut cursor = br.head_revision;
        let mut out = Vec::new();
        let mut stmt = self
            .conn
            .prepare_cached("SELECT parent_rev, receipt FROM commits WHERE rev=?1")
            .map_err(db_err)?;
        while cursor != self.initial.revision && out.len() < limit.clamp(1, 100) {
            let (parent, receipt): (Option<i64>, String) = stmt
                .query_row([cursor], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db_err)?;
            if before_rev.is_none_or(|before| cursor < before) {
                out.push(parse_dto(&receipt)?);
            }
            let previous = parent.unwrap_or(self.initial.revision);
            if previous >= cursor {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "invalid history ancestry",
                ));
            }
            cursor = previous;
        }
        out.reverse();
        Ok(out)
    }

    pub fn project_diff(
        &self,
        branch: &str,
        from_rev: i64,
        to_rev: i64,
    ) -> OvpResult<Vec<DiffEntry>> {
        let a = serde_json::to_value(self.snapshot(Some(from_rev), branch)?).unwrap();
        let b = serde_json::to_value(self.snapshot(Some(to_rev), branch)?).unwrap();
        Ok(json_patches(&a, &b)
            .into_iter()
            .map(|PatchEntry(path, before, after)| DiffEntry {
                path,
                before,
                after,
            })
            .collect())
    }

    fn store_commit(
        &self,
        old: &Project,
        owned: Project,
        receipt: &Receipt,
        actor: &str,
        ops: &Value,
        branch: &str,
        run_id: Option<&str>,
    ) -> OvpResult<()> {
        let new = &owned;
        if receipt.status == ReceiptStatus::Committed {
            if self.storage_required(self.journal_bytes()?)? {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "Choose how to store history before continuing.",
                ));
            }
            if !ovp_domain::validate::missing_features(&old).is_empty() {
                return Err(OvpError::new(
                    ErrorCode::UnsupportedFeature,
                    "Inspection only. Required features are unavailable.",
                ));
            }
            if branch == "main" && (actor == "human" || receipt.approved_by.is_some()) {
                // A claim covers its original revision. Invalidate claims only
                // for sequences whose content or layout actually changed.
                for (id, seq) in &old.sequences {
                    if new.sequences.get(id) != Some(seq) || old.assets != new.assets {
                        self.conn
                            .execute("DELETE FROM claims WHERE seq=?1", [id])
                            .map_err(db_err)?;
                    }
                }
            }
            let (old_v, new_v) = ovp_domain::diff::project_delta_inputs(old, new)?;
            let patch_json = canonical_serialize(&json_patches(&old_v, &new_v))?;
            let ops_json = canonical_json(ops)?;
            let rc_json = canonical_serialize(receipt)?;
            self.conn
                .execute(
                    "INSERT INTO commits VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![
                        new.revision,
                        branch,
                        old.revision,
                        actor,
                        run_id,
                        receipt.transaction_id,
                        patch_json,
                        ops_json,
                        rc_json
                    ],
                )
                .map_err(db_err)?;
            let updated = self
                .conn
                .execute(
                    "UPDATE branches SET head_rev=?1 WHERE branch_id=?2 AND head_rev=?3",
                    params![new.revision, branch, old.revision],
                )
                .map_err(db_err)?;
            if updated != 1 {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "branch head CAS failed",
                ));
            }
            let (count, bytes): (i64, i64) = self
                .conn
                .query_row(
                    "INSERT INTO checkpoint_budget VALUES(?1,1,?2)
                 ON CONFLICT(branch) DO UPDATE SET commits=commits+1, bytes=bytes+excluded.bytes
                 RETURNING commits,bytes",
                    params![branch, patch_json.len() as i64],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(db_err)?;
            if count >= 100 || bytes >= 16 * 1024 * 1024 {
                self.conn
                    .execute("DELETE FROM checkpoint_budget WHERE branch=?1", [branch])
                    .map_err(db_err)?;
                let body = canonical_serialize(new)?;
                self.conn
                    .execute(
                        "INSERT OR REPLACE INTO checkpoints VALUES(?1,?2,?3)",
                        params![new.revision, branch, body],
                    )
                    .map_err(db_err)?;
            }
            self.pending_head
                .replace(Some((owned, receipt.result_digest.clone())));
        }
        Ok(())
    }

    /// Match a planning request against the same durable key and canonical
    /// payload as commit. A reused ID with different contents is an error.
    pub fn saved_edit(&self, actor: &str, tx: &Transaction) -> OvpResult<Option<Receipt>> {
        self.lookup_existing_request(
            actor,
            &tx.branch_id,
            &tx.transaction_id,
            &canonical_serialize(tx)?,
        )
    }

    fn lookup_existing_request(
        &self,
        actor: &str,
        branch: &str,
        tx_id: &str,
        payload_canonical: &str,
    ) -> OvpResult<Option<Receipt>> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT request, response FROM requests WHERE actor=?1 AND branch=?2 AND tx=?3",
                params![actor, branch, tx_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        if let Some((stored_req, stored_resp)) = row {
            if stored_req != payload_canonical {
                return Err(OvpError::new(
                    ErrorCode::IdReuse,
                    "transactionId reused with altered payload",
                ));
            }
            return Ok(Some(parse_dto(&stored_resp)?));
        }
        Ok(None)
    }

    fn remember_request(
        &self,
        actor: &str,
        branch: &str,
        tx_id: &str,
        payload_canonical: &str,
        rc: &Receipt,
    ) -> OvpResult<()> {
        self.conn
            .execute(
                "INSERT INTO requests VALUES(?1,?2,?3,?4,?5)",
                params![
                    actor,
                    branch,
                    tx_id,
                    payload_canonical,
                    canonical_serialize(rc)?
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    pub fn branch_create(
        &self,
        branch_id: &str,
        from_branch: &str,
        actor: &str,
        run_id: Option<&str>,
    ) -> OvpResult<BranchInfo> {
        self.with_writer(|s| s.insert_branch(branch_id, from_branch, actor, run_id))
    }

    // The caller must hold the immediate writer transaction.
    fn insert_branch(
        &self,
        branch_id: &str,
        from_branch: &str,
        actor: &str,
        run_id: Option<&str>,
    ) -> OvpResult<BranchInfo> {
        if branch_id == "main" || !ovp_format::is_valid_id(branch_id) {
            return Err(OvpError::new(
                ErrorCode::IdReuse,
                format!("invalid or reserved branch {branch_id}"),
            ));
        }
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM branches WHERE branch_id=?1",
                params![branch_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if exists.is_some() {
            return Err(OvpError::new(
                ErrorCode::IdReuse,
                format!("branch {branch_id} already exists"),
            ));
        }
        let src = self.get_branch_row(from_branch)?;
        self.conn
            .execute(
                "INSERT INTO branches VALUES(?1,?2,?2,?3,?4,?5,'active')",
                params![branch_id, src.head_revision, from_branch, actor, run_id],
            )
            .map_err(db_err)?;
        self.get_branch_row(branch_id)
    }

    pub fn branch_commit(
        &self,
        branch_id: &str,
        tx: &Transaction,
        actor: &str,
    ) -> OvpResult<Receipt> {
        self.commit_alternate(branch_id, tx, actor, None, &EditGuards::default())
    }

    /// Publish the new cut and its first revision together. A failed edit or
    /// a stale source revision rolls the branch insertion back as well.
    pub fn branch_create_with_commit(
        &self,
        from_branch: &str,
        tx: &Transaction,
        actor: &str,
    ) -> OvpResult<Receipt> {
        self.commit_alternate(
            &tx.branch_id,
            tx,
            actor,
            Some(from_branch),
            &EditGuards::default(),
        )
    }

    fn commit_alternate(
        &self,
        branch_id: &str,
        tx: &Transaction,
        actor: &str,
        from_branch: Option<&str>,
        guards: &EditGuards,
    ) -> OvpResult<Receipt> {
        if branch_id == "main" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "use direct_commit or proposal flow for main",
            ));
        }
        if tx.branch_id != branch_id || tx.project_id != self.initial.project_id {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "transaction projectId or branchId mismatch",
            ));
        }
        let req_canon = canonical_serialize(tx)?;
        self.with_writer(|s| {
            let br = match from_branch {
                Some(source) => s.insert_branch(branch_id, source, actor, None)?,
                None => s.get_branch_row(branch_id)?,
            };
            if br.status != "active" {
                return Err(OvpError::new(
                    ErrorCode::Scope,
                    format!("branch {branch_id} is not active"),
                ));
            }
            if actor != br.author && actor != "human" {
                return Err(OvpError::new(
                    ErrorCode::PermissionDenied,
                    "actor does not own branch",
                ));
            }
            if let Some(replay) =
                s.lookup_existing_request(actor, branch_id, &tx.transaction_id, &req_canon)?
            {
                return Ok(replay);
            }
            let old = s.shared_head(branch_id)?;
            let policy = if from_branch.is_some() {
                Policy::Strict
            } else if actor == "human" {
                Policy::Human
            } else {
                Policy::Agent
            };
            let (draft, mut rc) = s.reduce_edit(&old, tx, actor, Some(s.next_rev()?), policy)?;
            guards.check(tx, &old, &draft)?;
            rc.run_id.clone_from(&guards.run_id);
            let ops_v = serde_json::to_value(&tx.operations).unwrap();
            s.store_commit(
                &old,
                draft,
                &rc,
                actor,
                &ops_v,
                branch_id,
                rc.run_id.as_deref().or(br.run_id.as_deref()),
            )?;
            s.remember_checkpoint(&rc, guards)?;
            s.remember_request(actor, branch_id, &tx.transaction_id, &req_canon, &rc)?;
            Ok(rc)
        })
    }

    pub fn branch_compare(&self, branch_id: &str, target_branch: &str) -> OvpResult<BranchCompare> {
        let br = self.get_branch_row(branch_id)?;
        let tgt = self.get_branch_row(target_branch)?;
        let a = serde_json::to_value(self.snapshot(None, target_branch)?).unwrap();
        let b = serde_json::to_value(self.snapshot(None, branch_id)?).unwrap();
        let delta = json_patches(&a, &b);
        Ok(BranchCompare {
            project_id: self.initial.project_id.clone(),
            branch_id: branch_id.to_string(),
            target_branch_id: target_branch.to_string(),
            base_revision: br.base_revision,
            branch_head_revision: br.head_revision,
            target_head_revision: tgt.head_revision,
            path_count: delta.len(),
            changes: delta
                .into_iter()
                .map(|PatchEntry(path, before, after)| DiffEntry {
                    path,
                    before,
                    after,
                })
                .collect(),
        })
    }

    /// P3 ASSIST-001: Squash or cherry-pick commits from a private branch into a human-reviewable
    /// Proposal targeting `main` (never bypassing human review, `reviewDigest`, or `run_revert`).
    pub fn branch_stage_merge(
        &self,
        branch_id: &str,
        target_branch: &str,
        mode: BranchMergeMode,
        proposal_id: &str,
        actor: &str,
        run_id: &str,
    ) -> OvpResult<BranchMergeStaged> {
        if branch_id == "main" || branch_id == target_branch {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "cannot merge main into itself",
            ));
        }
        if target_branch != "main" {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "branch merge proposals currently target 'main'",
            ));
        }
        let br = self.get_branch_row(branch_id)?;
        if br.status != "active" {
            return Err(OvpError::new(
                ErrorCode::Scope,
                format!("branch {branch_id} is not active (status={})", br.status),
            ));
        }
        let tgt = self.get_branch_row(target_branch)?;

        let mut selected_revs: Vec<i64> = Vec::new();
        let mut commands = Some(Vec::new());
        let check_merge;

        match &mode {
            BranchMergeMode::Squash => {
                // Nested branches: walk parent_rev ancestry from the source head and
                // select every commit not reachable from the target head, stopping at
                // the common ancestor. This includes unmerged parent-branch commits.
                let mut target_ancestors = std::collections::HashSet::new();
                target_ancestors.insert(self.initial.revision);
                let mut cur = tgt.head_revision;
                while cur != self.initial.revision {
                    target_ancestors.insert(cur);
                    cur = self.parent_of(cur)?.unwrap_or(self.initial.revision);
                }
                let mut desc: Vec<i64> = Vec::new();
                let mut cur = br.head_revision;
                while cur != self.initial.revision && !target_ancestors.contains(&cur) {
                    desc.push(cur);
                    cur = self.parent_of(cur)?.unwrap_or(self.initial.revision);
                }
                check_merge = cur != tgt.head_revision;
                desc.reverse();
                for rev in desc {
                    let ops_raw: String = self
                        .conn
                        .query_row("SELECT ops FROM commits WHERE rev=?1", params![rev], |r| {
                            r.get(0)
                        })
                        .optional()
                        .map_err(db_err)?
                        .ok_or_else(|| {
                            OvpError::new(
                                ErrorCode::NotFound,
                                format!("branch commit r{rev} not found"),
                            )
                        })?;
                    merge::append_commands(&mut commands, rev, &ops_raw)?;
                    selected_revs.push(rev);
                }
            }
            BranchMergeMode::CherryPick(wanted) => {
                check_merge = true;
                let mut stmt = self
                    .conn
                    .prepare("SELECT rev, ops FROM commits WHERE branch_id=?1 ORDER BY rev ASC")
                    .map_err(db_err)?;
                let rows: Vec<(i64, String)> = stmt
                    .query_map(params![branch_id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(db_err)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(db_err)?;
                let wanted_set: BTreeSet<i64> = wanted.iter().copied().collect();
                for (rev, ops_raw) in &rows {
                    if wanted_set.contains(rev) {
                        merge::append_commands(&mut commands, *rev, ops_raw)?;
                        selected_revs.push(*rev);
                    }
                }
                if selected_revs.len() != wanted_set.len() {
                    return Err(OvpError::new(
                        ErrorCode::NotFound,
                        "one or more requested cherry-pick revisions not found on source branch",
                    ));
                }
            }
        }

        let target_snap = self.snapshot(Some(tgt.head_revision), target_branch)?;
        // A valid replay of a stale absolute edit can still silently replace an
        // independent main edit. Bind the proposal to the three-way result.
        let v5 = target_snap.schema_version == ovp_format::V5_SCHEMA_VERSION;
        let (expected, required) = if v5 || check_merge || commands.is_none() {
            let result = self.merge_snapshots(
                branch_id,
                &target_snap,
                &selected_revs,
                matches!(mode, BranchMergeMode::CherryPick(_)),
            )?;
            (Some(result.project), result.inputs)
        } else {
            (None, BTreeSet::new())
        };
        // Include inferred reads in the size check. A replay may only cross
        // the limit once those references have been attached.
        if let (Some(ops), Some(desired)) = (commands.as_mut().filter(|_| v5), expected.as_ref()) {
            let missing = rebase::replay_inputs(&target_snap, desired, ops, &required);
            merge::attach_inputs(ops, &missing);
            if ops.len() > ovp_domain::reducer::MAX_OPERATIONS {
                commands = None;
            }
        }
        let combined_ops = match commands {
            Some(ops) => ops,
            None => {
                let desired = expected.as_ref().ok_or_else(|| {
                    OvpError::new(ErrorCode::InvalidInput, "Missing merge snapshot.")
                })?;
                let mut ops = merge::commands_for(&target_snap, desired)?;
                if ops.is_empty() {
                    merge::require_exact_edit(&target_snap, desired)?;
                } else if v5 {
                    merge::attach_inputs(&mut ops, &required);
                    ovp_domain::reducer::pack_timeline_edits(desired, &mut ops);
                    if ops.len() > ovp_domain::reducer::MAX_OPERATIONS {
                        return Err(OvpError::new(ErrorCode::InvalidInput,
                            "The merged edit and its measured inputs exceed the operation limit. Merge a smaller selection."));
                    }
                }
                ops
            }
        };
        if combined_ops.is_empty() {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                format!("branch {branch_id} has no mergeable commits"),
            ));
        }

        let mode_label = match &mode {
            BranchMergeMode::Squash => format!(
                "Squash branch '{branch_id}' ({} commits)",
                selected_revs.len()
            ),
            BranchMergeMode::CherryPick(_) => {
                format!("Cherry-pick {:?} from '{branch_id}'", selected_revs)
            }
        };
        let tx = Transaction {
            api_version: self.initial.schema_version.clone(),
            project_id: self.initial.project_id.clone(),
            branch_id: target_branch.to_string(),
            base_revision: tgt.head_revision,
            transaction_id: merge_tx_id(proposal_id),
            description: mode_label,
            operations: combined_ops,
        };

        let (mut simulated, _) =
            ProjectReducer::reduce_snapshot(&target_snap, target_branch, &tx, actor, true, None)?;
        simulated.revision = tgt.head_revision;
        if let Some(desired) = expected {
            merge::require_exact_edit(&simulated, &desired)?;
        }

        let author = if actor == "human" { &br.author } else { actor };
        let source =
            matches!(mode, BranchMergeMode::Squash).then_some((branch_id, br.head_revision));
        let proposal = self.stage_from(proposal_id, author, run_id, &tx, source)?;
        Ok(BranchMergeStaged {
            proposal,
            source_branch: branch_id.to_string(),
            target_branch: target_branch.to_string(),
            commit_revisions: selected_revs,
            operation_count: tx.operations.len(),
        })
    }

    pub fn branch_set_status(&self, branch_id: &str, status: &str) -> OvpResult<BranchInfo> {
        if branch_id == "main" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "cannot alter status of main branch",
            ));
        }
        if !matches!(status, "active" | "merged" | "abandoned") {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                format!("invalid branch status {status}"),
            ));
        }
        self.with_writer(|s| {
            let changed = s
                .conn
                .execute(
                    "UPDATE branches SET status=?1 WHERE branch_id=?2",
                    params![status, branch_id],
                )
                .map_err(db_err)?;
            if changed == 0 {
                return Err(OvpError::new(
                    ErrorCode::NotFound,
                    format!("branch {branch_id}"),
                ));
            }
            s.get_branch_row(branch_id)
        })
    }

    pub fn direct_commit(&self, tx: &Transaction, actor: &str) -> OvpResult<Receipt> {
        if actor != "human" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "direct main commits require human grant",
            ));
        }
        self.commit_original(tx, actor, None, &EditGuards::default(), false)
    }

    /// SessionHost has authenticated the desktop policy. Check revocation
    /// inside the journal write and keep the real actor on the undo receipt.
    pub fn commit_desktop_edit(
        &self,
        tx: &Transaction,
        actor: &str,
        pairing: &str,
    ) -> OvpResult<Receipt> {
        self.commit_original(tx, actor, Some(pairing), &EditGuards::default(), false)
    }

    pub fn commit_with_guards(
        &self,
        tx: &Transaction,
        actor: &str,
        pairing: Option<&str>,
        guards: &EditGuards,
    ) -> OvpResult<Receipt> {
        if tx.branch_id == "main" {
            let id = pairing.ok_or_else(|| {
                OvpError::new(
                    ErrorCode::PermissionDenied,
                    "Original requires autonomous access",
                )
            })?;
            self.commit_original(tx, actor, Some(id), guards, false)
        } else {
            self.commit_alternate(&tx.branch_id, tx, actor, None, guards)
        }
    }

    /// Only the editor's import worker calls this after local approval or
    /// verifying the approved media folder. Never accept an editorial operation.
    pub fn commit_approved_import(
        &self,
        tx: &Transaction,
        actor: &str,
        pairing: &str,
        guards: &EditGuards,
    ) -> OvpResult<Receipt> {
        if tx.operations.is_empty()
            || tx.operations.iter().any(
                |op| !matches!(op,Operation::AssetAdd{asset,..} if asset.uri.starts_with("media/")),
            )
        {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Import approval only covers copied media.",
            ));
        }
        if tx.branch_id == "main" {
            self.commit_original(tx, actor, Some(pairing), guards, true)
        } else {
            self.commit_alternate(&tx.branch_id, tx, actor, None, guards)
        }
    }

    fn commit_original(
        &self,
        tx: &Transaction,
        actor: &str,
        pairing: Option<&str>,
        guards: &EditGuards,
        approved_import: bool,
    ) -> OvpResult<Receipt> {
        if tx.branch_id != "main" || tx.project_id != self.initial.project_id {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "direct_commit targets main of this project",
            ));
        }
        let req_canon = canonical_serialize(tx)?;
        self.with_writer(|s| {
            if let Some(id) = pairing {
                let label = s
                    .pairing_labels()?
                    .into_iter()
                    .find(|(active, pending, _)| !pending && active == id)
                    .and_then(|(_, _, value)| value)
                    .and_then(|value| serde_json::from_str::<serde_json::Value>(&value).ok());
                if !label.is_some_and(|g| {
                    g["actor"] == actor
                        && g["desktopClient"].is_string()
                        && (approved_import || g["access"]["mode"] == "autonomous")
                        && g["revoked"] == false
                        && g["expiresAt"]
                            .as_str()
                            .and_then(|v| v.parse::<chrono::DateTime<Utc>>().ok())
                            .is_some_and(|expires| expires > Utc::now())
                }) {
                    return Err(OvpError::new(
                        ErrorCode::PermissionDenied,
                        "Agent access was revoked.",
                    ));
                }
            }
            if let Some(replay) =
                s.lookup_existing_request(actor, "main", &tx.transaction_id, &req_canon)?
            {
                return Ok(replay);
            }
            let old = s.shared_head("main")?;
            let policy = if pairing.is_some() {
                Policy::Agent
            } else {
                Policy::Human
            };
            let (draft, mut rc) = s.reduce_edit(&old, tx, actor, Some(s.next_rev()?), policy)?;
            guards.check(tx, &old, &draft)?;
            rc.run_id.clone_from(&guards.run_id);
            let ops_v = serde_json::to_value(&tx.operations).unwrap();
            s.store_commit(
                &old,
                draft,
                &rc,
                actor,
                &ops_v,
                "main",
                rc.run_id.as_deref(),
            )?;
            s.remember_checkpoint(&rc, guards)?;
            s.remember_request(actor, "main", &tx.transaction_id, &req_canon, &rc)?;
            Ok(rc)
        })
    }

    // Stack entries identify the actual commit to invert, including a previous
    // undo or redo. Older journals have no sourceRevision and always popped the
    // latest step. Human-approved proposals are explicit foreground decisions.
    fn history_target(&self, branch: &str, redo: bool) -> OvpResult<HistoryTarget> {
        let mut undo: Vec<HistoryStep> = Vec::new();
        let mut future: Vec<HistoryStep> = Vec::new();
        let mut has_foreground = false;
        let mut query = self
            .conn
            .prepare(
                "SELECT rev,parent_rev,redo,
                    actor IN ('human','imported') OR json_extract(receipt,'$.approvedBy')='human',
                    CASE WHEN redo IS NOT NULL THEN json_extract(ops,'$[0].sourceRevision') END
             FROM commits LEFT JOIN history_steps USING(rev)
             WHERE branch_id=?1 ORDER BY rev",
            )
            .map_err(db_err)?;
        let mut rows = query.query([branch]).map_err(db_err)?;
        while let Some(row) = rows.next().map_err(db_err)? {
            let rev = row.get(0).map_err(db_err)?;
            let parent = row.get(1).map_err(db_err)?;
            let step: Option<bool> = row.get(2).map_err(db_err)?;
            if let Some(forward) = step {
                let source: Option<i64> = row.get(4).map_err(db_err)?;
                let (from, to) = if forward {
                    (&mut future, &mut undo)
                } else {
                    (&mut undo, &mut future)
                };
                let pos = match source {
                    Some(n) => from.iter().rposition(|s| s.rev == n),
                    None => from.len().checked_sub(1),
                }
                .ok_or_else(|| {
                    OvpError::new(
                        ErrorCode::RevisionConflict,
                        "History step no longer matches this cut.",
                    )
                })?;
                let original = from.remove(pos);
                to.push(HistoryStep {
                    rev,
                    parent,
                    ..original
                });
            } else {
                let foreground = row
                    .get::<_, Option<bool>>(3)
                    .map_err(db_err)?
                    .unwrap_or(false);
                has_foreground |= foreground;
                undo.push(HistoryStep {
                    rev,
                    parent,
                    agent_revision: (!foreground).then_some(rev),
                });
                if foreground || !has_foreground {
                    future.clear();
                }
            }
        }
        // Original has explicit run reversal. On alternates Undo is the only
        // recovery path, so keep the remaining agent edits reachable too.
        let latest = if !redo && branch != "main" {
            undo.last().copied()
        } else {
            None
        };
        let selected = if redo {
            future.last()
        } else if !has_foreground {
            undo.last()
        } else {
            undo.iter()
                .rev()
                .find(|s| s.agent_revision.is_none())
                .or(latest.as_ref())
        }
        .copied()
        .ok_or_else(|| {
            OvpError::new(
                ErrorCode::NoUndo,
                if redo {
                    "Nothing to redo"
                } else {
                    "Nothing to undo"
                },
            )
        })?;
        let later_agents = undo
            .into_iter()
            .rev()
            .take_while(|s| s.rev > selected.rev)
            .filter(|s| s.agent_revision.is_some())
            .collect();
        Ok(HistoryTarget {
            selected,
            fallback: latest.filter(|s| s.rev != selected.rev),
            later_agents,
        })
    }

    pub fn step_history(&self, redo: bool, expected_rev: i64, actor: &str) -> OvpResult<Receipt> {
        self.step_branch_history("main", redo, expected_rev, actor)
    }

    pub fn step_branch_history(
        &self,
        branch: &str,
        redo: bool,
        expected_rev: i64,
        actor: &str,
    ) -> OvpResult<Receipt> {
        self.restore(branch, None, redo, expected_rev, actor)
    }

    /// A manual restore starts a new edit and invalidates redo.
    pub fn restore_to_revision(
        &self,
        target_rev: i64,
        expected_rev: i64,
        actor: &str,
    ) -> OvpResult<Receipt> {
        self.restore("main", Some(target_rev), false, expected_rev, actor)
    }

    fn restore(
        &self,
        branch: &str,
        target: Option<i64>,
        redo: bool,
        expected_rev: i64,
        actor: &str,
    ) -> OvpResult<Receipt> {
        if actor != "human" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "restore requires human grant",
            ));
        }
        self.with_writer(|s| {
            let info = s.get_branch_row(branch)?;
            if info.status != "active" {
                return Err(OvpError::new(
                    ErrorCode::Scope,
                    "This cut is no longer active",
                ));
            }
            let old = s.snapshot(None, branch)?;
            if old.revision != expected_rev {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "expected revision mismatch",
                )
                .with_current_revision(old.revision));
            }
            let plan = match target {
                Some(rev) => HistoryTarget {
                    selected: HistoryStep {
                        rev: old.revision,
                        parent: rev,
                        agent_revision: None,
                    },
                    fallback: None,
                    later_agents: Vec::new(),
                },
                None => s.history_target(branch, redo)?,
            };
            let invert = |step: HistoryStep| {
                let parent = s.snapshot(Some(step.parent), branch)?;
                if step.rev == old.revision {
                    return Ok(parent);
                }
                let source = s.snapshot(Some(step.rev), branch)?;
                rebase::invert_step(s, branch, &plan.later_agents, &source, &parent, &old)
            };
            let mut selected = plan.selected;
            let mut restored = match (invert(selected), plan.fallback) {
                // A dependent agent edit has to come off first. On alternate
                // cuts step back in journal order until the edit is reachable.
                (Err(err), Some(latest)) if err.code == ErrorCode::RevertConflict => {
                    selected = latest;
                    invert(selected)?
                }
                (result, _) => result?,
            };
            let (source_rev, target_rev) = (selected.rev, selected.parent);
            let old_v = serde_json::to_value(&old).unwrap();
            let res_v = serde_json::to_value(&restored).unwrap();
            let delta = json_patches(&old_v, &res_v);
            if delta.is_empty() {
                return Err(OvpError::new(
                    ErrorCode::NoUndo,
                    "target revision equals current editorial state",
                ));
            }
            restored.revision = s.next_rev()?;
            let rc = Receipt {
                actor: actor.to_string(),
                timestamp: now_utc_iso(),
                result_digest: digest_serialize(&restored)?,
                status: ReceiptStatus::Committed,
                transaction_id: format!("restore_{expected_rev}_to_{target_rev}"),
                previous_revision: expected_rev,
                revision: restored.revision,
                paths: delta.iter().take(128).map(|p| p.0.clone()).collect(),
                rebased_from: None,
                run_id: None,
                approved_by: None,
                path_count: Some(delta.len()),
                branch_id: Some(branch.into()),
            };
            let mut ops_v =
                serde_json::json!([{"op": "history.restore", "targetRevision": target_rev}]);
            if target.is_none() {
                ops_v[0]["sourceRevision"] = Value::from(source_rev);
            }
            s.store_commit(
                &old,
                restored,
                &rc,
                actor,
                &ops_v,
                branch,
                info.run_id.as_deref(),
            )?;
            if target.is_none() {
                s.conn
                    .execute(
                        "INSERT INTO history_steps VALUES(?1,?2)",
                        params![rc.revision, redo],
                    )
                    .map_err(db_err)?;
            }
            Ok(rc)
        })
    }

    pub fn put_note(
        &self,
        note_id: &str,
        text: &str,
        expected_rev: i64,
        actor: &str,
        namespace: Option<&str>,
    ) -> OvpResult<NoteRecord> {
        let ns = namespace
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("actor.{actor}"));
        if ns == "system.review" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "system.review namespace is protected",
            ));
        }
        if text.is_empty() || text.chars().count() > 2048 || !ovp_format::is_valid_id(note_id) {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "invalid note id or text",
            ));
        }
        self.with_writer(|s| {
            let head = s.snapshot(None, "main")?;
            if head.revision != expected_rev {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "note expectedRevision mismatch",
                )
                .with_current_revision(head.revision));
            }
            s.conn
                .execute(
                    "INSERT OR REPLACE INTO notes VALUES(?1,?2,?3,?4,?5)",
                    params![ns, note_id, actor, expected_rev, text],
                )
                .map_err(db_err)?;
            Ok(NoteRecord {
                project_id: s.initial.project_id.clone(),
                branch_id: "main".into(),
                namespace: ns,
                note_id: note_id.into(),
                revision: expected_rev,
                actor: actor.into(),
            })
        })
    }

    pub fn claim_range(
        &self,
        sequence_id: &str,
        revision: i64,
        start_frame: i64,
        end_frame: i64,
        ttl_seconds: i64,
        actor: &str,
    ) -> OvpResult<ClaimRecord> {
        if !(1..=300).contains(&ttl_seconds) || start_frame < 0 || end_frame <= start_frame {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "invalid claim range or ttlSeconds",
            ));
        }
        self.with_writer(|s| {
            let head = s.snapshot(None, "main")?;
            if head.revision != revision {
                return Err(OvpError::new(ErrorCode::RevisionConflict, "claim revision mismatch")
                    .with_current_revision(head.revision));
            }
            if !head.sequences.contains_key(sequence_id) {
                return Err(OvpError::new(ErrorCode::NotFound, format!("sequence {sequence_id} not found")));
            }
            let now_ts = Utc::now();
            let now_epoch = now_ts.timestamp();
            s.conn
                .execute("DELETE FROM claims WHERE expires_utc <= ?1", params![now_epoch])
                .map_err(db_err)?;
            let conflict: Option<String> = s
                .conn
                .query_row(
                    "SELECT actor FROM claims WHERE seq=?1 AND actor!=?2 AND start_frame<?3 AND end_frame>?4 LIMIT 1",
                    params![sequence_id, actor, end_frame, start_frame],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            if let Some(other) = conflict {
                return Err(OvpError::new(
                    ErrorCode::ClaimConflict,
                    format!("range overlaps active claim by {other}"),
                ));
            }
            let exp_ts = now_ts + Duration::seconds(ttl_seconds);
            let claim_id: String = s.conn.query_row("SELECT 'claim_' || lower(hex(randomblob(16)))", [], |r| r.get(0)).map_err(db_err)?;
            s.conn
                .execute(
                    "INSERT INTO claims VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![claim_id, actor, revision, sequence_id, start_frame, end_frame, exp_ts.timestamp()],
                )
                .map_err(db_err)?;
            Ok(ClaimRecord {
                claim_id,
                owner: actor.into(),
                project_id: s.initial.project_id.clone(),
                branch_id: "main".into(),
                revision,
                sequence_id: sequence_id.into(),
                start_frame,
                end_frame,
                expires_utc: exp_ts.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string(),
            })
        })
    }

    fn get_proposal_row(&self, pid: &str, branch: &str) -> OvpResult<ProposalRow> {
        self.conn
            .query_row(
                "SELECT id, author, run_id, request, state, reviewer, reason, receipt, review_digest FROM proposals WHERE project_id=?1 AND branch_id=?2 AND id=?3",
                params![self.initial.project_id, branch, pid],
                |r| {
                    Ok(ProposalRow {
                        id: r.get(0)?,
                        author: r.get(1)?,
                        run_id: r.get(2)?,
                        request: r.get(3)?,
                        state: r.get(4)?,
                        reviewer: r.get(5)?,
                        reason: r.get(6)?,
                        receipt: r.get(7)?,
                        review_digest: r.get(8)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("proposal {pid} not found")))
    }

    fn decode_proposal_status(state: &str) -> OvpResult<ProposalStatus> {
        match state {
            "pending" => Ok(ProposalStatus::Pending),
            "accepted" => Ok(ProposalStatus::Accepted),
            "rejected" => Ok(ProposalStatus::Rejected),
            other => Err(OvpError::new(
                ErrorCode::IoFailure,
                format!("unknown proposal state {other}"),
            )),
        }
    }

    /// Check for a transition without loading a potentially large transaction.
    pub fn proposal_status(&self, pid: &str, branch: &str) -> OvpResult<Option<ProposalStatus>> {
        let state: Option<String> = self
            .conn
            .query_row(
                "SELECT state FROM proposals WHERE project_id=?1 AND branch_id=?2 AND id=?3",
                params![self.initial.project_id, branch, pid],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        state
            .as_deref()
            .map(Self::decode_proposal_status)
            .transpose()
    }

    fn row_to_proposal(&self, row: &ProposalRow, branch: &str) -> OvpResult<Proposal> {
        let tx: Transaction = parse_dto(&row.request)?;
        let status = Self::decode_proposal_status(&row.state)?;
        let receipt = match &row.receipt {
            Some(r) => Some(parse_dto(r)?),
            None => None,
        };
        Ok(Proposal {
            project_id: tx.project_id.clone(),
            branch_id: branch.to_string(),
            proposal_id: row.id.clone(),
            run_id: row.run_id.clone(),
            author: row.author.clone(),
            base_revision: tx.base_revision,
            status,
            transaction_digest: digest_serialize(&tx)?,
            reviewer: row.reviewer.clone(),
            reason: row.reason.clone(),
            receipt,
        })
    }

    pub fn get_proposal(&self, pid: &str, branch: &str) -> OvpResult<Proposal> {
        let row = self.get_proposal_row(pid, branch)?;
        self.row_to_proposal(&row, branch)
    }

    pub fn get_proposal_transaction(&self, pid: &str, branch: &str) -> OvpResult<Transaction> {
        let row = self.get_proposal_row(pid, branch)?;
        parse_dto(&row.request)
    }

    pub fn list_proposals(&self, branch: &str) -> OvpResult<Vec<Proposal>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, author, run_id, request, state, reviewer, reason, receipt, review_digest FROM proposals WHERE project_id=?1 AND branch_id=?2 ORDER BY rowid",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![self.initial.project_id, branch], |r| {
                Ok(ProposalRow {
                    id: r.get(0)?,
                    author: r.get(1)?,
                    run_id: r.get(2)?,
                    request: r.get(3)?,
                    state: r.get(4)?,
                    reviewer: r.get(5)?,
                    reason: r.get(6)?,
                    receipt: r.get(7)?,
                    review_digest: r.get(8)?,
                })
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for item in rows {
            let row = item.map_err(db_err)?;
            out.push(self.row_to_proposal(&row, branch)?);
        }
        Ok(out)
    }

    pub fn stage_proposal(
        &self,
        pid: &str,
        actor: &str,
        run_id: &str,
        tx: &Transaction,
    ) -> OvpResult<Proposal> {
        // Only the separate branch merge entry point builds a reviewed request
        // for a human. A cherry-pick does not close its source branch.
        if actor == "human" {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "stage_proposal is for non-human actors",
            ));
        }
        self.stage_from(pid, actor, run_id, tx, None)
    }

    fn stage_from(
        &self,
        pid: &str,
        actor: &str,
        run_id: &str,
        tx: &Transaction,
        source: Option<(&str, i64)>,
    ) -> OvpResult<Proposal> {
        if !ovp_format::is_valid_id(pid)
            || !ovp_format::is_valid_id(run_id)
            || (run_id.starts_with("live_")
                && run_id.len() == 37
                && run_id[5..].bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "invalid proposalId or runId",
            ));
        }
        if tx.project_id != self.initial.project_id || tx.branch_id != "main" {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "proposal must target main of this project",
            ));
        }
        let req_canon = canonical_serialize(tx)?;
        self.with_writer(|s| {
            let owner: Option<String> = s
                .conn
                .query_row(
                    "SELECT author FROM proposals WHERE project_id=?1 AND run_id=?2 LIMIT 1",
                    params![s.initial.project_id, run_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            if let Some(o) = owner {
                if o != actor {
                    return Err(OvpError::new(ErrorCode::Scope, "runId owned by another actor"));
                }
            }
            if let Ok(existing) = s.get_proposal_row(pid, "main") {
                if existing.author != actor || existing.run_id != run_id || existing.request != req_canon {
                    return Err(OvpError::new(ErrorCode::IdReuse, format!("proposal {pid} already exists with different payload")));
                }
                return s.row_to_proposal(&existing, "main");
            }
            let base = s.snapshot(Some(tx.base_revision), "main")?;
            let mut sim = ProjectReducer::new(base, "main")?;
            sim.submit(tx, actor, true, None)?;
            s.conn
                .execute(
                    "INSERT INTO proposals(project_id,branch_id,id,author,run_id,request,state) VALUES(?1,'main',?2,?3,?4,?5,'pending')",
                    params![s.initial.project_id, pid, actor, run_id, req_canon],
                )
                .map_err(db_err)?;
            if let Some((branch, head)) = source {
                s.conn.execute("INSERT INTO merge_sources VALUES(?1,?2,?3)", params![pid,branch,head]).map_err(db_err)?;
            }
            s.get_proposal(pid, "main")
        })
    }

    fn evaluate_proposal(
        &self,
        pid: &str,
    ) -> OvpResult<(ReviewResult, Project, Option<Project>, Option<Receipt>)> {
        let row = self.get_proposal_row(pid, "main")?;
        if row.state != "pending" {
            return Err(OvpError::new(
                ErrorCode::StaleReview,
                format!("proposal {pid} is already {}", row.state),
            ));
        }
        let tx: Transaction = parse_dto(&row.request)?;
        let req_digest = digest_serialize(&tx)?;
        let head = self.snapshot(None, "main")?;

        let make_conflict = |code: ErrorCode| -> OvpResult<(
            ReviewResult,
            Project,
            Option<Project>,
            Option<Receipt>,
        )> {
            let mut rv_map = serde_json::json!({
                "proposalId": pid,
                "expectedRevision": head.revision,
                "requestDigest": req_digest,
                "author": row.author,
                "runId": row.run_id,
                "conflict": code.as_str(),
            });
            let rdig = digest_json(&rv_map)?;
            rv_map
                .as_object_mut()
                .unwrap()
                .insert("reviewDigest".into(), Value::String(rdig.clone()));
            let rv: ReviewResult = serde_json::from_value(rv_map).unwrap();
            Ok((rv, head.clone(), None, None))
        };

        // Early ID_REUSE check so review surfaces conflict cleanly.
        let used: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM requests WHERE actor=?1 AND branch='main' AND tx=?2",
                params![row.author, tx.transaction_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if used.is_some() {
            return make_conflict(ErrorCode::IdReuse);
        }

        let (draft, mut rc) = match self.reduce_edit(
            &head,
            &tx,
            &row.author,
            Some(self.next_rev()?),
            Policy::Review,
        ) {
            Ok(pair) => pair,
            Err(e) if e.code == ErrorCode::RevisionConflict => {
                return make_conflict(ErrorCode::RevisionConflict)
            }
            Err(e) => return Err(e),
        };
        rc.run_id = Some(row.run_id.clone());
        rc.approved_by = Some("human".into());

        // The reviewed preview is relative to main. A private branch can
        // allocate journal IDs without changing any of the reviewed content.
        // Keep the real global ID and digest on the committed receipt.
        let preview_revision = head
            .revision
            .checked_add(1)
            .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "Revision overflow"))?;
        let preview_digest = if draft.revision == preview_revision {
            rc.result_digest.clone()
        } else {
            let mut preview = draft.clone();
            preview.revision = preview_revision;
            digest_serialize(&preview)?
        };
        let rv_payload = serde_json::json!({
            "proposalId": pid,
            "expectedRevision": head.revision,
            "requestDigest": req_digest,
            "resultDigest": preview_digest,
            "author": row.author,
            "runId": row.run_id,
            "paths": rc.paths,
            "pathCount": rc.path_count.unwrap_or(rc.paths.len()),
        });
        let review_digest = digest_json(&rv_payload)?;
        let review = ReviewResult {
            proposal_id: pid.to_string(),
            expected_revision: head.revision,
            request_digest: req_digest,
            author: row.author.clone(),
            run_id: row.run_id.clone(),
            review_digest,
            result_digest: Some(preview_digest),
            paths: Some(rc.paths.clone()),
            path_count: rc.path_count,
            conflict: None,
            warnings: None,
        };
        Ok((review, head, Some(draft), Some(rc)))
    }

    pub fn review_proposal(&self, pid: &str) -> OvpResult<ReviewResult> {
        self.with_writer(|s| Ok(s.evaluate_proposal(pid)?.0))
    }

    pub fn decide_proposal(
        &self,
        pid: &str,
        expected_revision: i64,
        review_digest: &str,
        decision: &str,
        reason: &str,
        actor: &str,
    ) -> OvpResult<Proposal> {
        if actor != "human" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "proposal decision requires human grant",
            ));
        }
        if !matches!(decision, "accept" | "reject")
            || reason.is_empty()
            || reason.chars().count() > 1000
        {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "invalid decision or reason",
            ));
        }
        self.with_writer(|s| {
            let row = s.get_proposal_row(pid, "main")?;
            let target_state = if decision == "accept" { "accepted" } else { "rejected" };
            if row.state != "pending" {
                if row.review_digest.as_deref() == Some(review_digest)
                    && row.state == target_state
                    && row.reason.as_deref() == Some(reason)
                {
                    return s.row_to_proposal(&row, "main");
                }
                return Err(OvpError::new(ErrorCode::StaleReview, "proposal already decided differently"));
            }
            let (current, old, new_opt, rc_opt) = s.evaluate_proposal(pid)?;
            if current.expected_revision != expected_revision || current.review_digest != review_digest {
                return Err(OvpError::new(ErrorCode::StaleReview, "review digest or expectedRevision is stale")
                    .with_current_revision(current.expected_revision));
            }
            let tx: Transaction = parse_dto(&row.request)?;
            let req_canon = canonical_serialize(&tx)?;

            let rc_json_opt: Option<String> = if decision == "accept" {
                if let Some(conf) = &current.conflict {
                    let code = if conf == "ID_REUSE" { ErrorCode::IdReuse } else { ErrorCode::RevisionConflict };
                    return Err(OvpError::new(code, format!("cannot accept conflicted proposal ({conf})")));
                }
                if s.lookup_existing_request(&row.author, "main", &tx.transaction_id, &req_canon)?.is_some() {
                    return Err(OvpError::new(ErrorCode::IdReuse, "transactionId already committed"));
                }
                if let Some((branch, head)) = s.conn.query_row(
                    "SELECT branch, head FROM merge_sources WHERE proposal=?1", [pid],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                ).optional().map_err(db_err)? {
                    let n = s.conn.execute("UPDATE branches SET status='merged' WHERE branch_id=?1 AND head_rev=?2 AND status='active'",
                        params![branch,head]).map_err(db_err)?;
                    if n != 1 {
                        return Err(OvpError::new(ErrorCode::StaleReview, "source branch changed since squash"));
                    }
                }
                let new_proj = new_opt.unwrap();
                let rc = rc_opt.unwrap();
                let ops_v = serde_json::to_value(&tx.operations).unwrap();
                s.store_commit(&old, new_proj, &rc, &row.author, &ops_v, "main", Some(&row.run_id))?;
                s.remember_request(&row.author, "main", &tx.transaction_id, &req_canon, &rc)?;
                Some(canonical_serialize(&rc)?)
            } else {
                s.conn
                    .execute(
                        "INSERT OR REPLACE INTO notes VALUES('system.review',?1,?2,?3,?4)",
                        params![format!("rejection_{pid}"), actor, old.revision, reason],
                    )
                    .map_err(db_err)?;
                None
            };

            s.conn
                .execute(
                    "UPDATE proposals SET state=?1, reviewer=?2, reason=?3, receipt=?4, review_digest=?5 WHERE project_id=?6 AND branch_id='main' AND id=?7",
                    params![target_state, actor, reason, rc_json_opt, review_digest, s.initial.project_id, pid],
                )
                .map_err(db_err)?;
            s.get_proposal(pid, "main")
        })
    }

    pub fn revert_run(
        &self,
        run_id: &str,
        expected_rev: i64,
        actor: &str,
        apply: bool,
        transaction_id: Option<&str>,
    ) -> OvpResult<Receipt> {
        self.revert_selected(
            (run_id, RunSelection::All),
            expected_rev,
            actor,
            apply,
            transaction_id,
        )
    }

    pub fn revert_selected(
        &self,
        (run_id, selection): (&str, RunSelection),
        expected_rev: i64,
        actor: &str,
        apply: bool,
        transaction_id: Option<&str>,
    ) -> OvpResult<Receipt> {
        if actor != "human" && apply {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "run_revert requires human grant",
            ));
        }
        let tx_id = transaction_id.map(|s| s.to_string()).unwrap_or_else(|| {
            if selection == RunSelection::All {
                format!("revert_{run_id}_{expected_rev}")
            } else {
                format!("revert_{}_{run_id}_{expected_rev}", selection.label())
            }
        });
        let mut request = serde_json::json!({
            "action": "run.revert",
            "branchId": "main",
            "runId": run_id,
            "expectedRevision": expected_rev,
            "transactionId": tx_id,
        });
        if selection != RunSelection::All {
            request["selection"] = serde_json::json!(selection.label());
        }
        let req_payload = canonical_json(&request)?;

        self.with_writer(|s| {
            if apply {
                if let Some(replay) = s.lookup_existing_request(actor, "main", &tx_id, &req_payload)? {
                    return Ok(replay);
                }
            }
            let old = s.snapshot(None, "main")?;
            if old.revision != expected_rev {
                return Err(OvpError::new(ErrorCode::RevisionConflict, "revert expectedRevision mismatch")
                    .with_current_revision(old.revision));
            }
            let mut draft_v = serde_json::to_value(&old).unwrap();
            let br = s.get_branch_row("main")?;
            let chain = s.chain_to(br.head_revision)?;
            if actor != "human" {
                let mut owned = chain.iter().filter(|c| c.run_id.as_deref()==Some(run_id)).peekable();
                if owned.peek().is_none() || owned.any(|c| c._actor != actor) {
                    return Err(OvpError::new(ErrorCode::PermissionDenied, "Only your own runs can be previewed."));
                }
            }

            let mut later: BTreeSet<String> = BTreeSet::new();
            let mut later_clip_automation: BTreeSet<(String, String)> = BTreeSet::new();
            let mut later_transition_clips: BTreeSet<(String, String)> = BTreeSet::new();
            let mut reverted = Vec::new();

            for row in chain.iter().rev() {
                let changes: Vec<PatchEntry> = serde_json::from_str(&row.patches)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                if row.run_id.as_deref() != Some(run_id) || !selection.selects(row._rev,&changes,&old)? {
                    for PatchEntry(k, _, after) in &changes {
                        later.insert(k.clone());
                        let parts: Vec<&str> = k.split('/').collect();
                        if parts.len() >= 6 && parts[1] == "sequences" && parts[3] == "clips" {
                            if matches!(parts[5], "effects" | "fades") {
                                later_clip_automation.insert((parts[2].to_string(), parts[4].to_string()));
                            }
                        }
                        if parts.len() >= 5 && parts[1] == "sequences" && parts[3] == "transitions" {
                            if let Some(tr_obj) = after.first().and_then(Value::as_object) {
                                for side in ["left", "right"] {
                                    if let Some(cid) = tr_obj.get(side).and_then(Value::as_str) {
                                        later_transition_clips.insert((parts[2].to_string(), cid.to_string()));
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }

                reverted.push(row._rev);
                for PatchEntry(k, before, after) in changes.iter().rev() {
                    let parts: Vec<&str> = k.split('/').collect();
                    // Semantic read-set guard: clip-local timing under later automation or transitions.
                    if parts.len() >= 6 && parts[1] == "sequences" && parts[3] == "clips" {
                        let pair_id = (parts[2].to_string(), parts[4].to_string());
                        if matches!(parts[5], "start" | "sourceIn" | "speed") && later_clip_automation.contains(&pair_id) {
                            return Err(OvpError::new(
                                ErrorCode::RevertConflict,
                                format!("cannot revert clip timing {k} underneath later clip automation"),
                            )
                            .with_path(k));
                        }
                        if matches!(parts[5], "start" | "length" | "sourceIn" | "speed")
                            && later_transition_clips.contains(&pair_id)
                        {
                            return Err(OvpError::new(
                                ErrorCode::RevertConflict,
                                format!("cannot revert clip boundary {k} underneath later transition"),
                            )
                            .with_path(k));
                        }
                    }

                    // Lock checks on affected clips
                    if parts.len() >= 5 && parts[1] == "sequences" && parts[3] == "clips" {
                        if let Some(seq_obj) = draft_v.get("sequences").and_then(|x| x.get(parts[2])) {
                            let cur_clip = seq_obj.get("clips").and_then(|x| x.get(parts[4]));
                            let mut check_lanes = Vec::new();
                            if let Some(lane) = cur_clip.and_then(|c| c.get("trackId")).and_then(Value::as_str) {
                                check_lanes.push(lane.to_string());
                            }
                            for item in before {
                                if let Some(lane) = item.get("trackId").and_then(Value::as_str) {
                                    check_lanes.push(lane.to_string());
                                }
                            }
                            for lane in check_lanes {
                                if seq_obj
                                    .get("tracks")
                                    .and_then(|t| t.get(&lane))
                                    .and_then(|t| t.get("locked"))
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false)
                                {
                                    return Err(OvpError::new(ErrorCode::TrackLocked, format!("track {lane} is locked")));
                                }
                            }
                        }
                    }

                    let overlap = later.iter().any(|x| {
                        x == k || x.starts_with(&format!("{k}/")) || k.starts_with(&format!("{x}/"))
                    });

                    // Smart order-array inversion for effectOrder / trackOrder.
                    if overlap && is_order_path(k) && !before.is_empty() && !after.is_empty() {
                        let cur = read_pointer(&draft_v, k);
                        let merged = match (
                            cur.first().and_then(Value::as_array),
                            before[0].as_array(),
                            after[0].as_array(),
                        ) {
                            (Some(c), Some(b), Some(a)) => invert_order_array(c, b, a),
                            _ => None,
                        };
                        let updated = merged.ok_or_else(|| {
                            OvpError::new(ErrorCode::RevertConflict, format!("order array conflict at {k}")).with_path(k)
                        })?;
                        write_pointer(&mut draft_v, k, &[Value::Array(updated)])?;
                        continue;
                    }

                    if overlap || !after_images_equal(&read_pointer(&draft_v, k), after) {
                        return Err(OvpError::new(ErrorCode::RevertConflict, format!("path conflict at {k}")).with_path(k));
                    }
                    write_pointer(&mut draft_v, k, before)?;
                }
            }

            if reverted.is_empty() {
                if selection==RunSelection::AudioMix {
                    return Err(OvpError::new(ErrorCode::NoUndo,"This run has no separate audio mix transactions."));
                }
                return Err(OvpError::new(ErrorCode::NotFound, format!("No matching edit for run {run_id} in main history.")));
            }
            let mut next_proj: Project = serde_json::from_value(draft_v.clone())
                .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("reverted snapshot invalid: {e}")))?;
            ovp_domain::validate::validate_change(&next_proj, &old)?;
            let old_v = serde_json::to_value(&old).unwrap();
            let delta = json_patches(&old_v, &draft_v);
            if delta.is_empty() {
                return Err(OvpError::new(ErrorCode::NoUndo, "revert produced no editorial change"));
            }
            next_proj.revision = s.next_rev()?;
            ovp_domain::validate::validate_change(&next_proj, &old)?;

            let rc = Receipt {
                actor: actor.to_string(),
                timestamp: now_utc_iso(),
                result_digest: digest_serialize(&next_proj)?,
                status: if apply { ReceiptStatus::Committed } else { ReceiptStatus::Valid },
                transaction_id: tx_id.clone(),
                previous_revision: expected_rev,
                revision: next_proj.revision,
                paths: delta.iter().take(128).map(|p| p.0.clone()).collect(),
                rebased_from: None,
                run_id: None,
                approved_by: None,
                path_count: Some(delta.len()),
                branch_id: None,
            };
            if apply {
                let mut ops_v = serde_json::json!([{"op": "run.revert", "runId": run_id, "revisions": reverted}]);
                if selection!=RunSelection::All {ops_v[0]["selection"]=serde_json::json!(selection.label());}
                s.store_commit(&old, next_proj, &rc, actor, &ops_v, "main", None)?;
                s.remember_request(actor, "main", &tx_id, &req_payload, &rc)?;
            }
            Ok(rc)
        })
    }

    /// Atomic portable `project.json` materialization (temp sibling -> fsync -> rename -> record digest).
    pub fn materialize_portable_snapshot(
        &self,
        project_json_path: impl AsRef<Path>,
    ) -> OvpResult<String> {
        let path = project_json_path.as_ref();
        self.with_writer(|_| self.write_portable(path))
    }

    fn write_portable(&self, path: &Path) -> OvpResult<String> {
        let snap = self.shared_head("main")?;
        self.guard_disk(path, &snap)?;
        let version = self.data_version()?;
        let cached_digest = self
            .head_cache
            .borrow()
            .as_ref()
            .filter(|head| {
                head.project.revision == snap.revision
                    && head.version == version
                    && head.changes == self.conn.total_changes()
            })
            .map(|head| head.digest.clone());
        let digest = match cached_digest {
            Some(d) => d,
            None => digest_serialize(snap.as_ref())?,
        };
        let pretty = ovp_format::project_json(snap.as_ref())?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(io_err)?;
            }
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut tmp = tempfile::Builder::new()
            .prefix(".ovp-snapshot-")
            .tempfile_in(parent)
            .map_err(io_err)?;
        tmp.write_all(pretty.as_bytes()).map_err(io_err)?;
        #[cfg(test)]
        crash_at("before_flush");
        tmp.as_file().sync_all().map_err(io_err)?;
        #[cfg(test)]
        crash_at("after_flush");
        let publish = || -> OvpResult<()> {
            self.guard_disk(path, &snap)?;
            tmp.persist(path).map_err(|e| io_err(e.error))?;
            Ok(())
        };
        if snap.schema_version == ovp_format::V5_SCHEMA_VERSION
            && path.file_name() == Some(std::ffi::OsStr::new("project.json"))
        {
            ovp_format::segments::publish_bound(
                parent,
                &snap,
                &sha256_hex(pretty.as_bytes()),
                publish,
            )?;
        } else {
            publish()?;
        }
        #[cfg(test)]
        crash_at("after_rename");
        if let Some(parent) = path.parent() {
            if let Ok(dir) = File::open(parent) {
                let _ = dir.sync_all();
            }
        }
        self.record_materialization(&digest, &sha256_hex(pretty.as_bytes()))?;
        Ok(digest)
    }

    // Both hashes and the external-edit decision belong to one writer transaction.
    fn record_materialization(&self, digest: &str, bytes: &str) -> OvpResult<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO meta VALUES('last_materialized_digest',?1),('last_materialized_bytes',?2)",
            params![digest, bytes],
        ).map_err(db_err)?;
        self.conn
            .execute("DELETE FROM meta WHERE key='pending_external'", [])
            .map_err(db_err)?;
        Ok(())
    }

    /// Return the project and byte digests only for a file matching the
    /// current head but missing its publication record after a crash.
    fn guard_disk(&self, path: &Path, snap: &Project) -> OvpResult<Option<(String, String)>> {
        let raw = match ovp_format::read_document(path, ovp_format::PROJECT_LIMIT) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_err(e)),
        };
        // Hash every read, including the second check just before replacement.
        // Never trust mtime, size or file identity as a content comparison.
        let id = sha256_hex(&raw);
        let unchanged: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='last_materialized_bytes' AND value=?1)",
            [&id], |r| r.get(0)).map_err(db_err)?;
        if unchanged || self.acknowledged(&id)? {
            return Ok(None);
        }
        let parsed = std::str::from_utf8(&raw)
            .ok()
            .and_then(|s| parse_strict_json(s).ok());
        if let Some(value) = parsed {
            let digest = digest_json(&value)?;
            let prior = self.last_digest()?;
            if digest == prior {
                return Ok(None);
            }
            if digest == digest_serialize(snap)? {
                return Ok(Some((digest, id)));
            }
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO external_edits VALUES(?1,?2,?3)",
                params![id, raw, snap.revision],
            )
            .map_err(db_err)?;
        Err(OvpError::new(
            ErrorCode::RevisionConflict,
            format!("External project.json change {id}. File preserved. Review it before saving."),
        )
        .with_current_revision(snap.revision))
    }

    /// A journal commit may have outlived the editor's deferred disk write.
    /// Never replace a divergent file here. write_portable rechecks under the writer lock.
    pub fn portable_write_pending(&self, path: &Path) -> OvpResult<bool> {
        let head = self.shared_head("main")?;
        if head.revision == self.initial.revision {
            return Ok(false);
        }
        let last = self.last_digest()?;
        if last == digest_serialize(head.as_ref())? {
            return Ok(false);
        }
        let raw = match ovp_format::read_project_text(path) {
            Ok(s) => s,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => return Ok(false),
            Err(err) => return Err(io_err(err)),
        };
        Ok(parse_strict_json(&raw)
            .and_then(|v| digest_json(&v))
            .is_ok_and(|d| d == last))
    }

    pub fn ensure_portable_current(&self, path: &Path) -> OvpResult<()> {
        let snap = self.shared_head("main")?;
        if self.guard_disk(path, &snap)?.is_none() {
            return Ok(());
        }
        // A rename survived but SQLite rolled back its marker. Recheck both
        // under the writer lock before advancing the journal past this head.
        self.with_writer(|store| {
            let head = store.shared_head("main")?;
            if let Some((digest, bytes)) = store.guard_disk(path, &head)? {
                store.record_materialization(&digest, &bytes)?;
            }
            Ok(())
        })
    }

    pub fn check_external_divergence(
        &self,
        project_json_path: impl AsRef<Path>,
    ) -> OvpResult<ExternalSyncState> {
        let path = project_json_path.as_ref();
        let head = self.snapshot(None, "main")?;
        let head_digest = digest_serialize(&head)?;
        let last_mat: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key='last_materialized_digest'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if !path.exists() {
            return Ok(ExternalSyncState::NoFileOnDisk);
        }
        let raw = ovp_format::read_project_text(path).map_err(io_err)?;
        let disk_val = parse_strict_json(&raw)?;
        let disk_digest = digest_json(&disk_val)?;
        if disk_digest == head_digest {
            return Ok(ExternalSyncState::InSync);
        }
        if last_mat.as_deref() == Some(disk_digest.as_str()) {
            return Ok(ExternalSyncState::MaterializationPending);
        }
        Ok(ExternalSyncState::ExternalDivergence {
            disk_digest,
            expected_digest: last_mat.unwrap_or(head_digest),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_domain::compile_intent;
    use ovp_format::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn kit_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4")
    }

    fn base_project() -> Project {
        parse_dto(&std::fs::read_to_string(kit_root().join("fixture/project.json")).unwrap())
            .unwrap()
    }

    fn load_tx(rel: &str) -> Transaction {
        parse_dto(&std::fs::read_to_string(kit_root().join(rel)).unwrap()).unwrap()
    }

    #[test]
    fn retained_inputs_cover_a_private_relink_and_an_undone_lut_after_restart() {
        let root = TempDir::new().unwrap();
        let db = root.path().join("review.sqlite");
        let project = base_project();
        let original = &project.assets["roll"];
        let store = WorkspaceStore::open(&db, Some(&project)).unwrap();
        store.branch_create("alt", "main", "human", None).unwrap();
        let mut tx = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "alt".into(),
            base_revision: 0,
            transaction_id: "relocate".into(),
            description: "Relink private take".into(),
            operations: vec![Operation::AssetRelink {
                asset_id: "roll".into(),
                expected_hash: original.sha256.clone(),
                uri: "media/other%20take.mov".into(),
            }],
        };
        store.branch_commit("alt", &tx, "human").unwrap();
        tx.branch_id = "main".into();
        tx.transaction_id = "lut".into();
        tx.operations = vec![Operation::EffectPut {
            sequence_id: "main".into(),
            clip_id: "opening".into(),
            effect_id: "look".into(),
            index: 0,
            effect: Effect {
                effect_type: "color.lut".into(),
                version: "1.0.0".into(),
                enabled: false,
                params: BTreeMap::from([
                    ("lutPath".into(), serde_json::json!("contrast.cube")),
                    ("intensity".into(), serde_json::json!(1)),
                ]),
                package_hash: ovp_domain::validate::studio_package("color.lut"),
            },
        }];
        let added = store.direct_commit(&tx, "human").unwrap();
        store.step_history(false, added.revision, "human").unwrap();
        drop(store);
        let store = WorkspaceStore::open(&db, None).unwrap();
        assert_eq!(
            store.retained_inputs().unwrap(),
            BTreeSet::from([
                (original.uri.clone(), Some(original.sha256.clone())),
                (
                    "media/other%20take.mov".into(),
                    Some(original.sha256.clone())
                ),
                ("contrast.cube".into(), None),
            ])
        );
    }

    #[test]
    fn failed_first_open_leaves_no_journal_and_legacy_empty_journals_recover() {
        let dir = TempDir::new().unwrap();
        let db = dir.path().join("journal.sqlite");
        let mut bad = base_project();
        bad.main_sequence_id = "missing".into();
        assert!(WorkspaceStore::open(&db, None).is_err());
        assert!(WorkspaceStore::open(&db, Some(&bad)).is_err());
        assert!(!db.exists());
        Connection::open(&db)
            .unwrap()
            .execute_batch(SCHEMA_SQL)
            .unwrap();
        assert!(!WorkspaceStore::initialized(&db).unwrap());
        let base = base_project();
        drop(WorkspaceStore::open(&db, Some(&base)).unwrap());
        assert!(WorkspaceStore::initialized(&db).unwrap());
        assert_eq!(
            WorkspaceStore::open(&db, None)
                .unwrap()
                .snapshot(None, "main")
                .unwrap(),
            base
        );
        let broken = dir.path().join("partial.sqlite");
        let conn = Connection::open(&broken).unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON branches BEGIN SELECT RAISE(FAIL,'stop'); END;",
        )
        .unwrap();
        assert!(WorkspaceStore::open(&broken, Some(&base)).is_err());
        assert!(!WorkspaceStore::initialized(&broken).unwrap());
    }

    #[test]
    fn full_rehearsal_matches_python_digests_across_restart() {
        let reh: Value = serde_json::from_str(
            &std::fs::read_to_string(kit_root().join("evidence/rehearsal.json")).unwrap(),
        )
        .unwrap();
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("journal.sqlite");
        let p = base_project();
        let w = WorkspaceStore::open(&db, Some(&p)).unwrap();

        let compiled = compile_intent(
            &p,
            "opening96",
            &EditorialIntent::TrimLinked {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                edge: EditEdge::Tail,
                to_frame: Some(96),
                delta_frames: None,
                mode: None,
            },
            "main",
        )
        .unwrap();
        w.stage_proposal("first", "assistant", "assembly", &compiled.transaction)
            .unwrap();
        drop(w);

        // Reopen SQLite from disk!
        let w = WorkspaceStore::open(&db, None).unwrap();
        let pending = w.get_proposal("first", "main").unwrap();
        assert_eq!(
            pending.transaction_digest,
            reh["afterRestart"]["transactionDigest"].as_str().unwrap()
        );

        let r1 = w.review_proposal("first").unwrap();
        let a = w
            .decide_proposal(
                "first",
                r1.expected_revision,
                &r1.review_digest,
                "accept",
                "Use the shorter opening",
                "human",
            )
            .unwrap();
        assert_eq!(
            a.receipt.as_ref().unwrap().result_digest,
            reh["firstApproval"]["receipt"]["resultDigest"]
                .as_str()
                .unwrap()
        );

        w.stage_proposal(
            "light",
            "assistant",
            "look",
            &load_tx("examples/grade.json"),
        )
        .unwrap();
        let old_rev = w.review_proposal("light").unwrap();
        assert_eq!(
            old_rev.review_digest,
            reh["oldReview"]["reviewDigest"].as_str().unwrap()
        );

        let h = w
            .direct_commit(&load_tx("fixture/extend.json"), "human")
            .unwrap();
        assert_eq!(
            h.result_digest,
            reh["laterEdit"]["resultDigest"].as_str().unwrap()
        );

        // Stale approval MUST fail with STALE_REVIEW!
        let err = w
            .decide_proposal(
                "light",
                old_rev.expected_revision,
                &old_rev.review_digest,
                "accept",
                "Stale",
                "human",
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::StaleReview);

        // Fresh review at r2 matches Python reviewDigest byte-for-byte!
        let new_rev = w.review_proposal("light").unwrap();
        assert_eq!(
            new_rev.review_digest,
            reh["newReview"]["reviewDigest"].as_str().unwrap()
        );
        let b = w
            .decide_proposal(
                "light",
                new_rev.expected_revision,
                &new_rev.review_digest,
                "accept",
                "Checked the longer shot",
                "human",
            )
            .unwrap();
        assert_eq!(b.receipt.as_ref().unwrap().rebased_from, Some(1));
        assert_eq!(
            b.receipt.as_ref().unwrap().result_digest,
            reh["secondApproval"]["receipt"]["resultDigest"]
                .as_str()
                .unwrap()
        );

        // Selective revert of `look` leaves 120-frame human extension intact and matches Python digest!
        let rv = w.revert_run("look", 3, "human", true, None).unwrap();
        assert_eq!(
            rv.result_digest,
            reh["revert"]["resultDigest"].as_str().unwrap()
        );
        drop(w);

        let w = WorkspaceStore::open(&db, None).unwrap();
        let shot = &w.snapshot(None, "main").unwrap().sequences["main"].clips["opening"];
        assert_eq!(shot.length, 120);
        assert!(shot.effects.is_empty());

        // Atomic portable snapshot materialization + external divergence detection
        let proj_file = tmp.path().join("project.json");
        w.materialize_portable_snapshot(&proj_file).unwrap();
        assert_eq!(
            w.check_external_divergence(&proj_file).unwrap(),
            ExternalSyncState::InSync
        );
        let mut modified: Value =
            parse_strict_json(&std::fs::read_to_string(&proj_file).unwrap()).unwrap();
        modified["name"] = serde_json::json!("Edited externally");
        std::fs::write(&proj_file, serde_json::to_string_pretty(&modified).unwrap()).unwrap();
        assert!(matches!(
            w.check_external_divergence(&proj_file).unwrap(),
            ExternalSyncState::ExternalDivergence { .. }
        ));
    }

    #[test]
    fn smart_order_revert_semantic_guard_and_private_branches() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("journal.sqlite");
        let w = WorkspaceStore::open(&db, Some(&base_project())).unwrap();

        // 1. Smart effectOrder revert preserves later human core.crop!
        w.direct_commit(&load_tx("fixture/trim.json"), "human")
            .unwrap();
        w.stage_proposal("g1", "agent", "look", &load_tx("examples/grade.json"))
            .unwrap();
        let rv = w.review_proposal("g1").unwrap();
        w.decide_proposal(
            "g1",
            rv.expected_revision,
            &rv.review_digest,
            "accept",
            "Apply exposure",
            "human",
        )
        .unwrap();
        let crop_tx = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "main".into(),
            base_revision: 2,
            transaction_id: "addcrop".into(),
            description: "Add crop".into(),
            operations: vec![Operation::EffectPut {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                effect_id: "framecrop".into(),
                index: 1,
                effect: Effect {
                    effect_type: "core.crop".into(),
                    version: "1.0.0".into(),
                    enabled: true,
                    params: BTreeMap::from([
                        ("left".into(), serde_json::json!(0.05)),
                        ("right".into(), serde_json::json!(0.05)),
                        ("top".into(), serde_json::json!(0.0)),
                        ("bottom".into(), serde_json::json!(0.0)),
                    ]),
                    package_hash: None,
                },
            }],
        };
        w.direct_commit(&crop_tx, "human").unwrap();
        w.revert_run("look", 3, "human", true, Some("undo_look"))
            .unwrap();
        // Idempotent retry returns identical receipt
        let retry = w
            .revert_run("look", 3, "human", true, Some("undo_look"))
            .unwrap();
        assert_eq!(retry.revision, 4);
        let c = &w.snapshot(None, "main").unwrap().sequences["main"].clips["opening"];
        assert_eq!(c.effect_order, vec!["framecrop"]);

        // 2. Semantic guard blocks reverting a head trim underneath later clip keyframes
        let head_tx = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "main".into(),
            base_revision: 4,
            transaction_id: "head24".into(),
            description: "Trim head".into(),
            operations: vec![Operation::ClipTrim {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                edge: EditEdge::Head,
                to: Some(24),
                delta: None,
                mode: EditMode::Place,
            }],
        };
        w.stage_proposal("h1", "agent", "cut_run", &head_tx)
            .unwrap();
        let rh = w.review_proposal("h1").unwrap();
        w.decide_proposal(
            "h1",
            rh.expected_revision,
            &rh.review_digest,
            "accept",
            "Head trim",
            "human",
        )
        .unwrap();
        let mut hgrade = load_tx("examples/grade.json");
        hgrade.base_revision = 5;
        hgrade.transaction_id = "human_grade".into();
        w.direct_commit(&hgrade, "human").unwrap();
        let err = w.revert_run("cut_run", 6, "human", true, None).unwrap_err();
        assert_eq!(err.code, ErrorCode::RevertConflict);

        // 3. Multi-edit private branch + compare survives restart
        w.branch_create("alt", "main", "assistant", Some("alt_run"))
            .unwrap();
        let b1 = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "alt".into(),
            base_revision: 6,
            transaction_id: "alt_rename".into(),
            description: "Rename on branch".into(),
            operations: vec![Operation::ProjectRename {
                name: "Alt Cut".into(),
            }],
        };
        let r_b1 = w.branch_commit("alt", &b1, "assistant").unwrap();
        assert_eq!(r_b1.revision, 7);
        assert_eq!(w.snapshot(None, "main").unwrap().revision, 6);
        let cmp = w.branch_compare("alt", "main").unwrap();
        assert_eq!(cmp.path_count, 1);
    }

    #[test]
    fn private_commit_does_not_invalidate_main_review() {
        let tmp = TempDir::new().unwrap();
        let w =
            WorkspaceStore::open(tmp.path().join("review.sqlite"), Some(&base_project())).unwrap();
        let mut tx = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "main".into(),
            base_revision: 0,
            transaction_id: "rename".into(),
            description: "Rename title".into(),
            operations: vec![Operation::ProjectRename {
                name: "Reviewed".into(),
            }],
        };
        w.stage_proposal("first", "assistant", "assembly", &tx)
            .unwrap();
        let review = w.review_proposal("first").unwrap();
        w.branch_create("private", "main", "assistant", None)
            .unwrap();
        tx.branch_id = "private".into();
        tx.transaction_id = "private_rename".into();
        w.branch_commit("private", &tx, "assistant").unwrap();
        let accepted = w
            .decide_proposal("first", 0, &review.review_digest, "accept", "ok", "human")
            .unwrap();
        let current = w.snapshot(None, "main").unwrap();
        assert_eq!(current.revision, 2);
        assert_eq!(
            accepted.receipt.unwrap().result_digest,
            digest_serialize(&current).unwrap()
        );
    }

    #[test]
    fn p3_branch_squash_cherry_pick_and_wal_concurrency_fault_soak() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("soak.sqlite");
        let proj_json = tmp.path().join("project.json");
        let p = base_project();
        let w = WorkspaceStore::open(&db, Some(&p)).unwrap();
        w.materialize_portable_snapshot(&proj_json).unwrap();
        assert_eq!(
            w.check_external_divergence(&proj_json).unwrap(),
            ExternalSyncState::InSync
        );

        // 1. Multi-commit branch squash & cherry-pick merge via human-reviewed proposal
        w.branch_create("director_pass", "main", "assistant", Some("dir_run"))
            .unwrap();
        let c1 = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "director_pass".into(),
            base_revision: 0,
            transaction_id: "dp_1".into(),
            description: "Rename title".into(),
            operations: vec![Operation::ProjectRename {
                name: "Director Cut".into(),
            }],
        };
        let r1 = w.branch_commit("director_pass", &c1, "assistant").unwrap();
        let c2 = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "director_pass".into(),
            base_revision: r1.revision,
            transaction_id: "dp_2".into(),
            description: "Add scene marker".into(),
            operations: vec![Operation::MarkerPut {
                sequence_id: "main".into(),
                marker_id: "m_act1".into(),
                marker: Marker {
                    label: "Act I".into(),
                    kind: MarkerKind::Scene,
                    frame: 24,
                    length: 0,
                },
            }],
        };
        let r2 = w.branch_commit("director_pass", &c2, "assistant").unwrap();

        // Cherry-pick ONLY commit r2 (scene marker) onto main as a reviewed proposal!
        let cp = w
            .branch_stage_merge(
                "director_pass",
                "main",
                BranchMergeMode::CherryPick(vec![r2.revision]),
                "p_cp_marker",
                "assistant",
                "run_cp",
            )
            .unwrap();
        assert_eq!(cp.commit_revisions, vec![r2.revision]);
        assert_eq!(cp.operation_count, 1);
        let rv_cp = w.review_proposal("p_cp_marker").unwrap();
        w.decide_proposal(
            "p_cp_marker",
            rv_cp.expected_revision,
            &rv_cp.review_digest,
            "accept",
            "Cherry-picked marker",
            "human",
        )
        .unwrap();
        let main_after_cp = w.snapshot(None, "main").unwrap();
        assert!(main_after_cp.sequences["main"]
            .markers
            .contains_key("m_act1"));
        assert_ne!(main_after_cp.name, "Director Cut");

        // Now squash the rename commit onto main (staging a clean squash of a second branch)
        w.branch_create("polish_br", "main", "assistant", Some("pol_run"))
            .unwrap();
        let br_base = w.snapshot(None, "polish_br").unwrap().revision;
        let b_a = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "polish_br".into(),
            base_revision: br_base,
            transaction_id: "pol_1".into(),
            description: "Rename polish".into(),
            operations: vec![Operation::ProjectRename {
                name: "Final Polish".into(),
            }],
        };
        let r_a = w.branch_commit("polish_br", &b_a, "assistant").unwrap();
        let b_b = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "polish_br".into(),
            base_revision: r_a.revision,
            transaction_id: "pol_2".into(),
            description: "Second marker".into(),
            operations: vec![Operation::MarkerPut {
                sequence_id: "main".into(),
                marker_id: "m_act2".into(),
                marker: Marker {
                    label: "Act II".into(),
                    kind: MarkerKind::Chapter,
                    frame: 72,
                    length: 0,
                },
            }],
        };
        let _ = w.branch_commit("polish_br", &b_b, "assistant").unwrap();
        let sq = w
            .branch_stage_merge(
                "polish_br",
                "main",
                BranchMergeMode::Squash,
                "p_squash_pol",
                "assistant",
                "run_sq",
            )
            .unwrap();
        assert_eq!(sq.commit_revisions.len(), 2);
        assert_eq!(sq.operation_count, 2);
        let rv_sq = w.review_proposal("p_squash_pol").unwrap();
        w.decide_proposal(
            "p_squash_pol",
            rv_sq.expected_revision,
            &rv_sq.review_digest,
            "accept",
            "Approved squash",
            "human",
        )
        .unwrap();
        assert_eq!(w.get_branch_row("polish_br").unwrap().status, "merged");
        let main_sq = w.snapshot(None, "main").unwrap();
        assert_eq!(main_sq.name, "Final Polish");
        assert!(main_sq.sequences["main"].markers.contains_key("m_act2"));

        // 2. Multi-connection SQLite WAL contention & idempotency soak (24 competing writers)
        let db_arc = std::sync::Arc::new(db.clone());
        let mut handles = Vec::new();
        for tid in 0..8usize {
            let db_p = db_arc.clone();
            handles.push(std::thread::spawn(move || {
                let conn = WorkspaceStore::open(db_p.as_ref(), None).unwrap();
                let mut committed = 0usize;
                for iter in 0..3usize {
                    loop {
                        let head = conn.snapshot(None, "main").unwrap();
                        let tx = Transaction {
                            api_version: SCHEMA_VERSION.into(),
                            project_id: "film".into(),
                            branch_id: "main".into(),
                            base_revision: head.revision,
                            transaction_id: format!("soak_{tid}_{iter}"),
                            description: format!("Soak {tid}/{iter}"),
                            operations: vec![Operation::MarkerPut {
                                sequence_id: "main".into(),
                                marker_id: format!("mk_{tid}_{iter}"),
                                marker: Marker {
                                    label: format!("T{tid}-{iter}"),
                                    kind: MarkerKind::Note,
                                    frame: (tid * 3 + iter) as i64,
                                    length: 0,
                                },
                            }],
                        };
                        match conn.direct_commit(&tx, "human") {
                            Ok(rc) => {
                                // Idempotent replay MUST return identical receipt
                                let replay = conn.direct_commit(&tx, "human").unwrap();
                                assert_eq!(replay.revision, rc.revision);
                                committed += 1;
                                break;
                            }
                            Err(e) if e.code == ErrorCode::RevisionConflict => continue,
                            Err(e) => panic!("unexpected soak error: {e}"),
                        }
                    }
                }
                committed
            }));
        }
        let total: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
        assert_eq!(
            total, 24,
            "zero silent lost edits across 24 competing WAL commits"
        );

        // 3. Reopen cleanly from WAL without flushing portable JSON, verify all 24 markers survived
        drop(w);
        let reopened = WorkspaceStore::open(&db, None).unwrap();
        let final_snap = reopened.snapshot(None, "main").unwrap();
        for tid in 0..8usize {
            for iter in 0..3usize {
                assert!(final_snap.sequences["main"]
                    .markers
                    .contains_key(&format!("mk_{tid}_{iter}")));
            }
        }
        // Detect simulated external modification to project.json
        std::fs::write(&proj_json, r#"{"tampered":true}"#).unwrap();
        assert!(matches!(
            reopened.check_external_divergence(&proj_json).unwrap(),
            ExternalSyncState::ExternalDivergence { .. }
        ));
    }

    #[test]
    fn slider_precision_survives_journal_replay_and_redo() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("journal.sqlite");
        let store = WorkspaceStore::open(&db, Some(&base_project())).unwrap();
        let mut tx = load_tx("examples/grade.json");
        tx.base_revision = 0;
        // A computed slider step. Rounding it by one ULP while decoding the
        // patch changes the canonical digest, blocking the next project open.
        let value = 0.15_f64 + 0.8;
        let Operation::EffectPut { effect, .. } = &mut tx.operations[0] else {
            unreachable!()
        };
        effect.params.insert("stops".into(), Value::from(value));
        let receipt = store.direct_commit(&tx, "human").unwrap();
        drop(store);

        let store = WorkspaceStore::open(&db, None).unwrap();
        let project = store.snapshot(None, "main").unwrap();
        assert_eq!(digest_serialize(&project).unwrap(), receipt.result_digest);
        store.step_history(false, 1, "human").unwrap();
        store.step_history(true, 2, "human").unwrap();
        drop(store);
        let store = WorkspaceStore::open(&db, None).unwrap();
        let project = store.snapshot(None, "main").unwrap();
        let stops = &project.sequences["main"].clips["opening"].effects["light"].params["stops"];
        assert_eq!(stops.as_f64(), Some(value));
    }

    #[test]
    fn selective_revert_integral_float_after_image_matches() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("journal.sqlite");
        let mut initial = base_project();
        // Audio lane so TrackMix (typed f64 gain/pan) validates.
        initial.sequences.get_mut("main").unwrap().tracks.insert(
            "a".into(),
            Track {
                name: "A".into(),
                kind: TrackKind::Audio,
                locked: false,
                enabled: true,
                mix: Some(TrackMix {
                    gain_db: 0.0,
                    pan: 0.0,
                }),
                extensions: None,
            },
        );
        initial
            .sequences
            .get_mut("main")
            .unwrap()
            .track_order
            .push("a".into());
        let w = WorkspaceStore::open(&db, Some(&initial)).unwrap();
        // Agent run sets an integral float gain (1.0); canonical patches store it as `1`.
        let mix_tx = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "main".into(),
            base_revision: 0,
            transaction_id: "mix1".into(),
            description: "integral float gain".into(),
            operations: vec![Operation::TrackMix {
                sequence_id: "main".into(),
                track_id: "a".into(),
                gain_db: 1.0,
                pan: 0.0,
            }],
        };
        w.stage_proposal("mix_prop", "assistant", "mixrun", &mix_tx)
            .unwrap();
        let rv = w.review_proposal("mix_prop").unwrap();
        w.decide_proposal(
            "mix_prop",
            rv.expected_revision,
            &rv.review_digest,
            "accept",
            "ok",
            "human",
        )
        .unwrap();
        // Unrelated later human edit on a disjoint path.
        let head = w.snapshot(None, "main").unwrap().revision;
        let marker_tx = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "main".into(),
            base_revision: head,
            transaction_id: "human_mk".into(),
            description: "human marker".into(),
            operations: vec![Operation::MarkerPut {
                sequence_id: "main".into(),
                marker_id: "m_later".into(),
                marker: Marker {
                    label: "L".into(),
                    kind: MarkerKind::Note,
                    frame: 5,
                    length: 0,
                },
            }],
        };
        w.direct_commit(&marker_tx, "human").unwrap();
        let head2 = w.snapshot(None, "main").unwrap().revision;
        // Stored canonical patch holds int `1` while the live snapshot holds `1.0`;
        // strict `!=` would report a conflict here, json_equal must not.
        let rc = w
            .revert_run("mixrun", head2, "human", true, Some("undo_mix"))
            .unwrap();
        let snap = w.snapshot(None, "main").unwrap();
        assert_eq!(snap.sequences["main"].tracks["a"].mix.unwrap().gain_db, 0.0);
        assert!(snap.sequences["main"].markers.contains_key("m_later"));
        assert_eq!(rc.revision, snap.revision);
    }

    #[test]
    fn portable_save_preserves_external_bytes() {
        let tmp = TempDir::new().unwrap();
        let store =
            WorkspaceStore::open(tmp.path().join("journal.sqlite"), Some(&base_project())).unwrap();
        let path = tmp.path().join("project.json");
        store.materialize_portable_snapshot(&path).unwrap();
        for bytes in [b"{".as_slice(), b"{\"name\":\"external\"}".as_slice()] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(
                store.materialize_portable_snapshot(&path).unwrap_err().code,
                ErrorCode::RevisionConflict
            );
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn history_steps_are_isolated_to_a_cut_and_stop_at_its_fork() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("cuts.sqlite");
        let base = base_project();
        let store = WorkspaceStore::open(&path, Some(&base)).unwrap();
        let mut tx = load_tx("fixture/trim.json");
        store.direct_commit(&tx, "human").unwrap();
        store
            .branch_create("portrait", "main", "human", None)
            .unwrap();
        assert_eq!(
            store
                .step_branch_history("portrait", false, 1, "human")
                .unwrap_err()
                .code,
            ErrorCode::NoUndo
        );
        tx.branch_id = "portrait".into();
        tx.base_revision = 1;
        tx.transaction_id = "rename_vertical".into();
        tx.operations = vec![Operation::ProjectRename {
            name: "Vertical".into(),
        }];
        store.branch_commit("portrait", &tx, "human").unwrap();
        store.step_history(false, 1, "human").unwrap();
        assert_eq!(
            store
                .step_branch_history("portrait", false, 1, "human")
                .unwrap_err()
                .code,
            ErrorCode::RevisionConflict
        );
        let r = store
            .step_branch_history("portrait", false, 2, "human")
            .unwrap();
        assert_eq!(r.branch_id.as_deref(), Some("portrait"));
        assert_eq!(store.snapshot(None, "portrait").unwrap().name, base.name);
        assert_eq!(
            store
                .step_branch_history("portrait", false, 4, "human")
                .unwrap_err()
                .code,
            ErrorCode::NoUndo
        );
        drop(store);
        let store = WorkspaceStore::open(&path, None).unwrap();
        store
            .step_branch_history("portrait", true, 4, "human")
            .unwrap();
        assert_eq!(store.snapshot(None, "portrait").unwrap().name, "Vertical");
        assert_eq!(store.snapshot(None, "main").unwrap().name, base.name);
        store.step_history(true, 3, "human").unwrap();
        assert_eq!(
            store.branch_compare("portrait", "main").unwrap().path_count,
            1
        );
        store
            .branch_stage_merge(
                "portrait",
                "main",
                BranchMergeMode::Squash,
                "merge_after_steps",
                "human",
                "test_merge",
            )
            .unwrap();
    }

    #[test]
    fn history_steps_survive_restart_and_invalidate_redo_on_edit() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("history.sqlite");
        let base = base_project();
        let mut tx = load_tx("fixture/trim.json");
        let store = WorkspaceStore::open(&path, Some(&base)).unwrap();
        let rename = |store: &WorkspaceStore, tx: &mut Transaction, rev: i64| {
            tx.transaction_id = format!("rename_{rev}");
            tx.base_revision = rev;
            tx.operations = vec![Operation::ClipRename {
                sequence_id: "main".into(),
                clip_id: "opening".into(),
                name: format!("Cut {rev}"),
            }];
            store.direct_commit(tx, "human").unwrap();
        };
        for rev in 0..4 {
            rename(&store, &mut tx, rev);
        }
        store.step_history(false, 4, "human").unwrap();
        let name = |s: &WorkspaceStore| {
            s.snapshot(None, "main").unwrap().sequences["main"].clips["opening"]
                .name
                .clone()
        };
        assert_eq!(name(&store), "Cut 2");
        drop(store);
        let store = WorkspaceStore::open(&path, None).unwrap();
        store.step_history(false, 5, "human").unwrap();
        assert_eq!(name(&store), "Cut 1");
        store.step_history(true, 6, "human").unwrap();
        assert_eq!(name(&store), "Cut 2");
        store.step_history(true, 7, "human").unwrap();
        assert_eq!(name(&store), "Cut 3");
        store.step_history(false, 8, "human").unwrap();
        rename(&store, &mut tx, 9);
        assert_eq!(
            store.step_history(true, 10, "human").unwrap_err().code,
            ErrorCode::NoUndo
        );
    }

    #[test]
    fn legacy_journal_requires_matching_document() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("journal.sqlite");
        let mut project = base_project();
        let store = WorkspaceStore::open(&db, Some(&project)).unwrap();
        assert!(WorkspaceStore::matches_legacy_document(&db, &project).unwrap());
        store
            .materialize_portable_snapshot(tmp.path().join("project.json"))
            .unwrap();
        assert!(WorkspaceStore::matches_legacy_document(&db, &project).unwrap());
        project.name.push_str(" other");
        assert!(!WorkspaceStore::matches_legacy_document(&db, &project).unwrap());
    }

    #[test]
    fn history_choice_is_durable_and_archive_is_readable() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("history.sqlite");
        let base = base_project();
        let store = WorkspaceStore::open(&db, Some(&base)).unwrap();
        assert!(!store.storage_required((2_i64 << 30) - 1).unwrap());
        assert!(store.storage_required(2_i64 << 30).unwrap());
        let copy = store.choose_storage(true).unwrap().unwrap();
        assert!(store.storage_required(4_i64 << 30).unwrap());
        assert_eq!(
            WorkspaceStore::open(copy, None)
                .unwrap()
                .snapshot(None, "main")
                .unwrap(),
            base
        );
        drop(store);
        assert!(!WorkspaceStore::open(&db, None)
            .unwrap()
            .storage_required(2_i64 << 30)
            .unwrap());
    }

    #[test]
    fn cached_head_observes_foreign_changes_and_never_publishes_a_rollback() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("journal.sqlite");
        let base = base_project();
        let w = WorkspaceStore::open(&db, Some(&base)).unwrap();
        let tx: Transaction =
            parse_dto(&fs::read_to_string(kit_root().join("fixture/trim.json")).unwrap()).unwrap();
        let mut draft = ProjectReducer::new(base.clone(), "main").unwrap();
        let receipt = draft.submit(&tx, "human", false, Some(1)).unwrap();
        let aborted: OvpResult<()> = w.with_writer(|store| {
            store.store_commit(
                &base,
                draft.project,
                &receipt,
                "human",
                &serde_json::json!([]),
                "main",
                None,
            )?;
            Err(OvpError::new(ErrorCode::IoFailure, "abort before commit"))
        });
        assert!(aborted.is_err());
        assert_eq!(w.snapshot(None, "main").unwrap(), base);
        let other = WorkspaceStore::open(&db, None).unwrap();
        let mut new_tx = tx.clone();
        new_tx.operations = vec![Operation::ClipRename {
            sequence_id: "main".into(),
            clip_id: "opening".into(),
            name: "External".into(),
        }];
        other.direct_commit(&new_tx, "human").unwrap();
        assert_eq!(
            w.snapshot(None, "main").unwrap().sequences["main"].clips["opening"].name,
            "External"
        );
        other
            .conn
            .execute("UPDATE commits SET patches='[]' WHERE rev=1", [])
            .unwrap();
        assert_eq!(
            w.snapshot(None, "main").unwrap_err().code,
            ErrorCode::HashMismatch
        );
    }

    #[test]
    fn snapshot_uses_verified_checkpoint_with_corrupt_fallback() {
        use rusqlite::params;
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("journal.sqlite");
        let w = WorkspaceStore::open(&db, Some(&base_project())).unwrap();
        for i in 0..2 {
            let head = w.snapshot(None, "main").unwrap().revision;
            let tx = Transaction {
                api_version: SCHEMA_VERSION.into(),
                project_id: "film".into(),
                branch_id: "main".into(),
                base_revision: head,
                transaction_id: format!("mk{i}"),
                description: "marker".into(),
                operations: vec![Operation::MarkerPut {
                    sequence_id: "main".into(),
                    marker_id: format!("m{i}"),
                    marker: Marker {
                        label: format!("M{i}"),
                        kind: MarkerKind::Note,
                        frame: i as i64,
                        length: 0,
                    },
                }],
            };
            w.direct_commit(&tx, "human").unwrap();
        }
        let head_snap = w.snapshot(None, "main").unwrap();
        let head_rev = head_snap.revision;
        let body = canonical_serialize(&head_snap).unwrap();
        w.conn
            .execute(
                "INSERT OR REPLACE INTO checkpoints VALUES(?1,'main',?2)",
                params![head_rev, body],
            )
            .unwrap();
        // Checkpoint serves the head snapshot.
        assert_eq!(w.snapshot(None, "main").unwrap().revision, head_rev);
        // Corrupt body (valid JSON, wrong digest) falls back to full replay.
        w.conn
            .execute(
                "UPDATE checkpoints SET body='{\"tampered\":true}' WHERE rev=?1",
                params![head_rev],
            )
            .unwrap();
        let replayed = w.snapshot(None, "main").unwrap();
        assert_eq!(replayed.revision, head_rev);
        assert!(replayed.sequences["main"].markers.contains_key("m1"));
        // Restore the valid checkpoint, drop older commits, then the head must still
        // load from the checkpoint alone (no O(history) read beyond it).
        w.conn
            .execute(
                "UPDATE checkpoints SET body=?1 WHERE rev=?2",
                params![body, head_rev],
            )
            .unwrap();
        w.conn
            .execute("DELETE FROM commits WHERE rev < ?1", params![head_rev])
            .unwrap();
        let from_ckpt = w.snapshot(None, "main").unwrap();
        assert_eq!(from_ckpt.revision, head_rev);
        assert!(from_ckpt.sequences["main"].markers.contains_key("m1"));
    }

    #[test]
    fn branch_merge_from_snapshots_conforms_a_populated_cut_once() {
        let mut project = base_project();
        project.schema_version = V5_SCHEMA_VERSION.into();
        let old = &project.sequences["main"];
        let op = Operation::SequenceConform {
            sequence_id: "main".into(),
            fps: ovp_time::Rational::new(2 * i128::from(old.fps.n), i128::from(old.fps.d))
                .unwrap()
                .to_wire_nonneg()
                .unwrap(),
            width: 1080,
            height: 1920,
        };
        let mut target = project.clone();
        ovp_domain::apply_operation(&mut target, &op).unwrap();
        let ops = merge::commands_for(&project, &target).unwrap();
        assert_eq!(ops, vec![op]);
        let tmp = TempDir::new().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("db"), Some(&project)).unwrap();
        let mut tx = load_tx("fixture/trim.json");
        tx.api_version = project.schema_version;
        tx.operations = ops;
        store.direct_commit(&tx, "human").unwrap();
        let restored = store.snapshot(None, "main").unwrap();
        assert_eq!(restored.sequences, target.sequences);
    }

    #[test]
    fn alternate_and_its_first_edit_are_published_together() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("db");
        let w = WorkspaceStore::open(&db, Some(&base_project())).unwrap();
        let mut tx = load_tx("fixture/trim.json");
        tx.branch_id = "portrait".into();
        let mut bad = tx.clone();
        bad.operations.push(Operation::ProjectRename {
            name: String::new(),
        });
        assert!(w.branch_create_with_commit("main", &bad, "human").is_err());
        assert_eq!(w.branches().unwrap().len(), 1);
        let mut stale = tx.clone();
        stale.base_revision += 1;
        assert_eq!(
            w.branch_create_with_commit("main", &stale, "human")
                .unwrap_err()
                .code,
            ErrorCode::RevisionConflict
        );
        assert!(w.snapshot(None, "portrait").is_err());
        let receipt = w.branch_create_with_commit("main", &tx, "human").unwrap();
        assert_eq!(receipt.revision, 1);
        assert_eq!(
            w.branch_create_with_commit("main", &tx, "human")
                .unwrap_err()
                .code,
            ErrorCode::IdReuse
        );
        drop(w);
        let reopened = WorkspaceStore::open(&db, None).unwrap();
        assert_eq!(reopened.snapshot(None, "main").unwrap(), base_project());
        let head = reopened.snapshot(None, "portrait").unwrap();
        assert_eq!(head.revision, 1);
        assert_eq!(head.sequences["main"].clips["opening"].length, 96);
    }

    #[test]
    fn large_edit_after_undo_merges_exactly_once_and_can_be_undone() {
        let mut base = base_project();
        base.schema_version = V5_SCHEMA_VERSION.into();
        let seq = base.sequences.get_mut("main").unwrap();
        let mut clip = seq.clips.remove("opening").unwrap();
        clip.length = 12;
        for i in 0..620 {
            clip.start = i * 12;
            seq.clips.insert(format!("clip_{i}"), clip.clone());
        }
        let tmp = TempDir::new().unwrap();
        let store = WorkspaceStore::open(tmp.path().join("db"), Some(&base)).unwrap();
        store
            .branch_create("alternate", "main", "human", None)
            .unwrap();
        let mut tx = load_tx("fixture/trim.json");
        tx.api_version = base.schema_version.clone();
        tx.branch_id = "alternate".into();
        tx.operations = (0..620)
            .map(|i| Operation::ClipRename {
                sequence_id: "main".into(),
                clip_id: format!("clip_{i}"),
                name: format!("Shot {i}"),
            })
            .collect();
        let edited = store.branch_commit("alternate", &tx, "human").unwrap();
        tx.base_revision = edited.revision;
        tx.transaction_id = "discarded_title".into();
        tx.operations = vec![Operation::ProjectRename {
            name: "Discard me".into(),
        }];
        tx.operations
            .extend((0..620).map(|i| Operation::ClipEnable {
                sequence_id: "main".into(),
                clip_id: format!("clip_{i}"),
                enabled: false,
            }));
        let renamed = store.branch_commit("alternate", &tx, "human").unwrap();
        // Replaying both revisions verbatim would need 1,241 operations.
        let initial = store
            .branch_stage_merge(
                "alternate",
                "main",
                BranchMergeMode::Squash,
                "before_undo",
                "human",
                "initial_run",
            )
            .unwrap();
        assert!(initial.operation_count <= 1000);
        store
            .step_branch_history("alternate", false, renamed.revision, "human")
            .unwrap();
        let desired = store.snapshot(None, "alternate").unwrap();
        assert_eq!(desired.name, base.name);
        let staged = store
            .branch_stage_merge(
                "alternate",
                "main",
                BranchMergeMode::Squash,
                "review_large",
                "human",
                "large_run",
            )
            .unwrap();
        assert!(staged.operation_count <= 1000);
        let proposal = store
            .get_proposal_transaction("review_large", "main")
            .unwrap();
        ovp_domain::reducer::validate_transaction_value(&serde_json::to_value(proposal).unwrap())
            .unwrap();
        assert_eq!(store.snapshot(None, "main").unwrap(), base);
        let review = store.review_proposal("review_large").unwrap();
        store
            .decide_proposal(
                "review_large",
                review.expected_revision,
                &review.review_digest,
                "accept",
                "reviewed",
                "human",
            )
            .unwrap();
        let main = store.snapshot(None, "main").unwrap();
        assert_eq!(main.sequences, desired.sequences);
        assert_eq!(main.name, base.name);
        store.step_history(false, main.revision, "human").unwrap();
        assert_eq!(
            store.snapshot(None, "main").unwrap().sequences,
            base.sequences
        );
    }

    #[test]
    fn branch_squash_preserves_concurrent_main_changes() {
        let tmp = TempDir::new().unwrap();
        let w = WorkspaceStore::open(tmp.path().join("db"), Some(&base_project())).unwrap();
        w.branch_create("draft", "main", "human", None).unwrap();
        let mut tx = load_tx("fixture/trim.json");
        tx.branch_id = "draft".into();
        tx.operations = vec![Operation::ProjectRename {
            name: "Private title".into(),
        }];
        w.branch_commit("draft", &tx, "human").unwrap();
        tx.branch_id = "main".into();
        assert_eq!(
            w.stage_proposal("direct", "human", "test", &tx)
                .unwrap_err()
                .code,
            ErrorCode::Scope
        );
        tx.transaction_id = "main_title".into();
        tx.operations = vec![Operation::ProjectRename {
            name: "New title".into(),
        }];
        w.direct_commit(&tx, "human").unwrap();
        for mode in [
            BranchMergeMode::Squash,
            BranchMergeMode::CherryPick(vec![1]),
        ] {
            let blocked = w
                .branch_stage_merge("draft", "main", mode, "proposed", "human", "draft_title")
                .unwrap_err();
            assert_eq!(blocked.code, ErrorCode::RevisionConflict);
            assert!(blocked.message.contains("/name"));
        }
        assert!(w.list_proposals("main").unwrap().is_empty());
        assert_eq!(w.snapshot(None, "main").unwrap().name, "New title");
    }

    #[test]
    fn nested_branch_squash_selects_unmerged_ancestry_and_caps_tx_id() {
        let tmp = TempDir::new().unwrap();
        let db = tmp.path().join("journal.sqlite");
        let w = WorkspaceStore::open(&db, Some(&base_project())).unwrap();
        w.branch_create("a", "main", "assistant", Some("run_a"))
            .unwrap();
        let mk_tx = |branch: &str, base: i64, tx_id: &str, op: Operation| Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: branch.into(),
            base_revision: base,
            transaction_id: tx_id.into(),
            description: tx_id.into(),
            operations: vec![op],
        };
        let r1 = w
            .branch_commit(
                "a",
                &mk_tx("a", 0, "a1", Operation::ProjectRename { name: "A".into() }),
                "assistant",
            )
            .unwrap()
            .revision;
        let r2 = w
            .branch_commit(
                "a",
                &mk_tx(
                    "a",
                    r1,
                    "a2",
                    Operation::MarkerPut {
                        sequence_id: "main".into(),
                        marker_id: "m_a".into(),
                        marker: Marker {
                            label: "A".into(),
                            kind: MarkerKind::Note,
                            frame: 1,
                            length: 0,
                        },
                    },
                ),
                "assistant",
            )
            .unwrap()
            .revision;
        w.branch_create("b", "a", "assistant", Some("run_b"))
            .unwrap();
        let r3 = w
            .branch_commit(
                "b",
                &mk_tx("b", r2, "b1", Operation::ProjectRename { name: "B".into() }),
                "assistant",
            )
            .unwrap()
            .revision;
        let r4 = w
            .branch_commit(
                "b",
                &mk_tx(
                    "b",
                    r3,
                    "b2",
                    Operation::MarkerPut {
                        sequence_id: "main".into(),
                        marker_id: "m_b".into(),
                        marker: Marker {
                            label: "B".into(),
                            kind: MarkerKind::Note,
                            frame: 2,
                            length: 0,
                        },
                    },
                ),
                "assistant",
            )
            .unwrap()
            .revision;
        // 80-char proposal id: merged tx id must stay a valid capped id, deterministically.
        let pid = format!("p{}", "x".repeat(79));
        assert!(ovp_format::is_valid_id(&pid));
        let staged = w
            .branch_stage_merge(
                "b",
                "main",
                BranchMergeMode::Squash,
                &pid,
                "assistant",
                "run_sq",
            )
            .unwrap();
        assert_eq!(staged.commit_revisions, vec![r1, r2, r3, r4]);
        assert_eq!(staged.operation_count, 4);
        let stored_tx = w.get_proposal_transaction(&pid, "main").unwrap();
        assert!(stored_tx.transaction_id.len() <= 80);
        assert!(ovp_format::is_valid_id(&stored_tx.transaction_id));
        assert_eq!(stored_tx.transaction_id, merge_tx_id(&pid));

        let rv = w.review_proposal(&pid).unwrap();
        w.decide_proposal(
            &pid,
            rv.expected_revision,
            &rv.review_digest,
            "accept",
            "ok",
            "human",
        )
        .unwrap();
        let main = w.snapshot(None, "main").unwrap();
        assert_eq!(main.name, "B");
        assert!(main.sequences["main"].markers.contains_key("m_a"));
        assert!(main.sequences["main"].markers.contains_key("m_b"));
    }
}
