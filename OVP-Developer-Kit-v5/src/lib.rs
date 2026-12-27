//! OVP editing core, deliberately independent of the player, GPU and desktop.
pub use ovp_domain::{
    compile_intent, motion, routing, semantic, validate_transaction_header, ProjectReducer,
};
pub use ovp_format::{
    self as format, segments, ErrorCode, OvpError, OvpResult, Project, Transaction,
};
pub use ovp_time as time;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::LazyLock};

fn invalid(e: impl ToString) -> OvpError {
    OvpError::new(ErrorCode::SchemaInvalid, e.to_string())
}
fn io(e: impl ToString) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}
fn compile(source: &str) -> jsonschema::Validator {
    jsonschema::validator_for(&serde_json::from_str(source).expect("shipped project schema"))
        .expect("invalid shipped project schema")
}
/// Reject duplicate keys and malformed documents, then validate timeline semantics.
/// No third-party code is executed and no media is opened by this operation.
pub fn parse(text: &str) -> OvpResult<Project> {
    static V4: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
        compile(include_str!(
            "../../OVP-Developer-Kit-v4/schemas/project.schema.json"
        ))
    });
    static V5: LazyLock<jsonschema::Validator> =
        LazyLock::new(|| compile(include_str!("../schemas/project.schema.json")));
    let value = format::parse_strict_json(text)?;
    let schema = match value.get("schemaVersion").and_then(Value::as_str) {
        Some(format::SCHEMA_VERSION) => &*V4,
        Some(format::V5_SCHEMA_VERSION) => &*V5,
        _ => return Err(invalid("unknown project schemaVersion")),
    };
    schema
        .validate(&value)
        .map_err(|e| invalid(&e).with_path(e.instance_path.to_string()))?;
    let p: Project = serde_json::from_value(value).map_err(invalid)?;
    ovp_domain::validate::validate_snapshot(&p)?;
    Ok(p)
}

pub fn read(path: &Path) -> OvpResult<Project> {
    let file = if path.is_dir() {
        path.join("project.json")
    } else {
        path.to_owned()
    };
    parse(&fs::read_to_string(file).map_err(io)?)
}
pub fn upgrade(p: &Project) -> OvpResult<Project> {
    ovp_domain::validate::validate_snapshot(p)?;
    let v5 = format::migrate::migrate_v4_to_v5(p)?;
    ovp_domain::validate::validate_snapshot(&v5)?;
    Ok(v5)
}
pub fn edit(p: &Project, tx: &Transaction) -> OvpResult<Project> {
    let mut reducer = ProjectReducer::new(p.clone(), &tx.branch_id)?;
    reducer.submit(tx, "human", false, None)?;
    Ok(reducer.project)
}

/// A new file uses normal umask-filtered permissions. Existing files keep
/// their mode: a present output is an error, never a permission change.
pub fn write_new(path: &Path, p: &Project) -> OvpResult<()> {
    use std::io::Write;
    let text = format::project_json(p)?;
    parse(&text)?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut f = builder.tempfile_in(dir).map_err(io)?;
    f.write_all(text.as_bytes()).map_err(io)?;
    f.as_file().sync_all().map_err(io)?;
    f.persist_noclobber(path).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            OvpError::new(
                ErrorCode::InvalidInput,
                format!("output already exists: {}", path.display()),
            )
            .with_path(path.display().to_string())
        } else {
            io(e.error)
        }
    })?;
    Ok(())
}

fn package_dir(dir: &Path) -> OvpResult<()> {
    if dir.is_symlink() || !dir.is_dir() {
        return Err(
            OvpError::new(ErrorCode::InvalidInput, "package must be a directory")
                .with_path(dir.display().to_string()),
        );
    }
    Ok(())
}

fn package_snapshot(dir: &Path) -> OvpResult<(Project, String)> {
    package_dir(dir)?;
    let file = dir.join("project.json");
    if file.is_symlink() || !file.is_file() {
        return Err(invalid("expected a regular project.json file").with_path("project.json"));
    }
    let text = fs::read_to_string(file).map_err(io)?;
    let p = parse(&text)?;
    if p.schema_version != format::V5_SCHEMA_VERSION {
        return Err(invalid("package operations require V5"));
    }
    Ok((p, format::sha256_hex(text.as_bytes())))
}

/// Refresh the content-addressed index, guarding against concurrent saves.
pub fn index_segments(dir: &Path) -> OvpResult<Value> {
    let (p, hash) = package_snapshot(dir)?;
    let stats = segments::publish_bound(dir, &p, &hash, || {
        let path = format::media_path::resolve(dir, "project.json", None)?;
        if format::media_path::content_hash(&path, false, |_, _| {})? != hash {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "project changed during indexing",
            ));
        }
        Ok(())
    })?;
    Ok(json!({"newChunks": stats.new_chunks, "reusedChunks": stats.reused_chunks}))
}

fn sidecar(dir: &Path, name: &str, schema: &jsonschema::Validator) -> OvpResult<Option<Value>> {
    let file = dir.join(name);
    if file.is_symlink() {
        return Err(invalid("linked package record").with_path(name));
    }
    if !file.try_exists().map_err(io)? {
        return Ok(None);
    }
    let text = fs::read_to_string(&file).map_err(io)?;
    let value = format::parse_strict_json(&text)?;
    schema
        .validate(&value)
        .map_err(|e| invalid(e.masked()).with_path(format!("{name}{}", e.instance_path)))?;
    Ok(Some(value))
}

/// Verify the current snapshot and all chunks, portable media, timing and LUTs.
/// Collection and history are historical records. Check their structure here,
/// leaving full revision replay to the session importer.
pub fn validate_package(dir: &Path) -> OvpResult<Value> {
    static COLLECTION: LazyLock<jsonschema::Validator> =
        LazyLock::new(|| compile(include_str!("../schemas/collection.schema.json")));
    static HISTORY: LazyLock<jsonschema::Validator> =
        LazyLock::new(|| compile(include_str!("../schemas/history.schema.json")));
    let (p, hash) = package_snapshot(dir)?;
    let rebuilt = segments::load_bound(dir, &hash)?;
    if rebuilt != p {
        return Err(OvpError::new(
            ErrorCode::RevisionConflict,
            "segment snapshot does not match project.json",
        )
        .with_path("segments/index.json"));
    }
    let collection = sidecar(dir, "collection.json", &COLLECTION)?;
    let history = sidecar(dir, "history.json", &HISTORY)?;
    if collection.is_some_and(|info| info["includesHistory"] != history.is_some()) {
        return Err(invalid("history.json does not match includesHistory")
            .with_path("collection.json/includesHistory"));
    }
    if history.is_some_and(|archive| archive["root"]["projectId"] != p.project_id) {
        return Err(invalid("history belongs to a different project")
            .with_path("history.json/root/projectId"));
    }
    format::material::verify_material(dir, &p)?;
    Ok(
        json!({"valid": true, "package": true, "projectId": p.project_id,
        "revision": p.revision, "schemaVersion": p.schema_version,
        "digest": format::digest_serialize(&p)?}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_retime_and_edit() {
        let p = parse(include_str!("../examples/project.json")).unwrap();
        let tx = format::parse_dto(include_str!("../examples/reverse.json")).unwrap();
        let q = edit(&p, &tx).unwrap();
        assert_eq!(q.sequences["main"].clips["opening"].speed.n, -1);
        assert_eq!(parse(&format::to_pretty_json(&q).unwrap()).unwrap(), q);
        assert!(edit(&q, &tx).is_err());
    }
    #[test]
    fn registered_motion_is_standalone_and_required() {
        let p = parse(include_str!("../examples/project.json")).unwrap();
        let tx = format::parse_dto(include_str!("../examples/motion.json")).unwrap();
        let mut q = edit(&p, &tx).unwrap();
        let digest = format::sha256_hex(include_bytes!("../motion.json"));
        assert_eq!(digest, motion::package_hash());
        assert_eq!(q.required_features, [motion::FEATURE]);
        assert_eq!(parse(&format::to_pretty_json(&q).unwrap()).unwrap(), q);
        let mut bad = q.clone();
        bad.required_features.clear();
        assert!(parse(&format::to_pretty_json(&bad).unwrap()).is_err());
        let fx = q
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("pulse")
            .unwrap()
            .effects
            .get_mut("tone")
            .unwrap();
        fx.params.insert("program".into(), json!("rgb add"));
        assert!(parse(&format::to_pretty_json(&q).unwrap()).is_err());
    }

    #[test]
    fn unsupported_features_and_unknown_metadata() {
        let mut p = parse(include_str!("../examples/project.json")).unwrap();
        p.extensions = Some(format::parse_dto(r#"{"example.future":{"label":"keep"}}"#).unwrap());
        assert_eq!(parse(&format::to_pretty_json(&p).unwrap()).unwrap(), p);
        p.required_features.push("example.future".into());
        assert_eq!(
            parse(&format::to_pretty_json(&p).unwrap())
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedFeature
        );
    }
    fn example_v5() -> Project {
        let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let p = parse(&std::fs::read_to_string(manifest.join("examples/project.json")).unwrap())
            .unwrap();
        assert_eq!(p.schema_version, format::V5_SCHEMA_VERSION);
        p
    }
    fn stage_package(p: &Project) -> tempfile::TempDir {
        let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Pkg.ovp");
        std::fs::create_dir(&dir).unwrap();
        for asset in p.assets.values() {
            let target = dir.join(&asset.uri);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(
                manifest
                    .join("examples/media")
                    .join(target.file_name().unwrap()),
                &target,
            )
            .unwrap();
        }
        write_new(&dir.join("project.json"), p).unwrap();
        root
    }
    #[test]
    fn index_reports_camel_case_and_package_validates() {
        let p = example_v5();
        let root = stage_package(&p);
        let dir = root.path().join("Pkg.ovp");
        let stats = index_segments(&dir).unwrap();
        let keys: Vec<&str> = stats
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["newChunks", "reusedChunks"]);
        assert!(stats["newChunks"].as_u64().unwrap() > 0);
        let again = index_segments(&dir).unwrap();
        assert_eq!(again["newChunks"].as_u64().unwrap(), 0);
        assert_eq!(
            again["reusedChunks"].as_u64().unwrap(),
            stats["newChunks"].as_u64().unwrap() + stats["reusedChunks"].as_u64().unwrap()
        );
        let report = validate_package(&dir).unwrap();
        assert_eq!(report["valid"], true);
        assert_eq!(report["package"], true);
        assert_eq!(report["projectId"].as_str().unwrap(), p.project_id);
    }
    #[test]
    fn damaged_chunk_fails_package_validation() {
        let p = example_v5();
        let root = stage_package(&p);
        let dir = root.path().join("Pkg.ovp");
        index_segments(&dir).unwrap();
        assert!(validate_package(&dir).is_ok());
        let seg = dir.join("segments");
        let victim = std::fs::read_dir(&seg)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .find(|n| n.ends_with(".json") && n != "index.json")
            .unwrap();
        let mut bad = std::fs::read(seg.join(&victim)).unwrap();
        bad[0] ^= 0xff;
        std::fs::write(seg.join(&victim), &bad).unwrap();
        assert_eq!(
            validate_package(&dir).unwrap_err().code,
            ErrorCode::HashMismatch
        );
    }
    #[test]
    fn stale_binding_fails_package_validation() {
        let mut p = example_v5();
        let root = stage_package(&p);
        let dir = root.path().join("Pkg.ovp");
        index_segments(&dir).unwrap();
        p.name = format!("{} (edited)", p.name);
        std::fs::write(
            dir.join("project.json"),
            format::to_pretty_json(&p).unwrap(),
        )
        .unwrap();
        assert_eq!(
            validate_package(&dir).unwrap_err().code,
            ErrorCode::RevisionConflict
        );
    }
    #[test]
    fn write_new_refuses_existing_output() {
        let p = example_v5();
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("out.json");
        write_new(&out, &p).unwrap();
        let before = std::fs::read(&out).unwrap();
        let err = write_new(&out, &p).unwrap_err();
        assert!(!err.retryable);
        assert!(err.path.is_some());
        assert_eq!(std::fs::read(&out).unwrap(), before);
    }
    #[test]
    fn plain_read_supports_offline_media() {
        let p = example_v5();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Doc.ovp");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("project.json"),
            format::to_pretty_json(&p).unwrap(),
        )
        .unwrap();
        assert_eq!(read(&dir).unwrap(), p);
    }
}
