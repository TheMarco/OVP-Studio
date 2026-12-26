//! Device-only project binding and pairing. No credentials travel with project.json.
use super::*;
use ovp_format::sha256_hex;

fn io(e: impl std::fmt::Display) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}

/// Reserve a new document before opening its journal. The C API also accepts
/// empty workspace directories created by the caller.
pub fn create_project_directory(dir: &Path) -> OvpResult<()> {
    match std::fs::create_dir(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if dir.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ovp"))
                || !dir.is_dir() || dir.is_symlink()
                || std::fs::read_dir(dir).map_err(io)?.next().is_some()
            {
                return Err(OvpError::new(ErrorCode::InvalidInput,
                    "This location is already in use. Choose a new project name."));
            }
        }
        Err(e) => return Err(io(e)),
    }
    std::fs::create_dir(dir.join("media")).map_err(io)
}

/// Called only for a first open, before creating a local journal.
pub fn load_editor_project(dir: &Path, migrate: bool) -> OvpResult<Project> {
    use std::io::Write;
    let path = dir.join("project.json");
    let raw = std::fs::read_to_string(&path).map_err(io)?;
    let doc = ovp_format::parse_strict_json(&raw)?;
    if doc["schemaVersion"] != ovp_format::V3_SCHEMA_VERSION {
        return serde_json::from_value(doc).map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()));
    }
    if !migrate {
        return Err(OvpError::new(ErrorCode::UnsupportedFeature, "This project uses an unsupported pre-release format."));
    }
    if path.is_symlink() {
        return Err(OvpError::new(ErrorCode::InvalidInput, "Migrate the original project, not a linked project.json"));
    }
    let (project, _) = ovp_format::migrate_v3_to_v4(&doc)?;
    ovp_domain::validate::validate_snapshot(&project)?;
    let stage = |data: &[u8]| -> OvpResult<tempfile::NamedTempFile> {
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(io)?;
        file.write_all(data).map_err(io)?;
        file.as_file().sync_all().map_err(io)?;
        Ok(file)
    };
    let replacement = stage(ovp_format::to_pretty_json(&project)?.as_bytes())?;
    let backup = dir.join("project.v3.json");
    stage(raw.as_bytes())?.persist_noclobber(backup).map_err(|e| io(e.error))?;
    if std::fs::read(&path).map_err(io)? != raw.as_bytes() {
        return Err(OvpError::new(ErrorCode::RevisionConflict, "Project changed during migration. The original was backed up."));
    }
    replacement.persist(&path).map_err(|e| io(e.error))?;
    #[cfg(unix)]
    std::fs::File::open(dir).and_then(|f| f.sync_all()).map_err(io)?;
    Ok(project)
}

#[test]
fn migration_needs_explicit_choice_and_keeps_exact_original() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("project.json");
    let mut doc: serde_json::Value = serde_json::from_str(include_str!("../../../OVP-Developer-Kit-v4/fixture/project.json")).unwrap();
    doc["schemaVersion"] = serde_json::json!(ovp_format::V3_SCHEMA_VERSION);
    doc["assets"]["roll"]["duration"] = doc["assets"]["roll"]["streams"]["picture"].as_object_mut().unwrap().remove("duration").unwrap();
    let original = serde_json::to_vec(&doc).unwrap();
    std::fs::write(&path, &original).unwrap();
    assert_eq!(load_editor_project(tmp.path(), false).unwrap_err().code, ErrorCode::UnsupportedFeature);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let migrated = load_editor_project(tmp.path(), true).unwrap();
    assert_eq!(migrated.schema_version, ovp_format::SCHEMA_VERSION);
    assert_eq!(std::fs::read(tmp.path().join("project.v3.json")).unwrap(), original);
    assert_eq!(load_editor_project(tmp.path(), false).unwrap(), migrated);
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = root.metadata().map_err(io)?;
        // A path-only lookup loses history on rename. Birth time distinguishes
        // an inode reused after deletion. Keep existing lineage paths intact.
        if let Ok(birth) = meta.created() {
            let identity = format!("{}:{}:{birth:?}", meta.dev(), meta.ino());
            let bindings = lineages.join("directories");
            if bindings.starts_with(&root) { return Err(io("Invalid local data location")); }
            std::fs::create_dir_all(&bindings).map_err(io)?;
            let marker = bindings.join(sha256_hex(identity.as_bytes()));
            if !marker.exists() {
                let mut staged = tempfile::NamedTempFile::new_in(&bindings).map_err(io)?;
                use std::io::Write;
                staged.write_all(sha256_hex(&key).as_bytes()).map_err(io)?;
                staged.as_file().sync_all().map_err(io)?;
                if let Err(err) = staged.persist_noclobber(&marker) {
                    if err.error.kind() != std::io::ErrorKind::AlreadyExists { return Err(io(err.error)); }
                }
            }
            let binding = std::fs::read_to_string(marker).map_err(io)?;
            if !ovp_format::is_valid_hash(&binding) { return Err(io("Invalid project binding")); }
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

#[cfg(all(test, unix))]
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
        keyring::Entry::new("studio.ovp.pairing.v4", &name).map_err(io)
    }

    /// The public identifier and one-time challenge never carry a bearer grant.
    fn pairing_info(grant: &Grant, pending: bool) -> serde_json::Value {
        let mut info = serde_json::json!(grant);
        info.as_object_mut().unwrap().remove("token");
        info["pairingId"] = serde_json::json!(sha256_hex(grant.token.as_bytes()));
        info["pending"] = serde_json::json!(pending);
        info
    }

    pub fn begin_pairing(&self, mut grant: Grant) -> OvpResult<serde_json::Value> {
        grant.check_agent(&self.project_id())?;
        let mut scope = grant.clone();
        scope.token.clear();
        grant.token = format!("ovp_{}.{}", uuid::Uuid::new_v4().simple(), hex::encode(serde_json::to_vec(&scope).map_err(io)?));
        let id = sha256_hex(grant.token.as_bytes());
        let entry = self.entry(&id)?;
        entry.set_password(&serde_json::to_string(&grant).map_err(io)?).map_err(io)?;
        let challenge = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
        let digest = sha256_hex(format!("{id}:{challenge}").as_bytes());
        let until = grant.expires_at.timestamp().min(Utc::now().timestamp() + 300);
        if let Err(e) = self.store.lock().unwrap().begin_pairing(&id, &digest, until) {
            let _ = entry.delete_credential();
            return Err(e);
        }
        let mut info = Self::pairing_info(&grant, true);
        info["challenge"] = serde_json::json!(challenge);
        Ok(info)
    }

    pub fn confirm_pairing(&self, id: &str, challenge: &str) -> OvpResult<()> {
        if !ovp_format::is_valid_hash(id) || challenge.trim().len() != 12 {
            return Err(OvpError::new(ErrorCode::PermissionDenied, "Invalid pairing or challenge"));
        }
        let digest = sha256_hex(format!("{id}:{}", challenge.trim()).as_bytes());
        self.store.lock().unwrap().confirm_pairing(id, &digest, Utc::now().timestamp())
    }

    /// Only the local adapter reads the OS vault. Revalidate scope and revocation
    /// again for every subsequent request through agent_for_request.
    pub fn paired_agent(&self, id: &str) -> OvpResult<Grant> {
        if !ovp_format::is_valid_hash(id) || !self.store.lock().unwrap().pairings()?.iter().any(|v| v == id) {
            return Err(OvpError::new(ErrorCode::PermissionDenied, "Pairing is pending, unknown or revoked"));
        }
        self.read_pairing(id)
    }

    fn read_pairing(&self, id: &str) -> OvpResult<Grant> {
        let raw = self.entry(id)?.get_password().map_err(io)?;
        let grant: Grant = serde_json::from_str(&raw).map_err(io)?;
        if sha256_hex(grant.token.as_bytes()) != id {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "invalid pairing binding",
            ));
        }
        grant.check_agent(&self.project_id())?;
        Ok(grant)
    }

    pub fn pairing_list(&self) -> OvpResult<Vec<serde_json::Value>> {
        let (active, pending) = {
            let store = self.store.lock().unwrap();
            (store.pairings()?, store.pending_pairings()?)
        };
        let mut grants = Vec::new();
        for (ids, waiting) in [(active, false), (pending, true)] {
            for id in ids {
                match self.read_pairing(&id) {
                    Ok(grant) => grants.push(Self::pairing_info(&grant, waiting)),
                    Err(e) if e.code == ErrorCode::PermissionDenied => continue,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(grants)
    }

    pub fn unpair_id(&self, id: &str) -> OvpResult<bool> {
        if !ovp_format::is_valid_hash(id) { return Err(OvpError::new(ErrorCode::InvalidInput, "Invalid pairing ID")); }
        let removed = self.store.lock().unwrap().revoke_pairing(id)?;
        if removed {
            match self.entry(id)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => (),
                Err(e) => return Err(io(e)),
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
        let store = self.store.lock().unwrap();
        grant.check(store.project_id(), Some(branch), Capability::Read)?;
        if branch != "main"
            && grant.actor != "human"
            && !store
                .branches()?
                .iter()
                .any(|b| b.branch_id == branch && b.author == grant.actor)
        {
            return Err(OvpError::new(ErrorCode::PermissionDenied, "private branch"));
        }
        Ok(())
    }
}
