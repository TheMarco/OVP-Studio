//! Create the alternate only after the portrait plan validates. Both editors
//! use the same revision check and publish the cut with its first edit.
use ovp_format::{ErrorCode, OvpError, OvpResult, Transaction};
use ovp_session::{Grant, SessionHost};
use serde_json::{json, Value};
use std::path::Path;

pub fn create_alternate(
    host: &SessionHost,
    grant: &Grant,
    dir: &Path,
    source: &str,
    revision: i64,
    follow: bool,
) -> OvpResult<Value> {
    let project = host.preview_head(grant, source)?;
    if project.revision != revision {
        return Err(OvpError::new(
            ErrorCode::RevisionConflict,
            "The cut changed. Start portrait conversion again.",
        ));
    }
    let id = format!("vertical_{}", chrono::Utc::now().timestamp_millis());
    let mut result = ovp_plan::studio::request(
        &project,
        dir,
        &id,
        &json!({"action":"portrait", "follow":follow}),
    )?;
    let raw = result["transaction"].take();
    if raw.is_null() {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "This cut is already portrait and needs no framing changes.",
        ));
    }
    let tx: Transaction = serde_json::from_value(raw)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()))?;
    // The writer rechecks the base revision after any long face analysis.
    host.branch_create_with_commit(grant, source, &tx)?;
    let mut report = result["report"].take();
    report["branchId"] = json!(id);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::Project;

    #[test]
    fn portrait_never_creates_a_landscape_copy_on_failure() {
        let mut project: Project = serde_json::from_str(include_str!(
            "../../../OVP-Developer-Kit-v5/examples/project.json"
        ))
        .unwrap();
        for locked in [true, false] {
            project
                .sequences
                .get_mut("main")
                .unwrap()
                .tracks
                .get_mut("v1")
                .unwrap()
                .locked = locked;
            let tmp = tempfile::tempdir().unwrap();
            let host =
                SessionHost::open(tmp.path().join("cut.sqlite"), Some(&project), None).unwrap();
            let human = host.local_reviewer();
            host.branch_create(&human, "draft", "main", None).unwrap();
            let create = |branch: &str, revision| {
                create_alternate(&host, &human, tmp.path(), branch, revision, false)
            };
            assert_eq!(
                create("draft", 1).unwrap_err().code,
                ErrorCode::RevisionConflict
            );
            assert_eq!(host.inspect(&human, "main").unwrap().branches.len(), 2);
            if locked {
                assert_eq!(create("draft", 0).unwrap_err().code, ErrorCode::TrackLocked);
                assert_eq!(host.inspect(&human, "main").unwrap().branches.len(), 2);
                continue;
            }
            let report = create("draft", 0).unwrap();
            let id = report["branchId"].as_str().unwrap();
            let next = host.snapshot(&human, None, id).unwrap();
            assert_eq!(next.revision, 1);
            assert_eq!(
                (next.sequences["main"].width, next.sequences["main"].height),
                (1080, 1920)
            );
            assert_eq!(host.snapshot(&human, None, "draft").unwrap(), project);
            assert_eq!(host.snapshot(&human, None, "main").unwrap(), project);
            assert!(create(id, next.revision).is_err());
            assert_eq!(host.inspect(&human, "main").unwrap().branches.len(), 3);
        }
    }
}
