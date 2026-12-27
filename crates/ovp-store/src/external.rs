//! Local-only external edit review. Decisions bind both the bytes and the journal head.
use super::*;
use serde_json::json;

impl WorkspaceStore {
    fn candidate(&self, bytes: &[u8]) -> OvpResult<Project> {
        let parsed: Project = parse_dto(
            std::str::from_utf8(bytes)
                .map_err(|_| OvpError::new(ErrorCode::SchemaInvalid, "invalid UTF-8"))?,
        )?;
        if parsed.project_id != self.project_id() {
            return Err(OvpError::new(
                ErrorCode::Scope,
                "file belongs to another project",
            ));
        }
        ovp_domain::validate::validate_change(&parsed, &self.snapshot(None, "main")?)?;
        Ok(parsed)
    }

    pub fn external_review(&self, path: &Path) -> OvpResult<Value> {
        let head = self.snapshot(None, "main")?;
        let bytes = match ovp_format::read_document(path, ovp_format::PROJECT_LIMIT) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(
                    json!({"status":"pending","expectedRevision":head.revision,"digest":"missing"}),
                );
            }
            Err(e) => return Err(io_err(e)),
        };
        let digest = sha256_hex(&bytes);
        let mut review = json!({"expectedRevision":head.revision,"digest":digest});
        if self.acknowledged(&digest)? {
            review["status"] = json!("pending");
            return Ok(review);
        }
        if let Ok(value) = std::str::from_utf8(&bytes)
            .map_err(|_| OvpError::new(ErrorCode::SchemaInvalid, "invalid UTF-8"))
            .and_then(parse_strict_json)
        {
            let disk = digest_json(&value)?;
            if disk == digest_serialize(&head)? {
                return Ok(json!({"status":"current"}));
            }
            if disk == self.last_digest()? {
                review["status"] = json!("pending");
                return Ok(review);
            }
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO external_edits VALUES(?1,?2,?3)",
                params![digest, bytes, head.revision],
            )
            .map_err(db_err)?;
        match self.candidate(&bytes) {
            Ok(mut project) => {
                review["status"] = json!("review");
                review["fileRevision"] = json!(project.revision);
                project.revision = head.revision;
                let diff = json_patches(&json!(head), &json!(project));
                review["changes"] = json!(diff
                    .into_iter()
                    .map(|PatchEntry(path, before, after)| DiffEntry {
                        path,
                        before,
                        after
                    })
                    .collect::<Vec<_>>());
            }
            Err(e) => {
                review["status"] = json!("invalid");
                review["diagnostic"] = json!(e.message);
            }
        }
        Ok(review)
    }

    pub(super) fn last_digest(&self) -> OvpResult<String> {
        let last: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key='last_materialized_digest'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        match last {
            Some(d) => Ok(d),
            None => digest_serialize(&self.initial),
        }
    }

    pub(super) fn acknowledged(&self, id: &str) -> OvpResult<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM meta WHERE key='pending_external' AND value=?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(db_err)
    }

    pub fn resolve_external(
        &self,
        path: &Path,
        digest: &str,
        expected: i64,
        action: &str,
    ) -> OvpResult<Value> {
        let mut result = self.with_writer(|s| {
            let review = s.external_review(path)?;
            if review["digest"] != digest || review["expectedRevision"] != expected {
                return Err(OvpError::new(ErrorCode::RevisionConflict, "file or journal changed since review"));
            }
            if action == "retry" && review["status"] == "pending" {
                return Ok(json!({"revision":expected}));
            }
            if !matches!(review["status"].as_str(), Some("review" | "invalid")) {
                return Err(OvpError::new(ErrorCode::InvalidInput, "no external edit pending"));
            }
            // Use the archived bytes displayed in review, even if a writer replaces
            // project.json just after this read. A new edit will block materialization.
            let raw: Vec<u8> = s.conn.query_row("SELECT body FROM external_edits WHERE digest=?1",
                [digest], |r| r.get(0)).map_err(db_err)?;
            if sha256_hex(&raw) != digest {
                return Err(OvpError::new(ErrorCode::HashMismatch, "archived edit changed"));
            }
            let mut outcome = json!({"revision":expected, "archived":digest});
            if action != "restore" {
                let mut project = s.candidate(&raw)?;
                let old = s.snapshot(None, "main")?;
                let next = s.next_rev()?;
                let branch = match action {
                    "import" if project.revision == expected => "main".to_owned(),
                    "import" => return Err(OvpError::new(ErrorCode::RevisionConflict, "stale file. Import as a branch")),
                    "branch" => {
                        let mut name = format!("external_{next}");
                        let mut suffix = 1;
                        while s.conn.query_row("SELECT EXISTS(SELECT 1 FROM branches WHERE branch_id=?1)", [&name],
                            |r| r.get::<_, bool>(0)).map_err(db_err)? {
                            suffix += 1;
                            name = format!("external_{next}_{suffix}");
                        }
                        s.conn.execute("INSERT INTO branches VALUES(?1,?2,?2,'main','human',NULL,'active')",
                            params![name,expected]).map_err(db_err)?;
                        name
                    }
                    _ => return Err(OvpError::new(ErrorCode::InvalidInput,"unknown external edit decision")),
                };
                project.revision = next;
                ovp_domain::validate::validate_change(&project, &old)?;
                let paths: Vec<_> = json_patches(&json!(old),&json!(project)).into_iter()
                    .map(|p| p.0).filter(|p| p != "/revision").collect();
                let receipt = Receipt {
                    actor:"human".into(), timestamp:now_utc_iso(), result_digest:digest_serialize(&project)?,
                    status:ReceiptStatus::Committed, transaction_id:format!("external_{next}"),
                    previous_revision:expected, revision:next, paths:paths.iter().take(128).cloned().collect(),
                    path_count:Some(paths.len()), rebased_from:None, run_id:None, approved_by:None,
                    branch_id:(branch!="main").then(||branch.clone()),
                };
                s.store_commit(&old,project,&receipt,"human",&json!([{"op":"external.import","digest":digest}]),&branch,None)?;
                outcome["receipt"] = json!(receipt);
                outcome["branchId"] = json!(branch);
                outcome["revision"] = json!(next);
            }
            s.conn.execute("INSERT OR REPLACE INTO meta VALUES('pending_external',?1)", [digest]).map_err(db_err)?;
            // Retain recent resolved copies. Never evict an edit awaiting a decision.
            s.conn.execute("INSERT OR REPLACE INTO meta VALUES('resolved:' || ?1,'1')", [digest]).map_err(db_err)?;
            s.conn.execute("DELETE FROM external_edits WHERE rowid IN (
                SELECT rowid FROM external_edits WHERE EXISTS (
                  SELECT 1 FROM meta WHERE key='resolved:' || digest)
                AND digest<>?1 ORDER BY rowid DESC LIMIT -1 OFFSET 15)", [digest]).map_err(db_err)?;
            s.conn.execute("DELETE FROM meta WHERE key LIKE 'resolved:%' AND substr(key,10) NOT IN
                (SELECT digest FROM external_edits)", []).map_err(db_err)?;
            Ok(outcome)
        })?;
        if let Err(err) = self.materialize_portable_snapshot(path) {
            result["pending"] = json!(err.message);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_requires_exact_bytes_and_head_and_keeps_invalid_files() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("project.json");
        let mut p: Project = parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v4/fixture/project.json"
        ))
        .unwrap();
        let store = WorkspaceStore::open(tmp.path().join("journal.sqlite"), Some(&p)).unwrap();
        store.materialize_portable_snapshot(&path).unwrap();
        let put = |p: &Project| {
            fs::write(&path, ovp_format::to_pretty_json(p).unwrap()).unwrap();
            store.external_review(&path).unwrap()["digest"]
                .as_str()
                .unwrap()
                .to_string()
        };
        p.name = "Pass A".into();
        let a = put(&p);
        p.name = "Pass B".into();
        let b = put(&p);
        assert!(store.resolve_external(&path, &a, 0, "import").is_err());
        assert!(store.resolve_external(&path, &b, 1, "import").is_err());
        store.resolve_external(&path, &b, 0, "import").unwrap();
        assert_eq!(store.snapshot(None, "main").unwrap().name, "Pass B");
        p.name = "Old alternate".into();
        let c = put(&p);
        assert!(store.resolve_external(&path, &c, 1, "import").is_err());
        store.resolve_external(&path, &c, 1, "branch").unwrap();
        assert_eq!(
            store.snapshot(None, "external_2").unwrap().name,
            "Old alternate"
        );
        assert_eq!(store.snapshot(None, "main").unwrap().name, "Pass B");
        store
            .branch_stage_merge(
                "external_2",
                "main",
                BranchMergeMode::Squash,
                "external_review",
                "human",
                "review_run",
            )
            .unwrap();
        let review = store.review_proposal("external_review").unwrap();
        assert_eq!(review.paths, Some(vec!["/name".into()]));
        assert_eq!(store.snapshot(None, "main").unwrap().name, "Pass B");
        // No transaction command exists for renaming a sequence. Never let
        // the supported title edit through on its own.
        p.name = "Partial".into();
        p.sequences.get_mut("main").unwrap().name = "External title".into();
        let d = put(&p);
        store.resolve_external(&path, &d, 1, "branch").unwrap();
        let blocked = store
            .branch_stage_merge(
                "external_3",
                "main",
                BranchMergeMode::Squash,
                "partial",
                "human",
                "partial_run",
            )
            .unwrap_err();
        assert_eq!(blocked.code, ErrorCode::RevisionConflict);
        assert!(blocked.message.contains("/sequences/main/name"));
        assert!(store.get_proposal("partial", "main").is_err());
        assert_eq!(store.snapshot(None, "main").unwrap().name, "Pass B");
        fs::write(&path, b"unfinished {").unwrap();
        let review = store.external_review(&path).unwrap();
        assert_eq!(review["status"], "invalid");
        let id = review["digest"].as_str().unwrap();
        store.resolve_external(&path, id, 1, "restore").unwrap();
        let saved: Vec<u8> = store
            .conn
            .query_row(
                "SELECT body FROM external_edits WHERE digest=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(saved, b"unfinished {");
        assert_eq!(store.external_review(&path).unwrap()["status"], "current");
    }
}

impl WorkspaceStore {
    /// One-time user-requested copy from the old layout. Read via SQLite to
    /// include WAL pages. Never adopt a grant, pending save, or unchecked head.
    pub fn import_history(source: &Path, dest: &Path, portable: &Project) -> OvpResult<()> {
        if dest.exists() {
            return Err(OvpError::new(
                ErrorCode::IdReuse,
                "destination history already exists",
            ));
        }
        let dir = tempfile::tempdir_in(dest.parent().unwrap_or(Path::new("."))).map_err(io_err)?;
        let stage = dir.path().join("journal.sqlite");
        let src = Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_err)?;
        src.execute(
            "VACUUM INTO ?1",
            [stage
                .to_str()
                .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "invalid staging path"))?],
        )
        .map_err(db_err)?;
        drop(src);
        {
            let copy = Self::open(&stage, None)?;
            copy.conn.execute_batch("DELETE FROM pairing_ids; DELETE FROM pairing_challenges; DELETE FROM pairing_labels;
                DELETE FROM meta WHERE key IN ('pending_external','last_materialized_bytes'); DELETE FROM checkpoints;").map_err(db_err)?;
            ovp_domain::validate::validate_snapshot(&copy.initial)?;
            for branch in copy.branches()? {
                let snap = copy.snapshot(None, &branch.branch_id)?;
                ovp_domain::validate::validate_snapshot(&snap)?;
                if branch.branch_id == "main"
                    && digest_serialize(&snap)? != digest_serialize(portable)?
                {
                    return Err(OvpError::new(
                        ErrorCode::RevisionConflict,
                        "legacy history and project.json disagree",
                    ));
                }
                if snap.revision != copy.initial.revision {
                    copy.conn
                        .execute(
                            "INSERT INTO checkpoints VALUES(?1,?2,?3) ON CONFLICT(rev) DO NOTHING",
                            params![snap.revision, branch.branch_id, canonical_serialize(&snap)?],
                        )
                        .map_err(db_err)?;
                }
            }
            copy.get_branch_row("main")?;
            copy.conn
                .execute(
                    "INSERT OR REPLACE INTO meta VALUES('last_materialized_digest',?1)",
                    [digest_serialize(portable)?],
                )
                .map_err(db_err)?;
            copy.conn
                .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .map_err(db_err)?;
        }
        // Link instead of rename so concurrent opens cannot be overwritten.
        fs::hard_link(stage, dest).map_err(io_err)
    }
}

#[cfg(test)]
mod qualification {
    use super::*;
    use ovp_format::SCHEMA_VERSION;

    fn project() -> Project {
        parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v4/fixture/project.json"
        ))
        .unwrap()
    }
    fn rename(id: usize, base_revision: i64) -> Transaction {
        Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: "film".into(),
            branch_id: "main".into(),
            base_revision,
            transaction_id: format!("rename_{id}"),
            description: "Rename cut".into(),
            operations: vec![Operation::ProjectRename {
                name: format!("cut {id}"),
            }],
        }
    }

    #[test]
    fn abrupt_exit_recovers_journal_and_portable_snapshot() {
        use std::process::Command;
        if let Some(dir) = std::env::var_os("OVP_STORE_TEST_DIR") {
            let root = Path::new(&dir);
            let writer = WorkspaceStore::open(root.join("journal.sqlite"), None).unwrap();
            writer.direct_commit(&rename(1, 0), "human").unwrap();
            writer
                .materialize_portable_snapshot(root.join("project.json"))
                .unwrap();
            panic!("child passed the expected crash point");
        }
        for point in [
            "before_commit",
            "after_commit",
            "before_flush",
            "after_flush",
            "after_rename",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("journal.sqlite");
            let portable = dir.path().join("project.json");
            let original = WorkspaceStore::open(&db, Some(&project())).unwrap();
            original.materialize_portable_snapshot(&portable).unwrap();
            drop(original);
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "external::qualification::abrupt_exit_recovers_journal_and_portable_snapshot",
                ])
                .env("OVP_STORE_TEST_DIR", dir.path())
                .env("OVP_STORE_TEST_CRASH", point)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(75), "failed to trigger {point}");
            let reopened = WorkspaceStore::open(&db, None).unwrap();
            let head = reopened.snapshot(None, "main").unwrap();
            assert_eq!(
                head.revision,
                i64::from(point != "before_commit"),
                "{point}"
            );
            let disk: Project = parse_dto(&fs::read_to_string(&portable).unwrap()).unwrap();
            assert_eq!(
                disk,
                if point == "after_rename" {
                    head
                } else {
                    project()
                },
                "{point}"
            );
            let receipt = reopened.direct_commit(&rename(1, 0), "human").unwrap();
            assert_eq!(receipt.revision, 1, "{point}");
            assert_eq!(
                reopened.direct_commit(&rename(1, 0), "human").unwrap(),
                receipt
            );
            reopened.materialize_portable_snapshot(&portable).unwrap();
            let saved: Project = parse_dto(&fs::read_to_string(&portable).unwrap()).unwrap();
            assert_eq!(saved, reopened.snapshot(None, "main").unwrap());
        }
    }

    #[test]
    fn full_database_and_unwinding_release_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("journal.sqlite");
        let store = WorkspaceStore::open(&db, Some(&project())).unwrap();
        let limit: i64 = store
            .conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap();
        store
            .conn
            .pragma_update(None, "max_page_count", limit)
            .unwrap();
        let result = store.with_writer(|s| {
            s.conn
                .execute(
                    "UPDATE branches SET head_rev=123 WHERE branch_id='main'",
                    [],
                )
                .map_err(db_err)?;
            s.conn
                .execute(
                    "INSERT INTO external_edits VALUES('full',zeroblob(1048576),0)",
                    [],
                )
                .map_err(db_err)
        });
        assert!(result.unwrap_err().message.contains("full"));
        assert!(store.conn.is_autocommit());
        store
            .conn
            .pragma_update(None, "max_page_count", limit + 1024)
            .unwrap();
        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: OvpResult<()> = store.with_writer(|s| {
                s.conn
                    .execute(
                        "UPDATE branches SET head_rev=456 WHERE branch_id='main'",
                        [],
                    )
                    .map_err(db_err)?;
                panic!("interrupted edit");
            });
        }));
        assert!(interrupted.is_err());
        assert!(store.conn.is_autocommit());
        assert_eq!(store.snapshot(None, "main").unwrap(), project());
        let receipt = store.direct_commit(&rename(1, 0), "human").unwrap();
        drop(store);
        let reopened = WorkspaceStore::open(&db, None).unwrap();
        assert_eq!(
            reopened.direct_commit(&rename(1, 0), "human").unwrap(),
            receipt
        );
    }

    #[test]
    fn legacy_wal_is_copied_without_credentials_or_replacing_an_existing_lineage() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("old.sqlite");
        let dst = tmp.path().join("app.sqlite");
        let before = project();
        let old = WorkspaceStore::open(&src, Some(&before)).unwrap();
        old.set_pairing("obsolete", true).unwrap();
        let label = serde_json::json!({"actor":"old_agent","challenge":"private","token":"secret"});
        old.register_pairing("pending", &label, Some(("digest", i64::MAX)))
            .unwrap();
        let labels = old.pairing_labels().unwrap();
        assert_eq!(labels[1].2.as_deref(), Some(r#"{"actor":"old_agent"}"#));
        old.direct_commit(&rename(1, 0), "human").unwrap();
        assert!(WorkspaceStore::import_history(&src, &dst, &before).is_err());
        assert!(!dst.exists());
        let head = old.snapshot(None, "main").unwrap();
        WorkspaceStore::import_history(&src, &dst, &head).unwrap();
        let copy = WorkspaceStore::open(&dst, None).unwrap();
        assert!(copy.pairings().unwrap().is_empty());
        assert!(copy.pairing_labels().unwrap().is_empty());
        assert!(copy.pending_pairings().unwrap().is_empty());
        assert_eq!(copy.snapshot(None, "main").unwrap(), head);
        assert_eq!(copy.snapshot(Some(0), "main").unwrap(), before);
        assert!(WorkspaceStore::import_history(&src, &dst, &head).is_err());
        assert_eq!(old.pairings().unwrap(), vec!["obsolete"]);
    }

    #[test]
    #[ignore = "release qualification, 1000 contested transactions"]
    fn thousand_stale_conflicts_and_idempotent_retries() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("soak.sqlite");
        let store = WorkspaceStore::open(&db, Some(&project())).unwrap();
        store.direct_commit(&rename(0, 0), "human").unwrap();
        let start = std::time::Instant::now();
        let threads: Vec<_> = (0..4)
            .map(|worker| {
                let path = db.clone();
                std::thread::spawn(move || {
                    let writer = WorkspaceStore::open(&path, None).unwrap();
                    for i in 1..=250 {
                        let mut tx = rename(worker * 250 + i, 0);
                        assert_eq!(
                            writer.direct_commit(&tx, "human").unwrap_err().code,
                            ErrorCode::RevisionConflict
                        );
                        loop {
                            tx.base_revision = writer.get_branch_row("main").unwrap().head_revision;
                            match writer.direct_commit(&tx, "human") {
                                Ok(rc) => {
                                    assert_eq!(writer.direct_commit(&tx, "human").unwrap(), rc);
                                    break;
                                }
                                Err(e) if e.code == ErrorCode::RevisionConflict => continue,
                                Err(e) => panic!("{e}"),
                            }
                        }
                    }
                })
            })
            .collect();
        for worker in threads {
            worker.join().unwrap();
        }
        drop(store);
        let reopened = WorkspaceStore::open(&db, None).unwrap();
        assert_eq!(reopened.snapshot(None, "main").unwrap().revision, 1001);
        let mut ids = BTreeSet::new();
        let mut cursor = None;
        loop {
            let page = reopened.history_list("main", cursor, 100).unwrap();
            if page.is_empty() {
                break;
            }
            cursor = Some(page[0].revision);
            for receipt in page {
                assert!(ids.insert(receipt.transaction_id));
            }
        }
        assert_eq!(ids.len(), 1001);
        eprintln!("1000 conflicts and 1000 committed retries across four writers, 1001 distinct receipts after reopen in {:?}",start.elapsed());
    }
}
