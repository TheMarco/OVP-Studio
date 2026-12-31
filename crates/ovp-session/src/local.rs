//! Device-only project binding and pairing. No credentials travel with project.json.
use super::*;
use ovp_format::sha256_hex;

fn io(e: impl std::fmt::Display) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}

// The OS may reject opening the keyring, even before a write. Give
// the editor a way to retry instead of displaying a raw keyring error.
fn credential_error(error: keyring::Error) -> OvpError {
    if !matches!(
        error,
        keyring::Error::NoStorageAccess(_) | keyring::Error::PlatformFailure(_)
    ) {
        return io(error);
    }
    let message = if cfg!(target_os = "linux") {
        "Studio could not access the Linux keyring. Run Studio in a desktop session with keyring access, then try again."
    } else if cfg!(target_os = "macos") {
        "Studio could not access Keychain. Unlock your login keychain and try again."
    } else {
        "Studio could not access Windows Credential Manager. Check that it is available and try again."
    };
    io(message)
}

/// Reserve a new document before opening its journal. The C API also accepts
/// empty workspace directories created by the caller.
pub fn create_project_directory(dir: &Path) -> OvpResult<()> {
    match std::fs::create_dir(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if dir
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ovp"))
                || !dir.is_dir()
                || dir.is_symlink()
                || std::fs::read_dir(dir).map_err(io)?.next().is_some()
            {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "This location is already in use. Choose a new project name.",
                ));
            }
        }
        Err(e) => return Err(io(e)),
    }
    std::fs::create_dir(dir.join("media")).map_err(io)
}

/// Startup can recover from either the portable document or the local journal.
/// Generate a new demo off to the side, and never wipe an existing folder if
/// the user resets it or a previous startup left only media behind.
pub fn open_demo<T>(
    dir: &Path,
    reset: bool,
    generate: impl FnOnce(&Path) -> OvpResult<Project>,
    attach: impl FnOnce(Option<&Project>) -> OvpResult<T>,
) -> OvpResult<T> {
    use std::fs;
    let exists = dir.try_exists().map_err(io)?;
    if dir.is_symlink() || (exists && !dir.is_dir()) {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "The demo location must be a local folder.",
        ));
    }
    let recoverable = || -> OvpResult<bool> {
        let file = dir.join("project.json");
        Ok(file.is_symlink()
            || file.try_exists().map_err(io)?
            || journal_initialized(&journal_path(dir)?)?)
    };
    if exists && !reset && recoverable()? {
        return attach(None);
    }
    let parent = dir
        .parent()
        .ok_or_else(|| io("Missing demo parent folder"))?;
    fs::create_dir_all(parent).map_err(io)?;
    let stage = tempfile::Builder::new()
        .prefix(".ovp-new-demo-")
        .tempdir_in(parent)
        .map_err(io)?;
    let project = generate(stage.path())?;
    ovp_domain::validate::validate_snapshot(&project)?;
    fs::write(
        stage.path().join("project.json"),
        ovp_format::project_json(&project)?,
    )
    .map_err(io)?;
    let previous = if exists {
        // Another launch may have finished while the sample media was encoding.
        if !reset && recoverable()? {
            return attach(None);
        }
        let previous = parent.join(format!(
            "OVP Studio Demo (Previous {} {}).ovp",
            chrono::Local::now().format("%Y-%m-%d %H-%M-%S"),
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        ));
        fs::rename(dir, &previous).map_err(io)?;
        Some(previous)
    } else {
        None
    };
    if let Err(e) = fs::rename(stage.path(), dir) {
        if let Some(previous) = previous {
            if dir.try_exists().unwrap_or(true) || fs::rename(&previous, dir).is_err() {
                return Err(io(format!(
                    "Could not start the demo. The previous folder is at {}. {e}",
                    previous.display()
                )));
            }
        }
        return Err(io(e));
    }
    // Keep the old workspace live until the new journal, snapshots and host
    // are ready. If opening fails, its previous path must still refer to it.
    let result = attach(Some(&project));
    if let (Err(error), Some(previous)) = (&result, previous) {
        let unopened = parent.join(format!(
            "OVP Studio Demo (Unopened {}).ovp",
            uuid::Uuid::new_v4()
        ));
        if let Err(e) = fs::rename(dir, unopened).and_then(|_| fs::rename(&previous, dir)) {
            return Err(io(format!(
                "Could not restore the previous demo. Its folder is at {}. {error}. {e}",
                previous.display()
            )));
        }
    }
    result
}

#[test]
fn demo_reset_stages_before_archiving_media_and_never_replaces_a_bad_document() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("demo");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("take.mov"), b"keep").unwrap();
    let seed = |stage: &Path| {
        std::fs::write(stage.join("sample.mov"), b"sample").unwrap();
        ovp_format::parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v4/fixture/project.json"
        ))
    };
    let opened = |initial: Option<&Project>| Ok(initial.is_some());
    let failed = open_demo(
        &dir,
        false,
        |stage| {
            std::fs::write(stage.join("partial"), b"incomplete").unwrap();
            Err(io("encoder interrupted"))
        },
        opened,
    );
    assert!(failed.is_err());
    assert_eq!(std::fs::read(dir.join("take.mov")).unwrap(), b"keep");
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    assert!(open_demo(&dir, false, seed, opened).unwrap());
    let document = dir.join("project.json");
    std::fs::write(&document, b"partial JSON").unwrap();
    assert!(!open_demo(
        &dir,
        false,
        |_| panic!("must not recreate a damaged edit"),
        opened
    )
    .unwrap());
    assert_eq!(std::fs::read(&document).unwrap(), b"partial JSON");
    let failed_open = open_demo(&dir, true, seed, |_| -> OvpResult<()> {
        Err(io("journal unavailable"))
    });
    assert!(failed_open.is_err());
    assert_eq!(std::fs::read(&document).unwrap(), b"partial JSON");
    assert!(open_demo(&dir, true, seed, opened).unwrap());
    let saved = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .contains("Previous")
        })
        .collect::<Vec<_>>();
    assert_eq!(saved.len(), 2);
    assert!(saved
        .iter()
        .any(|p| std::fs::read(p.join("take.mov")).is_ok_and(|b| b == b"keep")));
    assert!(saved
        .iter()
        .any(|p| std::fs::read(p.join("project.json")).is_ok_and(|b| b == b"partial JSON")));
    assert_eq!(load_editor_project(&dir, false).unwrap().revision, 0);
}

/// Called only for a first open, before creating a local journal.
pub fn load_editor_project(dir: &Path, migrate: bool) -> OvpResult<Project> {
    use std::io::Write;
    let path = dir.join("project.json");
    let raw = ovp_format::read_project_text(&path).map_err(io)?;
    let doc = ovp_format::parse_strict_json(&raw)?;
    if doc["schemaVersion"] != ovp_format::V3_SCHEMA_VERSION {
        return serde_json::from_value(doc)
            .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()));
    }
    if !migrate {
        return Err(OvpError::new(
            ErrorCode::UnsupportedFeature,
            "This project uses an unsupported pre-release format.",
        ));
    }
    if path.is_symlink() {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "Migrate the original project, not a linked project.json",
        ));
    }
    let (project, _) = ovp_format::migrate_v3_to_v4(&doc)?;
    ovp_domain::validate::validate_snapshot(&project)?;
    let stage = |data: &[u8]| -> OvpResult<tempfile::NamedTempFile> {
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(io)?;
        file.write_all(data).map_err(io)?;
        file.as_file().sync_all().map_err(io)?;
        Ok(file)
    };
    let replacement = stage(ovp_format::project_json(&project)?.as_bytes())?;
    let backup = dir.join("project.v3.json");
    if let Err(e) = stage(raw.as_bytes())?.persist_noclobber(&backup) {
        if e.error.kind() != std::io::ErrorKind::AlreadyExists
            || backup.is_symlink()
            || ovp_format::read_project_text(&backup).map_err(io)? != raw
        {
            return Err(io(e.error));
        }
    }
    if ovp_format::read_project_text(&path).map_err(io)? != raw {
        return Err(OvpError::new(
            ErrorCode::RevisionConflict,
            "Project changed during migration. The original was backed up.",
        ));
    }
    replacement.persist(&path).map_err(|e| io(e.error))?;
    #[cfg(unix)]
    std::fs::File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(io)?;
    Ok(project)
}

#[test]
fn migration_needs_explicit_choice_and_keeps_exact_original() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("project.json");
    let mut doc: serde_json::Value = serde_json::from_str(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    doc["schemaVersion"] = serde_json::json!(ovp_format::V3_SCHEMA_VERSION);
    doc["assets"]["roll"]["duration"] = doc["assets"]["roll"]["streams"]["picture"]
        .as_object_mut()
        .unwrap()
        .remove("duration")
        .unwrap();
    let original = serde_json::to_vec(&doc).unwrap();
    std::fs::write(&path, &original).unwrap();
    assert_eq!(
        load_editor_project(tmp.path(), false).unwrap_err().code,
        ErrorCode::UnsupportedFeature
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::write(tmp.path().join("project.v3.json"), &original).unwrap();
    let migrated = load_editor_project(tmp.path(), true).unwrap();
    assert_eq!(migrated.schema_version, ovp_format::SCHEMA_VERSION);
    assert_eq!(
        std::fs::read(tmp.path().join("project.v3.json")).unwrap(),
        original
    );
    assert_eq!(load_editor_project(tmp.path(), false).unwrap(), migrated);
}

#[cfg(windows)]
fn windows_identity(root: &Path, birth: std::time::SystemTime) -> OvpResult<String> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    #[repr(C)]
    struct FileIdInfo {
        volume: u64,
        id: [u8; 16],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandleEx(
            file: *mut std::ffi::c_void,
            class: i32,
            info: *mut FileIdInfo,
            size: u32,
        ) -> i32;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x02000000)
        .open(root)
        .map_err(io)?;
    let mut id = FileIdInfo {
        volume: 0,
        id: [0; 16],
    };
    // FileIdInfo (18) identifies a directory across renames and drive letter changes.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18,
            &mut id,
            std::mem::size_of::<FileIdInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io(std::io::Error::last_os_error()));
    }
    Ok(format!(
        "win:{}:{}:{birth:?}",
        id.volume,
        hex::encode(id.id)
    ))
}

/// A new directory is an independent import, even if it has the same project ID.
pub fn journal_path(dir: &Path) -> OvpResult<PathBuf> {
    let root = dir.canonicalize().map_err(io)?;
    let mut key = root.as_os_str().as_encoded_bytes().to_vec();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = root.metadata().map_err(io)?;
        key.extend_from_slice(&meta.dev().to_le_bytes());
        key.extend_from_slice(&meta.ino().to_le_bytes());
    }
    let lineages = dirs::data_local_dir()
        .ok_or_else(|| io("no local application data directory"))?
        .join("OVP Studio/lineages");
    let legacy = lineages.join(sha256_hex(&key));
    let mut local = legacy.clone();
    #[cfg(any(unix, windows))]
    {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let meta = root.metadata().map_err(io)?;
        // A path-only lookup loses history on rename. Birth time distinguishes
        // an inode reused after deletion. Keep existing lineage paths intact.
        if let Ok(birth) = meta.created() {
            #[cfg(unix)]
            let identity = format!("unix:{}:{birth:?}", meta.ino());
            #[cfg(windows)]
            let identity = windows_identity(&root, birth)?;
            let bindings = lineages.join("directories");
            if bindings.starts_with(&root) {
                return Err(io("Invalid local data location"));
            }
            std::fs::create_dir_all(&bindings).map_err(io)?;
            let marker = bindings.join(sha256_hex(identity.as_bytes()));
            if !marker.exists() {
                let mut staged = tempfile::NamedTempFile::new_in(&bindings).map_err(io)?;
                use std::io::Write;
                // Preserve a pre-existing Unix directory binding across the upgrade.
                // A Windows path alone never establishes authority over a new directory.
                #[cfg(unix)]
                let target = {
                    let old = format!("{}:{}:{birth:?}", meta.dev(), meta.ino());
                    let binding = bindings.join(sha256_hex(old.as_bytes()));
                    if binding.exists() {
                        std::fs::read_to_string(binding).map_err(io)?
                    } else if legacy.join("journal.sqlite").exists() {
                        sha256_hex(&key)
                    } else {
                        sha256_hex(identity.as_bytes())
                    }
                };
                #[cfg(windows)]
                let target = {
                    let db = legacy.join("journal.sqlite");
                    let document = root.join("project.json");
                    if db.is_file()
                        && document.is_file()
                        && birth <= db.metadata().map_err(io)?.created().map_err(io)?
                        && WorkspaceStore::initialized(&db)?
                    {
                        let project: Project = ovp_format::parse_dto(
                            &ovp_format::read_project_text(&document).map_err(io)?,
                        )?;
                        if !WorkspaceStore::matches_legacy_document(&db, &project)? {
                            return Err(OvpError::new(ErrorCode::RevisionConflict,
                                "This project differs from its older local history. Both are preserved. Copy the project folder first. Open the copy for separate history, or restore the last matching project.json in the original folder to reconnect its history."));
                        }
                        sha256_hex(&key)
                    } else {
                        sha256_hex(identity.as_bytes())
                    }
                };
                staged.write_all(target.as_bytes()).map_err(io)?;
                staged.as_file().sync_all().map_err(io)?;
                if let Err(err) = staged.persist_noclobber(&marker) {
                    if err.error.kind() != std::io::ErrorKind::AlreadyExists {
                        return Err(io(err.error));
                    }
                }
            }
            let binding = std::fs::read_to_string(marker).map_err(io)?;
            if !ovp_format::is_valid_hash(&binding) {
                return Err(io("Invalid project binding"));
            }
            local = lineages.join(binding);
        }
    }
    if local.starts_with(&root) {
        return Err(io(
            "project must not contain the application data directory",
        ));
    }
    std::fs::create_dir_all(&local).map_err(io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o700)).map_err(io)?;
    }
    Ok(local.join("journal.sqlite"))
}

#[cfg(all(test, windows))]
#[test]
fn windows_adopts_matching_legacy_journal_before_rename() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("cut");
    std::fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let hash = sha256_hex(root.as_os_str().as_encoded_bytes());
    let legacy = dirs::data_local_dir()
        .unwrap()
        .join("OVP Studio/lineages")
        .join(hash)
        .join("journal.sqlite");
    let project: Project = ovp_format::parse_dto(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    let store = WorkspaceStore::open(&legacy, Some(&project)).unwrap();
    store
        .materialize_portable_snapshot(root.join("project.json"))
        .unwrap();
    drop(store);
    // A mismatch must leave both copies intact and must not bind the
    // directory. Restoring its published document should recover the journal.
    let document = root.join("project.json");
    let published = std::fs::read(&document).unwrap();
    let mut edited = project.clone();
    edited.name.push_str(" external change");
    let bytes = serde_json::to_vec(&edited).unwrap();
    std::fs::write(&document, &bytes).unwrap();
    assert_eq!(
        journal_path(&root).unwrap_err().code,
        ErrorCode::RevisionConflict
    );
    assert_eq!(std::fs::read(&document).unwrap(), bytes);
    assert!(WorkspaceStore::matches_legacy_document(&legacy, &project).unwrap());
    std::fs::write(&document, published).unwrap();
    assert_eq!(journal_path(&root).unwrap(), legacy);
    let after = temp.path().join("renamed");
    std::fs::rename(&root, &after).unwrap();
    assert_eq!(journal_path(&after).unwrap(), legacy);
}

#[cfg(all(test, any(unix, windows)))]
#[test]
fn renamed_project_keeps_lineage_but_a_copy_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let before = dir.path().join("before");
    let after = dir.path().join("after");
    std::fs::create_dir(&before).unwrap();
    let original = journal_path(&before).unwrap();
    std::fs::rename(&before, &after).unwrap();
    assert_eq!(journal_path(&after).unwrap(), original);
    std::fs::create_dir(&before).unwrap();
    assert_ne!(journal_path(&before).unwrap(), original);
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn cached_pairing_expiry_does_not_block_the_next_request() {
    let dir = tempfile::tempdir().unwrap();
    let project = serde_json::from_str(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    let host = SessionHost::open(&dir.path().join("journal.sqlite"), Some(&project), None).unwrap();
    let binding = sha256_hex(b"expired launcher");
    let mut expired = Grant::agent_default("expired", host.project_id(), -1);
    expired.desktop_client = Some(binding.clone());
    let id = expired.pairing_id().unwrap();
    host.store
        .lock()
        .unwrap()
        .register_pairing(&id, &SessionHost::pairing_info(&expired, false), None)
        .unwrap();
    host.desktop_grants
        .lock()
        .unwrap()
        .insert(id.clone(), expired);
    // A subscribed relay calls paired_client without polling the access list.
    let (done, result) = std::sync::mpsc::channel();
    let check = std::thread::spawn(move || {
        let error = host.paired_client(&id, Some(&binding)).unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert!(host.pairing_list().unwrap().is_empty());
        assert_eq!(
            host.pairing_reads
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        done.send(()).unwrap();
    });
    result
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("Expired pairing blocked the editor bridge");
    check.join().unwrap();
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn desktop_pairings_only_read_the_matching_keychain_entry_once_on_reopen() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("journal.sqlite");
    let project = serde_json::from_str(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    let host = SessionHost::open(&db, Some(&project), None).unwrap();
    host.store.lock().unwrap().protect_main().unwrap();
    let client = sha256_hex(b"test launcher");
    let other = sha256_hex(b"other launcher");
    let id = host.approve_desktop_client("editor_a", &client, 5).unwrap();
    let second = host.approve_desktop_client("editor_b", &other, 5).unwrap();
    let previous = sha256_hex(b"previous version without a label");
    let expired = sha256_hex(b"expired grant without a credential");
    {
        let store = host.store.lock().unwrap();
        store.set_pairing(&previous, true).unwrap();
        let label = serde_json::json!({"projectId":project.project_id,"desktopClient":client,
            "expiresAt":"2000-01-01T00:00:00Z","revoked":false});
        store.register_pairing(&expired, &label, None).unwrap();
    }
    for _ in 0..5 {
        let list = host.pairing_list().unwrap();
        assert_eq!(list.len(), 3);
        assert!(list
            .iter()
            .all(|p| p.get("token").is_none() && p.get("challenge").is_none()));
        host.paired_client(&id, Some(&client)).unwrap();
    }
    assert_eq!(host.pairing_reads.load(Ordering::Relaxed), 0);

    let reopened = SessionHost::open(&db, None, None).unwrap();
    assert_eq!(reopened.pairing_list().unwrap().len(), 3);
    assert!(reopened.paired_client(&previous, Some(&client)).is_err());
    assert!(reopened.paired_client(&expired, Some(&client)).is_err());
    assert!(reopened.paired_client(&id, Some(&other)).is_err());
    assert_eq!(reopened.pairing_reads.load(Ordering::Relaxed), 0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| reopened.paired_client(&id, Some(&client)).unwrap());
        }
    });
    let grant = reopened.paired_client(&id, Some(&client)).unwrap();
    assert_eq!(reopened.pairing_reads.load(Ordering::Relaxed), 1);
    assert!(reopened.paired_client(&id, Some(&other)).is_err());
    host.unpair_id(&id).unwrap();
    host.unpair_id(&second).unwrap();
    assert!(reopened.paired_client(&id, Some(&client)).is_err());
    assert!(reopened.agent_for_request(&grant.token).is_err());
    assert_eq!(reopened.pairing_reads.load(Ordering::Relaxed), 1);
}

impl Grant {
    pub fn check_agent(&self, pid: &str) -> OvpResult<()> {
        if !ovp_format::is_valid_id(&self.actor)
            || self.actor == "human"
            || self.actor == "system"
            || [
                Capability::CommitMain,
                Capability::ReviewDecide,
                Capability::Revert,
            ]
            .iter()
            .any(|cap| self.capabilities.contains(cap))
        {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "reserved local authority",
            ));
        }
        self.check(pid, None, Capability::Read)
    }
}

impl SessionHost {
    pub fn project_id(&self) -> String {
        self.store.lock().unwrap().project_id().to_owned()
    }

    /// Never insert this identity into a transport's grant registry.
    pub fn local_reviewer(&self) -> Grant {
        Grant::human_local(self.project_id())
    }

    fn entry(&self, id: &str) -> OvpResult<keyring::Entry> {
        let name = sha256_hex(format!("{}:{id}", self.binding).as_bytes());
        keyring::Entry::new("studio.ovp.pairing.v4", &name).map_err(credential_error)
    }

    /// The public identifier and one-time challenge never carry a bearer grant.
    fn pairing_info(grant: &Grant, pending: bool) -> serde_json::Value {
        let mut info = serde_json::json!(grant);
        info.as_object_mut().unwrap().remove("token");
        info["pairingId"] = serde_json::json!(sha256_hex(grant.token.as_bytes()));
        info["pending"] = serde_json::json!(pending);
        info
    }

    fn store_grant(&self, mut grant: Grant) -> OvpResult<(Grant, String, keyring::Entry)> {
        grant.check_agent(&self.project_id())?;
        let mut scope = grant.clone();
        scope.token.clear();
        grant.token = format!(
            "ovp_{}.{}",
            uuid::Uuid::new_v4().simple(),
            hex::encode(serde_json::to_vec(&scope).map_err(io)?)
        );
        let id = sha256_hex(grant.token.as_bytes());
        let entry = self.entry(&id)?;
        // Windows Credential Manager limits the blob size. Store compact UTF-8
        // so a full project grant fits even with Unicode launcher names.
        #[cfg(windows)]
        entry
            .set_secret(&serde_json::to_vec(&grant).map_err(io)?)
            .map_err(credential_error)?;
        #[cfg(not(windows))]
        entry
            .set_password(&serde_json::to_string(&grant).map_err(io)?)
            .map_err(credential_error)?;
        Ok((grant, id, entry))
    }

    /// Called only on a local reviewer's Allow action, never by the MCP dispatcher.
    pub fn approve_desktop_client(
        &self,
        actor: &str,
        binding: &str,
        minutes: i64,
    ) -> OvpResult<String> {
        self.approve_desktop_access(actor, binding, minutes, AccessMode::Supervised, None)
    }

    pub fn approve_desktop_access(
        &self,
        actor: &str,
        binding: &str,
        minutes: i64,
        mode: AccessMode,
        folder: Option<&Path>,
    ) -> OvpResult<String> {
        if !ovp_format::is_valid_hash(binding)
            || (minutes != 0 && !(5..=1440).contains(&minutes))
            || !self.editor_owned()?
        {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "Invalid Studio approval",
            ));
        }
        let media_folder = match folder {
            None => None,
            Some(path) if mode != AccessMode::Supervised && path.is_absolute() && path.is_dir() => {
                let folder = path.canonicalize().map_err(io)?;
                // Return the same local drive syntax that media_import accepts.
                // Windows canonicalization adds a verbatim (extended path) prefix.
                #[cfg(windows)]
                let folder = {
                    let value = folder.to_str().unwrap_or_default();
                    let local = Path::new(value.strip_prefix(r"\\?\").unwrap_or(value));
                    if !local.is_absolute()
                        || !matches!(local.components().next(),
                        Some(std::path::Component::Prefix(prefix))
                            if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
                    {
                        return Err(OvpError::new(
                            ErrorCode::InvalidInput,
                            "Choose a media folder on a local drive.",
                        ));
                    }
                    local.to_owned()
                };
                Some(folder)
            }
            Some(_) => {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "Choose an available media folder for Trusted or Autonomous access.",
                ))
            }
        };
        let mut grant = Grant::agent_default(actor, self.project_id(), minutes);
        if minutes == 0 {
            // Keep the existing expiry checks and an interoperable RFC 3339 timestamp.
            grant.expires_at = DateTime::from_timestamp(253402300799, 0).unwrap();
        }
        grant.access = Some(DesktopAccess {
            mode,
            media_folder,
            until_revoked: minutes == 0,
        });
        grant.desktop_client = Some(binding.to_owned());
        let (grant, id, entry) = self.store_grant(grant)?;
        let label = Self::pairing_info(&grant, false);
        let registered = self
            .store
            .lock()
            .unwrap()
            .register_pairing(&id, &label, None);
        if let Err(e) = registered {
            let _ = entry.delete_credential();
            return Err(e);
        }
        // The editor just wrote this credential. Reading it right back can
        // cause a second Keychain dialog for the same approval.
        self.desktop_grants
            .lock()
            .unwrap()
            .insert(id.clone(), grant);
        Ok(id)
    }

    pub fn begin_pairing(&self, grant: Grant) -> OvpResult<serde_json::Value> {
        if grant.desktop_client.is_some() || grant.access.is_some() {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Desktop access requires approval in Studio.",
            ));
        }
        let (grant, id, entry) = self.store_grant(grant)?;
        let challenge = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
        let digest = sha256_hex(format!("{id}:{challenge}").as_bytes());
        let until = grant
            .expires_at
            .timestamp()
            .min(Utc::now().timestamp() + 300);
        let mut info = Self::pairing_info(&grant, true);
        let registered =
            self.store
                .lock()
                .unwrap()
                .register_pairing(&id, &info, Some((&digest, until)));
        if let Err(e) = registered {
            let _ = entry.delete_credential();
            return Err(e);
        }
        info["challenge"] = serde_json::json!(challenge);
        Ok(info)
    }

    pub fn confirm_pairing(&self, id: &str, challenge: &str) -> OvpResult<()> {
        if !ovp_format::is_valid_hash(id) || challenge.trim().len() != 12 {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Invalid pairing or challenge",
            ));
        }
        let digest = sha256_hex(format!("{id}:{}", challenge.trim()).as_bytes());
        self.store
            .lock()
            .unwrap()
            .confirm_pairing(id, &digest, Utc::now().timestamp())
    }

    /// Only the local adapter reads the OS vault. Revalidate scope and revocation
    /// again for every subsequent request through agent_for_request.
    pub fn paired_agent(&self, id: &str) -> OvpResult<Grant> {
        self.paired_client(id, None)
    }

    pub fn paired_client(&self, id: &str, binding: Option<&str>) -> OvpResult<Grant> {
        if !ovp_format::is_valid_hash(id)
            || !self
                .store
                .lock()
                .unwrap()
                .pairings()?
                .iter()
                .any(|v| v == id)
        {
            self.desktop_grants.lock().unwrap().remove(id);
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Pairing is pending, unknown or revoked",
            ));
        }
        let grant = if let Some(client) = binding {
            // Serialize first use after reopen. Never hold the journal lock
            // across a Keychain call. Cache hits still require an active ID
            // above, a live scope below, and the original launcher binding.
            let cached = {
                let mut cache = self.desktop_grants.lock().unwrap();
                cache.retain(|_, g| !g.revoked && g.expires_at > Utc::now());
                cache.get(id).cloned()
            };
            if let Some(grant) = cached {
                grant
            } else {
                // Listing can expire a pairing and evict its cached grant.
                // It must run without the cache lock.
                // An expired or unrelated pairing must not trigger a prompt,
                // even if the bridge still remembers its last public ID.
                if !self.pairing_list()?.iter().any(|p| {
                    p["pairingId"] == id && p["pending"] == false && p["desktopClient"] == client
                }) {
                    return Err(OvpError::new(
                        ErrorCode::PermissionDenied,
                        "No active pairing for this client",
                    ));
                }
                // Another request may already have initialized this entry.
                let mut cache = self.desktop_grants.lock().unwrap();
                if let Some(grant) = cache.get(id) {
                    grant.clone()
                } else {
                    let grant = self.read_pairing(id)?;
                    if grant.desktop_client.as_deref() == Some(client) {
                        cache.insert(id.to_owned(), grant.clone());
                    }
                    grant
                }
            }
        } else {
            self.read_pairing(id)?
        };
        if grant.desktop_client.as_deref() != binding {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Different MCP client",
            ));
        }
        grant.check_agent(&self.project_id())?;
        Ok(grant)
    }

    fn read_pairing(&self, id: &str) -> OvpResult<Grant> {
        #[cfg(test)]
        self.pairing_reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(windows)]
        let raw = {
            let entry = self.entry(id)?;
            let bytes = entry.get_secret().map_err(credential_error)?;
            if bytes.contains(&0) {
                entry.get_password().map_err(credential_error)?
            } else {
                String::from_utf8(bytes).map_err(io)?
            }
        };
        #[cfg(not(windows))]
        let raw = self.entry(id)?.get_password().map_err(credential_error)?;
        let grant: Grant = serde_json::from_str(&raw).map_err(io)?;
        if sha256_hex(grant.token.as_bytes()) != id {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "invalid pairing binding",
            ));
        }
        // Recheck revocation after the potentially blocking vault lookup.
        if self.agent_for_request(&grant.token)? != grant {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "invalid pairing scope",
            ));
        }
        Ok(grant)
    }

    /// Listing access is an editor operation, not an authentication attempt.
    /// The journal contains only public labels. Older IDs remain revocable,
    /// but are never matched to a launcher by probing the user's Keychain.
    pub fn pairing_list(&self) -> OvpResult<Vec<serde_json::Value>> {
        let expired = self
            .store
            .lock()
            .unwrap()
            .expired_challenges(Utc::now().timestamp())?;
        for id in expired {
            self.unpair_id(&id)?;
        }
        let rows = self.store.lock().unwrap().pairing_labels()?;
        let project = self.project_id();
        let mut grants = Vec::new();
        let mut older = Vec::new();
        for (id, pending, label) in rows {
            if !ovp_format::is_valid_hash(&id) {
                continue;
            }
            let Some(label) = label else {
                older.push(serde_json::json!({
                    "pairingId": id, "pending": pending, "actor": format!("Earlier connection · {}", &id[..6]),
                    "projectId": project, "allowedBranches": [], "capabilities": [],
                    "expiresAt": "", "revoked": false
                }));
                continue;
            };
            let mut info: serde_json::Value = serde_json::from_str(&label).map_err(io)?;
            if info["projectId"] != project || info["revoked"] != false {
                continue;
            }
            let expires: DateTime<Utc> =
                serde_json::from_value(info["expiresAt"].clone()).map_err(io)?;
            if expires > Utc::now() {
                info["pairingId"] = serde_json::json!(id);
                info["pending"] = serde_json::json!(pending);
                grants.push(info);
            } else {
                self.unpair_id(&id)?;
            }
        }
        grants.extend(older);
        Ok(grants)
    }

    pub fn unpair_id(&self, id: &str) -> OvpResult<bool> {
        if !ovp_format::is_valid_hash(id) {
            return Err(OvpError::new(ErrorCode::InvalidInput, "Invalid pairing ID"));
        }
        let removed = self.store.lock().unwrap().revoke_pairing(id)?;
        self.desktop_grants.lock().unwrap().remove(id);
        self.collaboration.lock().unwrap().revoke(id);
        if removed {
            match self.entry(id)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => (),
                Err(e) => return Err(credential_error(e)),
            }
        }
        Ok(removed)
    }

    pub fn agent_for_request(&self, token: &str) -> OvpResult<Grant> {
        if let Ok(grant) = self.resolve_grant(token) {
            grant.check_agent(&self.project_id())?;
            return Ok(grant);
        }
        let id = sha256_hex(token.as_bytes());
        if !self.store.lock().unwrap().pairings()?.contains(&id) {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "unknown or revoked agent",
            ));
        }
        let invalid = || OvpError::new(ErrorCode::PermissionDenied, "invalid agent scope");
        let (_, encoded) = token.split_once('.').ok_or_else(invalid)?;
        let bytes = hex::decode(encoded).map_err(|_| invalid())?;
        let mut grant: Grant = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        grant.token = token.to_owned();
        grant.check_agent(&self.project_id())?;
        Ok(grant)
    }

    pub fn authorize_branch(&self, grant: &Grant, branch: &str) -> OvpResult<()> {
        if branch == "main" || grant.actor == "human" {
            return self.check_live(
                &self.store.lock().unwrap(),
                grant,
                Some(branch),
                Capability::Read,
            );
        }
        self.branch_status(grant, branch).map(|_| ())
    }

    /// A closed cut remains readable to its owner, but is no longer a commit target.
    pub fn branch_status(&self, grant: &Grant, branch: &str) -> OvpResult<String> {
        self.branch_status_locked(&self.store.lock().unwrap(), grant, branch)
    }

    pub(super) fn branch_status_locked(
        &self,
        store: &WorkspaceStore,
        grant: &Grant,
        branch: &str,
    ) -> OvpResult<String> {
        self.check_live(store, grant, Some(branch), Capability::Read)?;
        if branch == "main" {
            return Ok("active".into());
        }
        store
            .branches()?
            .into_iter()
            .find(|b| b.branch_id == branch && (grant.actor == "human" || b.author == grant.actor))
            .map(|b| b.status)
            .ok_or_else(|| OvpError::new(ErrorCode::PermissionDenied, "private branch"))
    }
}
