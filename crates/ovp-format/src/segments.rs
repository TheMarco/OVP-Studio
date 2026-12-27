//! Incremental directory snapshot SDK (V5 baseline).
//!
//! Layout inside `dir/segments/`:
//! - `<sha256>.json`: immutable content chunks (canonical JSON bytes; the file
//!   name is the SHA-256 of its bytes). Verified on every read before parsing.
//! - `index.json`: non-addressed manifest published last via an atomic
//!   tempfile persist. Chunk references must be bare 64-char lowercase hex
//!   digests, so file content can never point outside `segments/`.
//!
//! The project record (everything but `sequences`) is stored complete in one
//! meta chunk. Each sequence stores its clips map sharded into 16 sparse
//! deterministic hash buckets keyed by clip id, so renaming one clip rewrites
//! exactly one bucket chunk plus `index.json`; unchanged sequences and buckets
//! are reused as-is. `project.json` is never touched.

use crate::error::{ErrorCode, OvpError, OvpResult};
use crate::jcs::{canonical_json, sha256_hex};
use crate::model::{Clip, Project, Sequence};
use crate::strict_json::parse_strict_json;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

const INDEX_NAME: &str = "index.json";
const LOCK_NAME: &str = ".segments.lock";
const INDEX_FORMAT: &str = "ovp-segments";
const INDEX_VERSION: u32 = 1;
const N_BUCKETS: usize = 16;

/// Serializable counters for one [`save`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveStats {
    /// Chunk files written by this call (one bucket per edited bucket, etc.).
    pub new_chunks: usize,
    /// Addressed chunks already on disk with matching bytes, left untouched.
    pub reused_chunks: usize,
}

impl SaveStats {
    pub fn total_chunks(self) -> usize {
        self.new_chunks + self.reused_chunks
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SeqRef {
    meta: String,
    clips: Vec<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    snapshot: String,
    format: String,
    version: u32,
    meta: String,
    sequences: BTreeMap<String, SeqRef>,
}

/// Save `project` as an incremental snapshot under `dir/segments/`.
///
/// Reuses identical chunks and reclaims obsolete chunks after publication.
/// Never modifies `project.json`. Returns counts of written vs reused chunks.
pub fn save(dir: &Path, project: &Project) -> OvpResult<SaveStats> {
    save_bound(
        dir,
        project,
        &sha256_hex(crate::project_json(project)?.as_bytes()),
    )
}

/// Bind the manifest to exactly the portable bytes being published.
pub fn save_bound(dir: &Path, project: &Project, snapshot: &str) -> OvpResult<SaveStats> {
    publish_bound(dir, project, snapshot, || Ok(()))
}

/// Hold the same writer lock for staging, the caller's final disk guard and
/// snapshot replacement, publication of the index, and removal of obsolete chunks.
/// A failed guard must leave every reference in the previous manifest readable.
pub fn publish_bound(
    dir: &Path,
    project: &Project,
    snapshot: &str,
    publish_snapshot: impl FnOnce() -> OvpResult<()>,
) -> OvpResult<SaveStats> {
    let seg = seg_dir(dir)?;
    std::fs::create_dir_all(&seg)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, format!("create segments dir: {e}")))?;
    let _writer = segment_lock(&seg, true)?;
    let mut stats = SaveStats {
        new_chunks: 0,
        reused_chunks: 0,
    };

    // Avoid serializing the entire clip graph twice on large edits.
    let mut project_value = serde_json::json!({
        "format":project.format,"schemaVersion":project.schema_version,"projectId":project.project_id,
        "revision":project.revision,"name":project.name,"blendSpace":project.blend_space,
        "audioRate":project.audio_rate,"color":project.color,"mainSequenceId":project.main_sequence_id,
        "assets":project.assets,"requiredFeatures":project.required_features,"styles":project.styles,
        "sequences":{}
    });
    if let Some(e) = &project.extensions {
        project_value["extensions"] = to_value(e)?;
    }
    let meta = store_chunk(&seg, &project_value, &mut stats)?;

    let mut refs = BTreeMap::new();
    for (id, seq) in &project.sequences {
        let mut seq_value = serde_json::json!({"name":seq.name,"fps":seq.fps,"width":seq.width,
            "height":seq.height,"trackOrder":seq.track_order,"tracks":seq.tracks,
            "markers":seq.markers,"transitions":seq.transitions,"clips":{}});
        if let Some(e) = &seq.extensions {
            seq_value["extensions"] = to_value(e)?;
        }
        let seq_meta = store_chunk(&seg, &seq_value, &mut stats)?;

        let mut buckets: Vec<BTreeMap<&str, &Clip>> = vec![BTreeMap::new(); N_BUCKETS];
        for (clip_id, clip) in &seq.clips {
            buckets[bucket_of(clip_id)].insert(clip_id.as_str(), clip);
        }
        let mut clip_refs = Vec::with_capacity(N_BUCKETS);
        for bucket in &buckets {
            if bucket.is_empty() {
                clip_refs.push(None);
            } else {
                clip_refs.push(Some(store_chunk(&seg, &to_value(bucket)?, &mut stats)?));
            }
        }
        refs.insert(
            id.clone(),
            SeqRef {
                meta: seq_meta,
                clips: clip_refs,
            },
        );
    }

    let index = Index {
        snapshot: snapshot.to_owned(),
        format: INDEX_FORMAT.to_string(),
        version: INDEX_VERSION,
        meta,
        sequences: refs,
    };
    let bytes = canonical_json(&to_value(&index)?)?;
    publish_snapshot()?;
    write_atomic(&seg, INDEX_NAME, bytes.as_bytes())?;
    // A failed cleanup must never make a published save look uncommitted.
    // The next save retries the entire sweep, including interrupted writes.
    reclaim_unreferenced(&seg, &index);
    Ok(stats)
}

fn segment_lock(seg: &Path, exclusive: bool) -> OvpResult<Option<File>> {
    let path = seg.join(LOCK_NAME);
    let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, format!("segment lock: {e}"));
    if path.is_symlink() {
        return Err(invalid("linked segment lock"));
    }
    let result = OpenOptions::new()
        .read(true)
        .write(exclusive)
        .create(exclusive)
        .open(path);
    let file = match result {
        // Existing portable documents can be opened on read-only volumes.
        Err(e) if !exclusive && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        result => result.map_err(io)?,
    };
    if exclusive {
        file.lock()
    } else {
        file.lock_shared()
    }
    .map_err(io)?;
    Ok(Some(file))
}

fn reclaim_unreferenced(seg: &Path, index: &Index) {
    let mut live = BTreeSet::from([index.meta.as_str()]);
    for seq in index.sequences.values() {
        live.insert(&seq.meta);
        live.extend(seq.clips.iter().flatten().map(String::as_str));
    }
    let Ok(entries) = fs::read_dir(seg) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(hash) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        if !crate::is_valid_hash(hash)
            || live.contains(hash)
            || !entry.file_type().is_ok_and(|t| t.is_file())
        {
            continue;
        }
        // Leave foreign files, symlinks and damaged files for inspection.
        if crate::media_path::content_hash(&entry.path(), false, |_, _| {}).is_ok_and(|h| h == hash)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Load the full project snapshot from `dir/segments/`.
pub fn load(dir: &Path) -> OvpResult<Project> {
    load_full(dir, None)
}

/// Reconstruct only if this exact project.json generation is still current.
pub fn load_bound(dir: &Path, snapshot: &str) -> OvpResult<Project> {
    load_full(dir, Some(snapshot))
}

fn load_full(dir: &Path, snapshot: Option<&str>) -> OvpResult<Project> {
    let seg = seg_dir(dir)?;
    let _reader = segment_lock(&seg, false)?;
    let index = read_index(&seg)?;
    if let Some(expected) = snapshot {
        let path = crate::media_path::resolve(dir, "project.json", None)?;
        if index.snapshot != expected
            || crate::media_path::content_hash(&path, false, |_, _| {})? != expected
        {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "segment index does not match project.json",
            )
            .with_path("segments/index.json"));
        }
    }
    let mut project_value = read_chunk(&seg, &index.meta)?;
    let mut sequences = Map::new();
    for (id, seq_ref) in &index.sequences {
        sequences.insert(id.clone(), load_sequence_value(&seg, seq_ref)?);
    }
    if !project_value.is_object() {
        return Err(invalid("bad project header"));
    }
    project_value["sequences"] = Value::Object(sequences);
    serde_json::from_value(project_value).map_err(|e| {
        OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("snapshot schema error: {e}"),
        )
    })
}

/// Load one sequence without reading any other sequence's chunks.
pub fn load_sequence(dir: &Path, id: &str) -> OvpResult<Sequence> {
    let seg = seg_dir(dir)?;
    let _reader = segment_lock(&seg, false)?;
    let index = read_index(&seg)?;
    let seq_ref = index.sequences.get(id).ok_or_else(|| {
        OvpError::new(
            ErrorCode::NotFound,
            format!("sequence '{id}' not in snapshot"),
        )
        .with_path(id)
    })?;
    let value = load_sequence_value(&seg, seq_ref)?;
    serde_json::from_value(value).map_err(|e| {
        OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("snapshot schema error: {e}"),
        )
    })
}

fn load_sequence_value(seg: &Path, seq_ref: &SeqRef) -> OvpResult<Value> {
    if seq_ref.clips.len() != N_BUCKETS {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "bad clip bucket count in index",
        ));
    }
    let mut seq_value = read_chunk(seg, &seq_ref.meta)?;
    let mut clips = Map::new();
    if !seq_value.is_object() {
        return Err(invalid("bad sequence header"));
    }
    for (slot, entry) in seq_ref.clips.iter().enumerate() {
        let Some(bucket_ref) = entry else { continue };
        let bucket = read_chunk(seg, bucket_ref)?;
        let obj = bucket.as_object().ok_or_else(|| {
            OvpError::new(ErrorCode::SchemaInvalid, "clip bucket is not an object")
        })?;
        for (k, v) in obj {
            if bucket_of(k) != slot || !crate::is_valid_id(k) {
                return Err(invalid("wrong clip bucket or invalid identifier"));
            }
            clips.insert(k.clone(), v.clone());
        }
    }
    seq_value["clips"] = Value::Object(clips);
    Ok(seq_value)
}

/// Deterministic bucket for a clip id: first SHA-256 byte mod [`N_BUCKETS`].
fn bucket_of(clip_id: &str) -> usize {
    let digest = sha256_hex(clip_id.as_bytes());
    let byte = u8::from_str_radix(&digest[..2], 16).unwrap_or(0);
    byte as usize % N_BUCKETS
}

fn seg_dir(dir: &Path) -> OvpResult<PathBuf> {
    let path = dir.join("segments");
    if path.is_symlink() {
        return Err(invalid("linked segment directory"));
    }
    Ok(path)
}

fn to_value<T: Serialize>(v: &T) -> OvpResult<Value> {
    serde_json::to_value(v)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("serialize error: {e}")))
}

/// Write canonical bytes as `<sha256>.json`, reusing the file when the exact
/// bytes are already on disk. Returns the digest.
fn store_chunk(seg: &Path, value: &Value, stats: &mut SaveStats) -> OvpResult<String> {
    let bytes = canonical_json(value)?;
    let digest = sha256_hex(bytes.as_bytes());
    let path = seg.join(format!("{digest}.json"));
    if path.is_symlink() {
        return Err(invalid("linked segment"));
    }
    if std::fs::read(&path)
        .map(|old| sha256_hex(&old) == digest)
        .unwrap_or(false)
    {
        stats.reused_chunks += 1;
    } else {
        write_atomic(seg, &format!("{digest}.json"), bytes.as_bytes())?;
        stats.new_chunks += 1;
    }
    Ok(digest)
}

/// Read a chunk by digest: the reference must be a bare lowercase hex digest
/// (no separators, so it always resolves inside `segments/`), the file must
/// exist, its bytes must hash back to the digest, and it must be strict JSON.
fn read_chunk(seg: &Path, digest: &str) -> OvpResult<Value> {
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(
            OvpError::new(ErrorCode::SchemaInvalid, "bad chunk reference in snapshot")
                .with_path(digest),
        );
    }
    if seg.join(format!("{digest}.json")).is_symlink() {
        return Err(invalid("linked segment"));
    }
    let bytes = std::fs::read(seg.join(format!("{digest}.json"))).map_err(|e| {
        OvpError::new(ErrorCode::IoFailure, format!("missing snapshot chunk: {e}"))
            .with_path(digest)
    })?;
    if sha256_hex(&bytes) != digest {
        return Err(
            OvpError::new(ErrorCode::HashMismatch, "snapshot chunk hash mismatch")
                .with_path(digest),
        );
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| OvpError::new(ErrorCode::SchemaInvalid, "snapshot chunk is not UTF-8"))?;
    parse_strict_json(text)
}

fn invalid(msg: &str) -> OvpError {
    OvpError::new(ErrorCode::SchemaInvalid, msg)
}

/// Refuse a stale index after an external edit or interrupted save.
pub fn load_current_sequence(dir: &Path, id: &str) -> OvpResult<Sequence> {
    let seg = seg_dir(dir)?;
    let _reader = segment_lock(&seg, false)?;
    let index = read_index(&seg)?;
    let path = crate::media_path::resolve(dir, "project.json", None)?;
    if crate::media_path::content_hash(&path, false, |_, _| {})? != index.snapshot {
        return Err(OvpError::new(
            ErrorCode::RevisionConflict,
            "segment index does not match project.json",
        ));
    }
    let seq = index
        .sequences
        .get(id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "unknown sequence"))?;
    serde_json::from_value(load_sequence_value(&seg, seq)?).map_err(|e| invalid(&e.to_string()))
}

fn read_index(seg: &Path) -> OvpResult<Index> {
    if seg.join(INDEX_NAME).is_symlink() {
        return Err(invalid("linked index"));
    }
    let bytes = std::fs::read(seg.join(INDEX_NAME)).map_err(|e| {
        OvpError::new(ErrorCode::IoFailure, format!("missing snapshot index: {e}"))
            .with_path(INDEX_NAME)
    })?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| OvpError::new(ErrorCode::SchemaInvalid, "snapshot index is not UTF-8"))?;
    let value = parse_strict_json(text)?;
    let index: Index = serde_json::from_value(value)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("bad snapshot index: {e}")))?;
    if index.format != INDEX_FORMAT || index.version != INDEX_VERSION {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "unsupported snapshot version",
        ));
    }
    Ok(index)
}

/// Publish `name` atomically: fully written to a tempfile in the same
/// directory first, then persisted so `index.json` appears last and whole.
fn write_atomic(seg: &Path, name: &str, bytes: &[u8]) -> OvpResult<()> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut tmp = builder
        .tempfile_in(seg)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, format!("snapshot tmp file: {e}")))?;
    use std::io::Write as _;
    tmp.write_all(bytes)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, format!("snapshot write: {e}")))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    tmp.persist(seg.join(name))
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, format!("snapshot publish: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_dto;
    use std::path::PathBuf;

    fn fixture_project() -> Project {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../OVP-Developer-Kit-v4/fixture/project.json");
        parse_dto(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn chunk_names(seg: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(seg)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n != INDEX_NAME && n != LOCK_NAME)
            .collect();
        names.sort();
        names
    }

    #[test]
    fn roundtrip_fixture() {
        let project = fixture_project();
        let dir = tempfile::tempdir().unwrap();
        let stats = save(dir.path(), &project).unwrap();
        assert!(stats.new_chunks > 0 && stats.reused_chunks == 0);
        assert!(dir.path().join("project.json").try_exists().unwrap() == false);
        assert_eq!(load(dir.path()).unwrap(), project);
        let again = save(dir.path(), &project).unwrap();
        assert_eq!(again.new_chunks, 0);
        assert_eq!(again.reused_chunks, stats.new_chunks);
    }

    #[test]
    fn one_clip_rename_rewrites_single_bucket() {
        let mut project = fixture_project();
        let dir = tempfile::tempdir().unwrap();
        let first = save(dir.path(), &project).unwrap();
        let seq = project.sequences.get_mut("main").unwrap();
        let clip_id = seq.clips.keys().next().unwrap().clone();
        seq.clips.get_mut(&clip_id).unwrap().name = "Renamed".to_string();
        let second = save(dir.path(), &project).unwrap();
        assert_eq!(
            second.new_chunks, 1,
            "only the renamed clip's bucket is new"
        );
        let seg = dir.path().join("segments");
        assert_eq!(chunk_names(&seg).len(), first.new_chunks);
        assert_eq!(second.total_chunks(), first.total_chunks());
        assert_eq!(load(dir.path()).unwrap(), project);
    }

    #[test]
    fn failed_publish_preserves_live_chunks_and_next_save_sweeps_orphans() {
        let project = fixture_project();
        let dir = tempfile::tempdir().unwrap();
        let first = save(dir.path(), &project).unwrap();
        let seg = dir.path().join("segments");
        let mut next = project.clone();
        next.revision += 1;
        next.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .values_mut()
            .next()
            .unwrap()
            .name = "New".into();
        let stopped = publish_bound(dir.path(), &next, &"a".repeat(64), || {
            Err(invalid("changed"))
        });
        assert!(stopped.is_err());
        assert_eq!(load(dir.path()).unwrap(), project);
        let unrelated = seg.join("notes.json");
        fs::write(&unrelated, b"keep").unwrap();
        next.revision += 1;
        save(dir.path(), &next).unwrap();
        assert_eq!(load(dir.path()).unwrap(), next);
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
        assert_eq!(chunk_names(&seg).len(), first.new_chunks + 1);
    }

    #[test]
    fn missing_and_corrupt_chunks_fail() {
        let project = fixture_project();
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &project).unwrap();
        let seg = dir.path().join("segments");
        let victim = chunk_names(&seg).into_iter().next().unwrap();
        let bytes = std::fs::read(seg.join(&victim)).unwrap();

        std::fs::remove_file(seg.join(&victim)).unwrap();
        assert!(load(dir.path()).is_err());

        let mut bad = bytes.clone();
        bad[0] ^= 0xff;
        std::fs::write(seg.join(&victim), &bad).unwrap();
        let err = load(dir.path()).unwrap_err();
        assert_eq!(err.code, ErrorCode::HashMismatch);
    }

    #[test]
    fn load_sequence_skips_other_sequence() {
        let mut project = fixture_project();
        let mut second = project.sequences.get("main").unwrap().clone();
        second.name = "Second cut".to_string();
        // Rename the clip inside the copy so its bucket chunk differs from main's.
        let clip_id = second.clips.keys().next().unwrap().clone();
        second.clips.get_mut(&clip_id).unwrap().name = "Other".to_string();
        project.sequences.insert("second".to_string(), second);
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &project).unwrap();

        let seg = dir.path().join("segments");
        let index_text = std::fs::read_to_string(seg.join(INDEX_NAME)).unwrap();
        let index: Value = serde_json::from_str(&index_text).unwrap();
        let seqs = index["sequences"].as_object().unwrap();
        // Delete only chunks unique to "second": anything "main" still needs stays.
        let mut keep = std::collections::HashSet::new();
        keep.insert(seqs["main"]["meta"].as_str().unwrap().to_string());
        for b in seqs["main"]["clips"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|b| b.as_str())
        {
            keep.insert(b.to_string());
        }
        for (key, seq_ref) in seqs {
            if key != "main" {
                let mut doomed = vec![seq_ref["meta"].as_str().unwrap().to_string()];
                for b in seq_ref["clips"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|b| b.as_str())
                {
                    doomed.push(b.to_string());
                }
                for digest in doomed {
                    if !keep.contains(&digest) {
                        std::fs::remove_file(seg.join(format!("{digest}.json"))).unwrap();
                    }
                }
            }
        }
        assert!(load(dir.path()).is_err());
        let seq = load_sequence(dir.path(), "main").unwrap();
        assert_eq!(seq, *project.sequences.get("main").unwrap());
        assert!(load_sequence(dir.path(), "nope").is_err());
    }
}
