//! A native .ovp document is a directory. Stage on the destination filesystem,
//! gather only referenced files, and publish the new document in one rename.
use super::*;
use ovp_format::{
    digest_serialize, media_path, parse_dto, to_pretty_json, ColorConfig, Stream, V5_SCHEMA_VERSION,
};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;

fn io(e: impl ToString) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}
fn mismatch(e: impl ToString) -> OvpError {
    OvpError::new(ErrorCode::HashMismatch, e.to_string())
}
fn sync_dir(dir: &Path) -> OvpResult<()> {
    #[cfg(unix)]
    fs::File::open(dir).and_then(|f| f.sync_all()).map_err(io)?;
    Ok(())
}
fn copy_synced(src: &Path, dst: &Path) -> OvpResult<()> {
    let mut file = fs::File::create_new(dst).map_err(io)?;
    std::io::copy(&mut fs::File::open(src).map_err(io)?, &mut file).map_err(io)?;
    file.sync_all().map_err(io)?;
    sync_dir(dst.parent().unwrap())
}
fn write(p: &Path, data: &[u8]) -> OvpResult<()> {
    let mut file = fs::File::create_new(p).map_err(io)?;
    file.write_all(data).map_err(io)?;
    file.sync_all().map_err(io)
}

pub fn verify_material(root: &Path, p: &Project) -> OvpResult<()> {
    ovp_domain::validate::validate_snapshot(p)?;
    ovp_format::material::verify_material(root, p)
}

impl SessionHost {
    pub fn export_package(
        &self,
        grant: &Grant,
        source: &Path,
        out: &Path,
        with_history: bool,
        mut color: impl FnMut(&ColorConfig, &Path) -> OvpResult<()>,
    ) -> OvpResult<Value> {
        let store = self.store.lock().unwrap();
        grant.check(store.project_id(), Some("main"), Capability::ReviewDecide)?;
        if grant.actor != "human" {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Only the local editor can collect a project",
            ));
        }
        if out.extension().and_then(|s| s.to_str()) != Some("ovp")
            || out.try_exists().map_err(io)?
            || out.is_symlink()
        {
            return Err(io(
                "Choose a new .ovp package. Existing documents are never replaced.",
            ));
        }
        let parent = out
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let stage = tempfile::Builder::new()
            .prefix(".ovp-stage-")
            .tempdir_in(parent)
            .map_err(io)?;
        let dir = stage.path();
        fs::create_dir(dir.join("media")).map_err(io)?;
        fs::create_dir(dir.join("timing")).map_err(io)?;
        let mut media = BTreeMap::new();
        let mut colors = BTreeSet::new();
        let mut dependencies = BTreeSet::new();
        let mut collect = |before: &Project| -> OvpResult<Project> {
            ovp_domain::validate::validate_snapshot(before)?;
            let mut p = if before.schema_version == V5_SCHEMA_VERSION {
                before.clone()
            } else {
                ovp_format::migrate::migrate_v4_to_v5(before)?
            };
            if colors.insert(digest_serialize(&p.color)?) {
                color(&p.color, dir)?;
            }
            for style in p.styles.values() {
                dependencies.insert(format!("font:{}", style.font_hash));
            }
            for c in p.sequences.values_mut().flat_map(|s| s.clips.values_mut()) {
                for effect in c.effects.values_mut() {
                    if effect.effect_type == "color.lut" {
                        let uri = effect
                            .params
                            .get("lutPath")
                            .and_then(Value::as_str)
                            .ok_or_else(|| mismatch("missing LUT path"))?;
                        let file = media_path::resolve(source, uri, None)?;
                        let hash = media_path::content_hash(&file, false, |_, _| {})?;
                        let rel = format!("color/luts/{hash}.cube");
                        let target = dir.join(&rel);
                        fs::create_dir_all(dir.join("color/luts")).map_err(io)?;
                        if !target.exists() {
                            copy_synced(&file, &target)?;
                            if media_path::content_hash(&target, false, |_, _| {})? != hash {
                                return Err(mismatch("LUT changed during collection"));
                            }
                        }
                        effect.params.insert("lutPath".into(), Value::String(rel));
                    }
                    if let Some(hash) = &effect.package_hash {
                        dependencies.insert(format!("effect:{}@{}", effect.effect_type, hash));
                    }
                }
            }
            for a in p.assets.values_mut() {
                if !media.contains_key(&a.sha256) {
                    let path = media_path::resolve(source, &a.uri, Some(&a.sha256))?;
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .filter(|e| e.len() <= 12 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
                        .unwrap_or("bin");
                    let rel = format!("media/{}.{}", a.sha256, ext);
                    let target = dir.join(&rel);
                    copy_synced(&path, &target)?;
                    if media_path::content_hash(&target, false, |_, _| {})? != a.sha256 {
                        return Err(mismatch(format!("source changed for {}", a.name)));
                    }
                    media.insert(a.sha256.clone(), rel);
                }
                a.uri = media[&a.sha256].clone();
                for (id, stream) in &a.streams {
                    if let Stream::Video {
                        index_hash: Some(hash),
                        time_base,
                        ..
                    } = stream
                    {
                        let target = dir.join("timing").join(format!("{hash}.json"));
                        if !target.exists() {
                            write(
                                &target,
                                ovp_format::material::timing(
                                    source, hash, &a.sha256, id, *time_base,
                                )?
                                .as_bytes(),
                            )?;
                        }
                    }
                }
            }
            ovp_domain::validate::validate_snapshot(&p)?;
            Ok(p)
        };
        let original = store.snapshot(None, "main")?;
        let p = collect(&original)?;
        if with_history {
            let archive = store.export_history(&mut collect)?;
            let bytes = serde_json::to_vec(&archive).map_err(io)?;
            ovp_format::check_document_size(
                "history.json",
                bytes.len(),
                ovp_format::HISTORY_LIMIT,
            )?;
            write(&dir.join("history.json"), &bytes)?;
        }
        if store.snapshot(None, "main")? != original {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "project changed during collection",
            ));
        }
        write(
            &dir.join("project.json"),
            ovp_format::project_json(&p)?.as_bytes(),
        )?;
        ovp_format::segments::save(dir, &p)?;
        let info = json!({"version":1,"schemaVersion":p.schema_version,"exportedRevision":p.revision,"mediaFiles":media.len(),
            "includesHistory":with_history,"runtimeDependencies":dependencies});
        write(
            &dir.join("collection.json"),
            to_pretty_json(&info)?.as_bytes(),
        )?;
        if out.try_exists().map_err(io)? || out.is_symlink() {
            return Err(io("destination appeared during export"));
        }
        // Keep incomplete collections private. Publish with the directory mode
        // selected by the caller's umask, as for the other package directories.
        #[cfg(unix)]
        fs::set_permissions(
            dir,
            fs::metadata(dir.join("media")).map_err(io)?.permissions(),
        )
        .map_err(io)?;
        for subdir in ["color/luts", "color", "timing", "media"] {
            let path = dir.join(subdir);
            if path.is_dir() {
                sync_dir(&path)?;
            }
        }
        sync_dir(dir)?;
        fs::rename(dir, out).map_err(io)?;
        sync_dir(
            out.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?;
        Ok(info)
    }
}

/// Import is deliberately separate from opening a package. A snapshot alone
/// starts an independent history. A recipient can opt into the full graph.
pub fn import_history(dir: &Path) -> OvpResult<()> {
    let db = journal_path(dir)?;
    if db.exists() {
        return Err(io(
            "History import requires a package that has not yet been opened here",
        ));
    }
    let path = media_path::resolve(dir, "project.json", None)?;
    let project: Project = parse_dto(&ovp_format::read_project_text(&path).map_err(io)?)?;
    let archive_path = media_path::resolve(dir, "history.json", None)?;
    let history: ovp_store::portable_history::PortableHistory = parse_dto(
        &String::from_utf8(
            ovp_format::read_document(&archive_path, ovp_format::HISTORY_LIMIT).map_err(io)?,
        )
        .map_err(io)?,
    )?;
    let verified = std::cell::RefCell::new(std::collections::HashMap::new());
    history.restore(&db, &project, |p| {
        ovp_domain::validate::validate_snapshot(p)?;
        ovp_format::material::verify_with_cache(dir, p, &mut verified.borrow_mut())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collect_keeps_mask_only_media_and_usage_in_nested_sequences() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("original");
        let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        fs::create_dir_all(src.join("media")).unwrap();
        fs::copy(
            kit.join("media/numbered.mov"),
            src.join("media/numbered.mov"),
        )
        .unwrap();
        let mut p: Project = parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        let mut mask = p.assets["roll"].clone();
        mask.uri = "media/mask.pgm".into();
        fs::write(src.join(&mask.uri), b"P2\n2 1\n255\n0 255\n").unwrap();
        mask.sha256 = media_path::content_hash(&src.join(&mask.uri), false, |_, _| {}).unwrap();
        mask.streams = BTreeMap::from([(
            "still".into(),
            Stream::Still {
                width: 2,
                height: 1,
                color: "srgb/rgb/full".into(),
            },
        )]);
        p.assets.insert("mask".into(), mask);
        let s = p.sequences.get_mut("main").unwrap();
        s.clips.get_mut("opening").unwrap().length = 24;
        let mut next = s.clips["opening"].clone();
        next.start = 24;
        s.clips.insert("next".into(), next);
        s.transitions.insert(
            "mix".into(),
            serde_json::from_value(serde_json::json!({
                "left":"opening","right":"next","before":2,"after":2,
                "kind":{"mask":{"assetId":"mask","streamId":"still","direction":"normal",
                "softness":10,"invert":false,"reverse":false}}
            }))
            .unwrap(),
        );
        p.sequences
            .insert("child".into(), p.sequences["main"].clone());
        let host = SessionHost::open(tmp.path().join("origin.sqlite"), Some(&p), None).unwrap();
        let human = host.local_reviewer();
        let usage = host.clip_usage(&human, "main", "mask").unwrap();
        let rows = usage["report"]["uses"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .any(|r| r["sequenceId"] == "child" && r["start"] == 22 && r["end"] == 26));
        let dst = tmp.path().join("Copy.ovp");
        host.export_package(&human, &src, &dst, false, |_, _| Ok(()))
            .unwrap();
        let copy = load_editor_project(&dst, false).unwrap();
        verify_material(&dst, &copy).unwrap();
        assert_ne!(copy.assets["mask"].uri, p.assets["mask"].uri);
        assert_eq!(
            copy.sequences["main"].transitions,
            p.sequences["main"].transitions
        );
    }

    #[test]
    fn portable_history_relinks_replays_and_excludes_local_access() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("original");
        let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        fs::create_dir_all(src.join("media")).unwrap();
        fs::copy(
            kit.join("media/numbered.mov"),
            src.join("media/numbered.mov"),
        )
        .unwrap();
        let original: Project =
            parse_dto(&fs::read_to_string(kit.join("project.json")).unwrap()).unwrap();
        let host =
            SessionHost::open(tmp.path().join("origin.sqlite"), Some(&original), None).unwrap();
        let human = host.local_reviewer();
        let mut tx: ovp_format::Transaction =
            parse_dto(&fs::read_to_string(kit.join("trim.json")).unwrap()).unwrap();
        host.commit_tx(&human, &tx).unwrap();
        host.branch_create(&human, "alt", "main", None).unwrap();
        tx.branch_id = "alt".into();
        tx.base_revision = 1;
        tx.transaction_id = "alt1".into();
        tx.operations = vec![ovp_format::Operation::ClipRename {
            sequence_id: "main".into(),
            clip_id: "opening".into(),
            name: "alternate".into(),
        }];
        host.commit_tx(&human, &tx).unwrap();
        let dst = tmp.path().join("Cut.ovp");
        let snapshot = tmp.path().join("Solo.ovp");
        host.export_package(&human, &src, &snapshot, false, |_, _| Ok(()))
            .unwrap();
        assert!(!snapshot.join("history.json").exists());
        host.export_package(&human, &src, &dst, true, |_, _| Ok(()))
            .unwrap();
        assert!(host
            .export_package(&human, &src, &dst, true, |_, _| Ok(()))
            .is_err());
        assert!(!dst.join("journal.sqlite").exists());
        fs::remove_dir_all(&src).unwrap();
        let p = load_editor_project(&dst, false).unwrap();
        assert_eq!(p.schema_version, V5_SCHEMA_VERSION);
        verify_material(&dst, &p).unwrap();
        assert_eq!(
            ovp_format::segments::load_current_sequence(&dst, "main").unwrap(),
            p.sequences["main"]
        );
        let raw = fs::read_to_string(dst.join("history.json")).unwrap();
        assert!(!raw.contains(&human.token) || human.token.is_empty());
        let archive: ovp_store::portable_history::PortableHistory = parse_dto(&raw).unwrap();
        let db = tmp.path().join("restored.sqlite");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dst), mode(&dst.join("media")));
        }
        let mut bad: Value = serde_json::from_str(&raw).unwrap();
        bad["branches"][0]["status"] = json!("unknown");
        let malformed: ovp_store::portable_history::PortableHistory =
            serde_json::from_value(bad).unwrap();
        assert_eq!(
            malformed.restore(&db, &p, |_| Ok(())).unwrap_err().code,
            ErrorCode::SchemaInvalid
        );
        assert!(!db.exists());
        let mut wrong = p.clone();
        wrong.name = "different".into();
        assert!(archive.restore(&db, &wrong, |_| Ok(())).is_err());
        assert!(!db.exists());
        archive
            .restore(&db, &p, |s| verify_material(&dst, s))
            .unwrap();
        assert!(archive.restore(&db, &p, |_| Ok(())).is_err());
        let reopened = WorkspaceStore::open(&db, None).unwrap();
        assert_eq!(reopened.snapshot(None, "main").unwrap(), p);
        assert_eq!(
            reopened.snapshot(None, "alt").unwrap().sequences["main"].clips["opening"].name,
            "alternate"
        );
        assert_eq!(
            reopened.snapshot(Some(0), "main").unwrap().sequences["main"].clips["opening"].length,
            144
        );
        // A transfer carries snapshots and verified changes, never executable requests.
        // Both ways of reviewing the restored draft must produce the same edit.
        for (id, mode) in [
            ("pick", BranchMergeMode::CherryPick(vec![2])),
            ("all", BranchMergeMode::Squash),
        ] {
            reopened
                .branch_stage_merge("alt", "main", mode, id, "human", id)
                .unwrap();
            let rv = reopened.review_proposal(id).unwrap();
            assert_eq!(
                rv.paths,
                Some(vec!["/sequences/main/clips/opening/name".into()])
            );
            assert_eq!(reopened.snapshot(None, "main").unwrap(), p);
        }
        reopened.step_history(false, p.revision, "human").unwrap();
        assert_eq!(
            reopened.snapshot(None, "main").unwrap().sequences["main"].clips["opening"].length,
            144
        );
        // The package on disk is its exported main head, not the history root.
        // A first save after reopening must publish without dismissing a warning.
        let path = dst.join("project.json");
        reopened.materialize_portable_snapshot(&path).unwrap();
        assert_eq!(
            load_editor_project(&dst, false).unwrap(),
            reopened.snapshot(None, "main").unwrap()
        );
        let mut changed = p.clone();
        changed.name = "Outside edit".into();
        fs::write(&path, ovp_format::project_json(&changed).unwrap()).unwrap();
        assert_eq!(
            reopened
                .materialize_portable_snapshot(&path)
                .unwrap_err()
                .code,
            ErrorCode::RevisionConflict
        );
        assert_eq!(load_editor_project(&dst, false).unwrap(), changed);
        let media = dst.join(&p.assets["roll"].uri);
        fs::write(media, b"changed").unwrap();
        assert!(verify_material(&dst, &p).is_err());
    }
}
