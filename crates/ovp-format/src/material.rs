//! Verify the portable files of an already validated project without a host.
use crate::{
    digest_serialize, media_path, parse_dto, to_pretty_json, ErrorCode, OvpError, OvpResult,
    Project, Stream,
};
use ovp_time::Rational;
use serde_json::Value;
use std::{fs, path::Path};

fn io(e: impl ToString) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}
fn mismatch(e: impl ToString) -> OvpError {
    OvpError::new(ErrorCode::HashMismatch, e.to_string())
}
pub fn timing(
    root: &Path,
    hash: &str,
    asset: &str,
    id: &str,
    time_base: ovp_time::WireRational,
) -> OvpResult<String> {
    if !crate::is_valid_hash(hash) {
        return Err(mismatch("invalid timing hash"));
    }
    let rel = format!("timing/{hash}.json");
    let path = media_path::resolve(root, &rel, None)?;
    let index: ovp_time::PresentationIndex = parse_dto(&fs::read_to_string(path).map_err(io)?)?;
    if digest_serialize(&index)? != hash || index.time_base != time_base {
        return Err(mismatch(&rel));
    }
    index.lookup_verified(asset, id, Rational::ZERO)?;
    to_pretty_json(&index)
}

/// Check local portability independently of any existing external-file permission.
pub fn verify_material(root: &Path, p: &Project) -> OvpResult<()> {
    verify_with_cache(root, p, &mut std::collections::HashMap::new())
}

pub fn verify_with_cache(
    root: &Path,
    p: &Project,
    hashes: &mut std::collections::HashMap<
        (std::path::PathBuf, u64, std::time::SystemTime),
        String,
    >,
) -> OvpResult<()> {
    let root = root.canonicalize().map_err(io)?;
    for c in p.sequences.values().flat_map(|s| s.clips.values()) {
        for fx in c.effects.values().filter(|e| e.effect_type == "color.lut") {
            let uri = fx
                .params
                .get("lutPath")
                .and_then(Value::as_str)
                .ok_or_else(|| mismatch("missing LUT path"))?;
            let lut = media_path::resolve(&root, uri, None)?;
            let hash = media_path::content_hash(&lut, false, |_, _| {})?;
            if uri != format!("color/luts/{hash}.cube") {
                return Err(mismatch("uncollected or changed LUT"));
            }
        }
    }
    for (id, a) in &p.assets {
        if Path::new(&a.uri).is_absolute() {
            return Err(mismatch("package references an absolute asset path")
                .with_path(format!("/assets/{id}/uri")));
        }
        let path = media_path::resolve(&root, &a.uri, None)?;
        if !path.starts_with(&root) {
            return Err(mismatch("media outside package"));
        }
        let meta = path.metadata().map_err(io)?;
        let key = (path.clone(), meta.len(), meta.modified().map_err(io)?);
        let digest = match hashes.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(media_path::content_hash(&path, false, |_, _| {})?)
            }
        };
        if *digest != a.sha256 {
            return Err(mismatch(format!("offline or changed asset {}", a.name))
                .with_path(format!("/assets/{id}/uri")));
        }
        for (id, stream) in &a.streams {
            if let Stream::Video {
                index_hash: Some(hash),
                time_base,
                ..
            } = stream
            {
                timing(&root, hash, &a.sha256, id, *time_base)?;
            }
        }
    }
    Ok(())
}
