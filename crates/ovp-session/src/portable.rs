//! A desktop edit is durable in SQLite before it reaches this queue. One
//! writer per editor coalesces only the replaceable portable representation.
use super::*;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Status {
    first: Option<Instant>,
    last: Option<Instant>,
    error: Option<String>,
}

pub(super) struct PortableWriter {
    tx: Option<SyncSender<()>>,
    status: Arc<Mutex<Status>>,
    worker: Option<JoinHandle<()>>,
}

impl PortableWriter {
    pub fn start(store: Arc<Mutex<WorkspaceStore>>, path: PathBuf) -> OvpResult<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let status = Arc::new(Mutex::new(Status::default()));
        let state = status.clone();
        let worker = std::thread::Builder::new()
            .name("ovp-portable-save".into())
            .spawn(move || {
                loop {
                    let deadline = {
                        let s = state.lock().unwrap();
                        s.first.zip(s.last).map(|(first, last)| {
                            (first + Duration::from_secs(5)).min(last + Duration::from_millis(750))
                        })
                    };
                    let closing = if let Some(when) = deadline {
                        if when <= Instant::now() {
                            false
                        } else {
                            match rx.recv_timeout(when.saturating_duration_since(Instant::now())) {
                                Ok(()) => continue,
                                Err(RecvTimeoutError::Timeout) => false,
                                Err(RecvTimeoutError::Disconnected) => true,
                            }
                        }
                    } else {
                        if rx.recv().is_ok() {
                            continue;
                        }
                        true
                    };
                    // Always take the store lock first, like commits and explicit flush.
                    let journal = store.lock().unwrap();
                    let mut s = state.lock().unwrap();
                    let due = s.first.zip(s.last).is_some_and(|(first, last)| {
                        closing
                            || first.elapsed() >= Duration::from_secs(5)
                            || last.elapsed() >= Duration::from_millis(750)
                    });
                    if due || (closing && s.error.is_some()) {
                        s.error = journal
                            .materialize_portable_snapshot(&path)
                            .err()
                            .map(|e| e.message);
                        if let Some(error) = &s.error {
                            eprintln!("Project file pending. {error}");
                        }
                        s.first = None;
                        s.last = None;
                    }
                    if closing {
                        break;
                    }
                }
            })
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        Ok(Self {
            tx: Some(tx),
            status,
            worker: Some(worker),
        })
    }

    pub fn schedule(&self) {
        let now = Instant::now();
        let mut state = self.status.lock().unwrap();
        state.first.get_or_insert(now);
        state.last = Some(now);
        // An existing wakeup is sufficient. Deadlines live in the shared state.
        let _ = self.tx.as_ref().unwrap().try_send(());
    }

    pub fn saved(&self) {
        *self.status.lock().unwrap() = Status::default();
    }

    pub fn pending(&self) -> (bool, Option<String>) {
        let state = self.status.lock().unwrap();
        (
            state.first.is_some() || state.error.is_some(),
            state.error.clone(),
        )
    }
}

impl Drop for PortableWriter {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn headless_retry_repairs_an_interrupted_save_without_announcing_another_edit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("project.json");
    let db = dir.path().join("journal.sqlite");
    let project: Project = ovp_format::parse_dto(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    let trim: Transaction = ovp_format::parse_dto(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/trim.json"
    ))
    .unwrap();
    // The journal is durable, but the process exits before replacing project.json.
    let journal = WorkspaceStore::open(&db, Some(&project)).unwrap();
    journal.materialize_portable_snapshot(&file).unwrap();
    let saved = journal.direct_commit(&trim, "human").unwrap();
    assert!(journal.portable_write_pending(&file).unwrap());
    drop(journal);

    let host = SessionHost::open(&db, None, Some(file.clone())).unwrap();
    let human = host.local_reviewer();
    host.subscribe(Arc::new(|_| panic!("retry broadcast a second edit")));
    let disk =
        || ovp_format::parse_dto::<Project>(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(disk(), project);
    assert_eq!(host.commit_tx(&human, &trim).unwrap(), saved);
    assert_eq!(disk().revision, saved.revision);
    assert_eq!(disk(), host.snapshot(&human, None, "main").unwrap());

    // A replay must never turn the repair into an overwrite of an external edit.
    std::fs::write(&file, b"external change").unwrap();
    assert_eq!(
        host.commit_tx(&human, &trim).unwrap_err().code,
        ErrorCode::RevisionConflict
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"external change");
}

#[test]
fn desktop_reopens_deferred_commits_without_overwriting_external_edits() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("project.json");
    let project: Project = ovp_format::parse_dto(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    let db = dir.path().join("test.sqlite");
    let edit = |i| {
        serde_json::from_value(serde_json::json!({
        "apiVersion":project.schema_version, "projectId":project.project_id, "baseRevision":i,
        "transactionId":format!("edit{i}"), "branchId":"main","description":"Rename",
        "operations":[{"op":"clip.rename","sequenceId":"main","clipId":"opening","name":format!("Name {i}")}]
    })).unwrap()
    };
    let journal = WorkspaceStore::open(&db, Some(&project)).unwrap();
    std::fs::write(&file, ovp_format::to_pretty_json(&project).unwrap()).unwrap();
    journal.direct_commit(&edit(0), "human").unwrap();
    let reopen = || {
        let mut host = SessionHost::open(&db, None, Some(file.clone())).unwrap();
        host.enable_editor().unwrap();
        host
    };
    drop(reopen());
    assert_eq!(
        ovp_format::parse_dto::<Project>(&std::fs::read_to_string(&file).unwrap())
            .unwrap()
            .revision,
        1
    );
    journal.direct_commit(&edit(1), "human").unwrap();
    let host = reopen();
    let older = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"external edit").unwrap();
    assert!(host.flush_pending().is_err());
    drop(host);
    drop(reopen());
    assert_eq!(std::fs::read(&file).unwrap(), b"external edit");
    std::fs::write(&file, &older).unwrap();
    let failed_save = || {
        let current = std::fs::read(&file).unwrap();
        let host = reopen();
        std::fs::write(&file, b"transient conflict").unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        while host.writer.as_ref().unwrap().pending().1.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(host.writer.as_ref().unwrap().pending().1.is_some());
        std::fs::write(&file, current).unwrap();
        host
    };
    let disk =
        || ovp_format::parse_dto::<Project>(&std::fs::read_to_string(&file).unwrap()).unwrap();
    drop(failed_save());
    assert_eq!(disk().revision, 2);

    // A retry of r1 should publish the pending r3 without waiting for close.
    journal.direct_commit(&edit(2), "human").unwrap();
    let host = failed_save();
    host.subscribe(Arc::new(|_| panic!("retry broadcast a second edit")));
    let receipt = host.commit_tx(&host.local_reviewer(), &edit(0)).unwrap();
    assert_eq!(receipt.revision, 1);
    let deadline = Instant::now() + Duration::from_secs(4);
    while host.writer.as_ref().unwrap().pending().0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(disk(), journal.snapshot(None, "main").unwrap());
    assert_eq!(disk().revision, 3);
}

#[test]
fn desktop_saves_coalesce_and_close_flushes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("project.json");
    let project: Project = ovp_format::parse_dto(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    let db = dir.path().join("test.sqlite");
    let mut host = SessionHost::open(&db, Some(&project), Some(file.clone())).unwrap();
    host.flush_portable(&file).unwrap();
    host.enable_editor().unwrap();
    let human = host.local_reviewer();
    let edit = |i| {
        serde_json::from_value(serde_json::json!({
        "apiVersion":project.schema_version, "projectId":project.project_id, "baseRevision":i,
        "transactionId":format!("edit{i}"), "branchId":"main","description":"Rename",
        "operations":[{"op":"clip.rename","sequenceId":"main","clipId":"opening","name":format!("Name {i}")}]
    })).unwrap()
    };
    let disk = || {
        ovp_format::parse_dto::<Project>(&std::fs::read_to_string(&file).unwrap())
            .unwrap()
            .revision
    };
    host.commit_tx(&human, &edit(0)).unwrap();
    host.commit_tx(&human, &edit(1)).unwrap();
    assert_eq!(disk(), 0);
    assert_eq!(host.snapshot(&human, None, "main").unwrap().revision, 2);
    assert!(host.cli_reviewer().is_err());
    let deadline = Instant::now() + Duration::from_secs(4);
    while disk() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(disk(), 2);
    host.commit_tx(&human, &edit(2)).unwrap();
    drop(host);
    assert_eq!(disk(), 3);
    let reopened = SessionHost::open(&db, None, Some(file)).unwrap();
    assert!(reopened.cli_reviewer().is_err());
}
