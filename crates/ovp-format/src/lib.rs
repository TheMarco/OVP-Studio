//! OVP v4 (4.0.0-draft.1) strict JSON parser, RFC 8785 JCS canonicalization,
//! Serde wire models, closed error codes, and lossless v3 -> v4 migration.

pub mod error;
pub mod jcs;
pub mod material;
pub mod media_path;
pub mod migrate;
pub mod model;
pub mod segments;
pub mod strict_json;

pub use error::{AffectedRange, ErrorCode, OvpError, OvpResult, RangeUnit};
pub use jcs::{
    canonical_json, canonical_serialize, digest_json, digest_serialize, now_utc_iso, sha256_hex,
    to_pretty_json,
};
pub use migrate::{migrate_v3_to_v4, MigrationReport};
pub use model::*;
pub use strict_json::parse_strict_json;

/// Parse a strict UTF-8 JSON document directly into a typed OVP v4 DTO.
pub fn parse_dto<T: serde::de::DeserializeOwned>(input: &str) -> OvpResult<T> {
    let val = parse_strict_json(input)?;
    serde_json::from_value(val)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("schema error: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn kit_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4")
    }

    #[test]
    fn parses_v4_fixtures_and_matches_node_jcs_exactly() {
        let proj_str = std::fs::read_to_string(kit_root().join("fixture/project.json")).unwrap();
        let proj: Project = parse_dto(&proj_str).unwrap();
        assert_eq!(proj.schema_version, SCHEMA_VERSION);
        assert_eq!(proj.project_id, "film");

        let trim: Transaction =
            parse_dto(&std::fs::read_to_string(kit_root().join("fixture/trim.json")).unwrap())
                .unwrap();
        assert_eq!(trim.operations.len(), 1);

        let grade: Transaction =
            parse_dto(&std::fs::read_to_string(kit_root().join("examples/grade.json")).unwrap())
                .unwrap();
        assert_eq!(grade.transaction_id, "grade");

        // Cross-check RFC 8785 JCS canonical bytes directly against Node.js (including surrogate pairs, -0.0, 1e-7, 1e-6, -1.0)
        let tricky = parse_strict_json(
            r#"[{"😀":1,"\ue000":-1.0,"z":0.0000001,"a":1e-6,"x":-0.0,"big":1e21,"twenty":1e20}]"#,
        );
        // Note: 1e21 and 1e20 are integral floats > MAX_SAFE_INT so strict parser rejects them as NUMBER_RANGE!
        assert_eq!(tricky.unwrap_err().code, ErrorCode::NumberRange);

        let vector = serde_json::json!([
            serde_json::to_value(&proj).unwrap(),
            {"😀": 1, "\u{e000}": -1.0, "z": 0.0000001_f64, "a": 1e-6_f64, "x": -0.0_f64},
            serde_json::to_value(&grade).unwrap()
        ]);
        let rust_jcs = canonical_json(&vector).unwrap();

        let js = r#"const f=x=>Array.isArray(x)?'['+x.map(f).join(',')+']':x&&typeof x==='object'?'{'+Object.keys(x).sort().map(k=>JSON.stringify(k)+':'+f(x[k])).join(',')+'}':JSON.stringify(x);process.stdout.write(f(JSON.parse(require('fs').readFileSync(0,'utf8'))))"#;
        let out = Command::new("node")
            .args(["-e", js])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                child
                    .stdin
                    .as_mut()
                    .unwrap()
                    .write_all(serde_json::to_string(&vector).unwrap().as_bytes())?;
                child.wait_with_output()
            })
            .unwrap();
        assert!(out.status.success());
        let node_jcs = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            rust_jcs, node_jcs,
            "Rust JCS must match Node.js byte-for-byte"
        );

        // Also check rehearsal transactionDigest parity with evidence/rehearsal.json!
        let reh: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(kit_root().join("evidence/rehearsal.json")).unwrap(),
        )
        .unwrap();
        let expected_grade_digest = reh["oldReview"]["requestDigest"].as_str().unwrap();
        assert_eq!(digest_serialize(&grade).unwrap(), expected_grade_digest);
    }

    #[test]
    fn strict_parser_rejects_duplicates_bom_nonfinite_and_float_for_int() {
        assert_eq!(
            parse_strict_json(r#"{"a":1,"a":2}"#).unwrap_err().code,
            ErrorCode::DuplicateKey
        );
        assert_eq!(
            parse_strict_json("NaN").unwrap_err().code,
            ErrorCode::NumberRange
        );
        assert_eq!(
            parse_strict_json("-Infinity").unwrap_err().code,
            ErrorCode::NumberRange
        );
        assert_eq!(
            parse_strict_json("9007199254740992").unwrap_err().code,
            ErrorCode::NumberRange
        );
        assert_eq!(
            parse_strict_json("\u{feff}{}").unwrap_err().code,
            ErrorCode::SchemaInvalid
        );
        // Lexical integer check: 1.0 must NOT deserialize into i64 revision field!
        let mut v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(kit_root().join("fixture/project.json")).unwrap(),
        )
        .unwrap();
        v["revision"] = serde_json::json!(1.0);
        let raw = serde_json::to_string(&v).unwrap();
        assert_eq!(
            parse_dto::<Project>(&raw).unwrap_err().code,
            ErrorCode::SchemaInvalid
        );
    }

    #[test]
    fn migrates_v3_snapshot_to_identical_v4_digest() {
        let v4_str = std::fs::read_to_string(kit_root().join("fixture/project.json")).unwrap();
        let v4: Project = parse_dto(&v4_str).unwrap();
        let mut v3 = serde_json::to_value(&v4).unwrap();
        v3["schemaVersion"] = serde_json::json!("3.0.0-draft.1");
        let dur = v3["assets"]["roll"]["streams"]["picture"]
            .as_object_mut()
            .unwrap()
            .remove("duration")
            .unwrap();
        v3["assets"]["roll"]["duration"] = dur;

        let (migrated, report) = migrate_v3_to_v4(&v3).unwrap();
        assert_eq!(migrated, v4);
        assert_eq!(report.migrated_streams, vec!["roll/picture"]);
        assert_eq!(report.new_digest, digest_serialize(&v4).unwrap());
    }
}

/// Bound the actual stream, including a file growing after it was opened.
pub const PROJECT_LIMIT: u64 = 64 << 20;
pub const HISTORY_LIMIT: u64 = 256 << 20;
/// A published project must always fit the reader. Keep human-readable
/// output when possible, falling back to compact JSON for large documents.
pub fn project_json(project: &Project) -> OvpResult<String> {
    let pretty = to_pretty_json(project)?;
    if pretty.len() as u64 <= PROJECT_LIMIT {
        return Ok(pretty);
    }
    drop(pretty);
    let compact = canonical_serialize(project)?;
    check_document_size("project.json", compact.len(), PROJECT_LIMIT)?;
    Ok(compact)
}

pub fn check_document_size(name: &str, len: usize, limit: u64) -> OvpResult<()> {
    if len as u64 > limit {
        let hint = if name == "history.json" {
            "Collect without history or shorten the history."
        } else {
            "Reduce the project size before saving."
        };
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            format!(
                "{name} exceeds {} MiB. {hint} The previous file was preserved.",
                limit >> 20
            ),
        ));
    }
    Ok(())
}

#[test]
fn document_publication_matches_reader_limits() {
    for (name, limit) in [
        ("project.json", PROJECT_LIMIT),
        ("history.json", HISTORY_LIMIT),
    ] {
        assert!(check_document_size(name, limit as usize, limit).is_ok());
        assert!(check_document_size(name, limit as usize + 1, limit).is_err());
    }
}

pub fn read_document(path: &std::path::Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind, Read};
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    let too_large = || {
        Error::new(
            ErrorKind::InvalidData,
            format!(
                "{} exceeds the document limit of {} MiB",
                path.display(),
                limit >> 20
            ),
        )
    };
    if !meta.is_file() || meta.len() > limit {
        return Err(too_large());
    }
    let mut data = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(data)
}
pub fn read_project_text(path: &std::path::Path) -> std::io::Result<String> {
    String::from_utf8(read_document(path, PROJECT_LIMIT)?)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}
