//! User-initiated media imports shared by both editors and the CLI.
//! Agent file requests keep their own separate approval and batch transaction.
use ovp_format::{media_path, ErrorCode, Operation, OvpError, OvpResult, Transaction};
use ovp_session::{Capability, Grant, SessionHost};
use ovp_time::PresentationIndex;
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path};

fn io(error: std::io::Error) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, error.to_string())
}

/// Run after releasing the editor workspace lock. Pin the source to this
/// session and check the requested revision before any filesystem work.
pub fn generate_asset_proxy(
    host: &SessionHost,
    human: &Grant,
    dir: &Path,
    branch: &str,
    revision: Option<i64>,
    asset_id: &str,
) -> OvpResult<ovp_plan::ProxyInfo> {
    let project = host.snapshot(human, None, branch)?;
    if revision.is_some_and(|r| r != project.revision) {
        return Err(OvpError::new(
            ErrorCode::RevisionConflict,
            "The cut changed. Requeue proxies.",
        ));
    }
    let asset = project
        .assets
        .get(asset_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, asset_id))?;
    let target = ovp_plan::proxy_path_for(dir, &asset.sha256);
    host.protect_retained_inputs(dir, &target)?;
    media_path::check_output(dir, &project, &target)?;
    let source = media_path::verified(dir, &asset.uri, &asset.sha256)?;
    ovp_plan::generate_prores_proxy(dir, &source, &asset.sha256)
}

/// Sidecars are shared by content. Never truncate an existing index during
/// a re-import or write through a link supplied with a project.
pub fn publish_index(root: &Path, hash: &str, index: &PresentationIndex) -> OvpResult<()> {
    if ovp_format::digest_serialize(index)? != hash {
        return Err(OvpError::new(
            ErrorCode::HashMismatch,
            "Mismatched timing index",
        ));
    }
    let folder = root.join("timing");
    match fs::create_dir(&folder) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(io(e)),
    }
    if !folder.symlink_metadata().map_err(io)?.is_dir() {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "The timing folder must be a local directory.",
        ));
    }
    let dest = folder.join(format!("{hash}.json"));
    let mut staged = tempfile::NamedTempFile::new_in(&folder).map_err(io)?;
    staged
        .write_all(ovp_format::to_pretty_json(index)?.as_bytes())
        .map_err(io)?;
    staged.as_file().sync_all().map_err(io)?;
    match staged.persist_noclobber(&dest) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            if dest.symlink_metadata().is_ok_and(|m| m.is_file()) {
                let previous = ovp_media::read_vfr_sidecar(&dest)?;
                if ovp_format::digest_serialize(&previous)? == hash {
                    return Ok(());
                }
            }
            Err(OvpError::new(ErrorCode::HashMismatch,
                "An existing timing index does not match this clip. The original has been preserved."))
        }
        Err(e) => Err(io(e.error)),
    }
}

pub fn import_media(
    host: &SessionHost,
    grant: &Grant,
    dir: &Path,
    source: &Path,
    asset_id: &str,
    copy: bool,
    progress: impl FnMut(i32),
) -> OvpResult<Value> {
    import_media_on_branch(host, grant, "main", dir, source, asset_id, copy, progress)
}

/// A local editor import must stay on the branch that initiated the file job.
/// Agent branch access alone never authorizes reading an arbitrary local path.
#[allow(clippy::too_many_arguments)]
pub fn import_media_on_branch(
    host: &SessionHost,
    grant: &Grant,
    branch: &str,
    dir: &Path,
    source: &Path,
    asset_id: &str,
    copy: bool,
    progress: impl FnMut(i32),
) -> OvpResult<Value> {
    let head = host.preview_head(grant, branch)?;
    grant.check(&head.project_id, Some(branch), Capability::CommitMain)?;
    if branch != "main" {
        grant.check(&head.project_id, Some(branch), Capability::BranchWrite)?;
    }
    if !ovp_format::is_valid_id(asset_id) {
        return Err(OvpError::new(ErrorCode::SchemaInvalid, "Use an asset ID starting with a letter, followed by letters, digits, underscores or hyphens (80 characters maximum)."));
    }
    if head.assets.contains_key(asset_id) {
        return Err(OvpError::new(
            ErrorCode::IdReuse,
            format!("Asset ID {asset_id} is already in use. Choose a different ID."),
        ));
    }
    media_path::with_prepared_import(dir, source, copy, |path, uri| {
        let probed = ovp_media::probe_media_asset_with_progress(path, uri, None, progress)?;
        for (hash, index) in probed.vfr_indices.values() {
            publish_index(dir, hash, index)?;
        }
        media_path::approve_import(dir, path, &probed.asset.sha256)?;
        let asset = probed.asset;
        // A valid 80-character asset ID must fit even after adding a revision.
        let mut transaction_id = format!("import_{}_{}", asset_id, head.revision);
        if transaction_id.len() > 80 {
            transaction_id = format!(
                "import_{}",
                ovp_format::sha256_hex(transaction_id.as_bytes())
            );
        }
        let tx = Transaction {
            api_version: head.schema_version.clone(),
            project_id: head.project_id.clone(),
            branch_id: branch.into(),
            base_revision: head.revision,
            transaction_id,
            description: format!("Import {}", asset.name),
            operations: vec![Operation::AssetAdd {
                asset_id: asset_id.to_owned(),
                asset: asset.clone(),
            }],
        };
        let receipt = host.commit_tx(grant, &tx)?;
        Ok(json!({ "assetId": asset_id, "asset": asset, "receipt": receipt }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_accepts_the_longest_asset_id_and_does_not_leave_failed_copies() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("My cut.ovp");
        fs::create_dir(&dir).unwrap();
        let file = dir.join("project.json");
        let original = include_str!("../../../OVP-Developer-Kit-v4/fixture/project.json");
        let project = ovp_format::parse_dto(original).unwrap();
        fs::write(&file, original).unwrap();
        let host = SessionHost::open(
            tmp.path().join("edit.sqlite"),
            Some(&project),
            Some(file.clone()),
        )
        .unwrap();
        let local = host.local_reviewer();
        let source = tmp.path().join("Take #1.mov");
        let id = "a".repeat(80);
        let add = |id| import_media(&host, &local, &dir, &source, id, true, |_| {});
        fs::write(&source, b"partial media").unwrap();
        assert!(add("broken").is_err());
        assert_eq!(fs::read_dir(dir.join("media")).unwrap().count(), 0);
        fs::write(
            &source,
            include_bytes!("../../../OVP-Developer-Kit-v4/fixture/media/numbered.mov"),
        )
        .unwrap();
        let result = add(&id).unwrap();
        assert_eq!(result["assetId"], id);
        assert_eq!(result["receipt"]["revision"], 1);
        assert_eq!(add(&id).unwrap_err().code, ErrorCode::IdReuse);
        assert_eq!(add("bad.id").unwrap_err().code, ErrorCode::SchemaInvalid);
        assert_eq!(fs::read_dir(dir.join("media")).unwrap().count(), 1);
        let saved: ovp_format::Project =
            ovp_format::parse_dto(&fs::read_to_string(file).unwrap()).unwrap();
        let imported = &saved.assets[&id];
        assert_eq!(saved.revision, 1);
        media_path::verified(&dir, &imported.uri, &imported.sha256).unwrap();

        host.branch_create(&local, "draft", "main", None).unwrap();
        let agent = Grant::agent_default("editor", host.project_id(), 5);
        let draft = |grant| {
            import_media_on_branch(&host, grant, "draft", &dir, &source, "alt", true, |_| {})
        };
        assert!(draft(&agent).is_err());
        assert_eq!(fs::read_dir(dir.join("media")).unwrap().count(), 1);
        let receipt = draft(&local).unwrap();
        assert_eq!(receipt["receipt"]["branchId"], "draft");
        assert!(host
            .preview_head(&local, "draft")
            .unwrap()
            .assets
            .contains_key("alt"));
        assert_eq!(host.preview_head(&local, "main").unwrap().revision, 1);
        assert!(!host
            .preview_head(&local, "main")
            .unwrap()
            .assets
            .contains_key("alt"));
    }

    #[test]
    fn reimport_reuses_equivalent_vfr_metadata_and_preserves_an_unexpected_file() {
        let tmp = tempfile::tempdir().unwrap();
        let index = PresentationIndex {
            version: 1,
            asset_hash: "a".repeat(64),
            stream_id: "picture".into(),
            time_base: ovp_time::WireRational::from_reduced(1, 1000),
            origin: 0,
            end_exclusive: 200,
            pts: vec![0, 42, 85, 130, 175],
        };
        let hash = ovp_format::digest_serialize(&index).unwrap();
        publish_index(tmp.path(), &hash, &index).unwrap();
        let path = tmp.path().join("timing").join(format!("{hash}.json"));
        let compact = serde_json::to_vec(&index).unwrap();
        fs::write(&path, &compact).unwrap();
        publish_index(tmp.path(), &hash, &index).unwrap();
        assert_eq!(fs::read(&path).unwrap(), compact);
        fs::write(&path, b"unexpected").unwrap();
        assert!(publish_index(tmp.path(), &hash, &index).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"unexpected");
    }
}
