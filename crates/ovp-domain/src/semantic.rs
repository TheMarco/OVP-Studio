//! V5 semantic diff and three-way merge over typed [`Project`]s.
//!
//! [`diff`] reports one [`Change`] per changed JSON pointer path (stable
//! sorted, `revision` ignored). Rational pairs (`{"n","d"}`) and keyframe
//! arrays (`.../keys`) are atomic: edits inside them are reported at the
//! parent path with whole before/after values, so a merge never blends half
//! a rational or half a keyframe list. Entity identity stays in the path
//! itself (e.g. `/sequences/main/clips/opening/name`).
//!
//! [`merge`] applies disjoint and identical edits, and returns explicit
//! [`Conflict`]s (scalar conflicts, ordering conflicts, delete-vs-edit)
//! with `project: None`. The clean-merged project gets `revision = ours + 1`
//! and must pass [`validate_project`](crate::validate::validate_project)
//! (including overlap checks); a validation failure is returned as a
//! structured [`Conflict`] with `project: None`.

use std::collections::{BTreeMap, BTreeSet};

use ovp_format::{ErrorCode, OvpError, OvpResult, Project};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::diff::{changed_paths, json_equal, project_delta_inputs, read_pointer, write_pointer};
#[cfg(test)]
use crate::validate::validate_project;

/// One semantic change: JSON pointer `path` with whole before/after values.
/// `None` means absent (added when `before` is `None`, removed when `after`
/// is `None`). Entity identity is carried by `path`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
}

/// One unmergeable divergence at `path`, with the three input values.
/// `reason` is `"conflicting edits"`, `"delete-vs-edit"`, or a
/// `merged project invalid (<CODE>): <message>` validation report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conflict {
    pub path: String,
    pub reason: String,
    pub base: Option<Value>,
    pub ours: Option<Value>,
    pub theirs: Option<Value>,
}

/// Three-way merge outcome. `project` is `Some` only for a clean merge that
/// passed validation; any conflict or validation failure yields `None` plus
/// the structured `conflicts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MergeResult {
    pub project: Option<Project>,
    pub conflicts: Vec<Conflict>,
}

fn to_value(p: &Project) -> OvpResult<Value> {
    serde_json::to_value(p).map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()))
}

fn check_compatible(base: &Project, other: &Project) -> OvpResult<()> {
    if base.project_id != other.project_id {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            format!(
                "project id mismatch: {} vs {}",
                base.project_id, other.project_id
            ),
        ));
    }
    if base.format != other.format || base.schema_version != other.schema_version {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            format!(
                "schema mismatch: {}/{} vs {}/{}",
                base.format, base.schema_version, other.format, other.schema_version
            ),
        ));
    }
    Ok(())
}

fn escape_token(k: &str) -> String {
    k.replace('~', "~0").replace('/', "~1")
}

fn unescape_token(tok: &str) -> String {
    tok.replace("~1", "/").replace("~0", "~")
}

fn is_rational(v: &Value) -> bool {
    match v {
        Value::Object(m) => {
            m.len() == 2
                && m.get("n").is_some_and(|n| n.is_number())
                && m.get("d").is_some_and(|d| d.is_number())
        }
        _ => false,
    }
}

fn value_at(root: &Value, path: &str) -> Option<Value> {
    read_pointer(root, path).into_iter().next()
}

/// Coarsen a fine-grained pointer to its atomic unit: the longest proper
/// prefix whose value is a rational pair or an array (keyframe lists,
/// orderings, feature lists). Array edits already surface at the array path
/// via [`changed_paths`]; this mainly folds `.../n` + `.../d` rational halves
/// back into one change.
fn coarsen(base: &Value, other: &Value, path: &str) -> String {
    let toks: Vec<String> = path.split('/').skip(1).map(unescape_token).collect();
    for len in (1..toks.len()).rev() {
        let prefix = format!(
            "/{}",
            toks[..len]
                .iter()
                .map(|t| escape_token(t))
                .collect::<Vec<_>>()
                .join("/")
        );
        let v = value_at(base, &prefix).or_else(|| value_at(other, &prefix));
        if v.as_ref().is_some_and(|v| v.is_array() || is_rational(v)) {
            return prefix;
        }
    }
    path.to_string()
}

/// Semantic diff of two revisions of the same project. Errors on
/// identity (`project_id`) or schema (`format`/`schema_version`) mismatch;
/// `revision` is ignored.
pub fn diff(base: &Project, other: &Project) -> OvpResult<Vec<Change>> {
    check_compatible(base, other)?;
    let base_v = to_value(base)?;
    let other_v = to_value(other)?;
    let (left, right) = project_delta_inputs(base, other)?;
    let mut paths = changed_paths(&left, &right);
    paths.retain(|p| p != "/revision");
    let mut out: BTreeMap<String, Change> = BTreeMap::new();
    for p in paths {
        let atom = coarsen(&base_v, &other_v, &p);
        out.entry(atom.clone()).or_insert(Change {
            path: atom.clone(),
            before: value_at(&base_v, &atom),
            after: value_at(&other_v, &atom),
        });
    }
    Ok(out.into_values().collect())
}

fn opt_equal(a: &Option<Value>, b: &Option<Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => json_equal(x, y),
        _ => false,
    }
}

fn apply(merged: &mut Value, path: &str, after: &Option<Value>) -> OvpResult<()> {
    let data: Vec<Value> = after.clone().into_iter().collect();
    write_pointer(merged, path, &data)
}

// Look on both ends of a move. A deletion no longer has an edited clip,
// and an insertion has no entry in the base.
fn touches_new_lock(base: &Project, locking: &Project, editing: &Project, path: &str) -> bool {
    let parts: Vec<_> = path.split('/').collect();
    let ["", "sequences", sid, rest @ ..] = parts.as_slice() else {
        return false;
    };
    let (Some(old), Some(new)) = (base.sequences.get(*sid), locking.sequences.get(*sid)) else {
        return false;
    };
    let locked = |id: &str| {
        old.tracks.get(id).is_some_and(|t| !t.locked)
            && new.tracks.get(id).is_some_and(|t| t.locked)
    };
    let edited = editing.sequences.get(*sid);
    match rest {
        ["tracks", _, "locked"] => false,
        ["tracks", id, ..] => locked(id),
        ["extensions", "ovp.routing", ..] | ["extensions"]
            if base.schema_version == ovp_format::V5_SCHEMA_VERSION =>
        {
            let route = |s: &ovp_format::Sequence| {
                s.extensions
                    .as_ref()
                    .and_then(|e| e.get("ovp.routing"))
                    .cloned()
            };
            edited.is_some_and(|s| route(s) != route(old))
                && old
                    .tracks
                    .iter()
                    .any(|(id, t)| t.kind == ovp_format::TrackKind::Audio && locked(id))
        }
        _ => [Some(old), edited].into_iter().flatten().any(|s| {
            let clip_locked = |id: &str| s.clips.get(id).is_some_and(|c| locked(&c.track_id));
            match rest {
                ["clips", id, ..] => clip_locked(id),
                ["transitions", id, ..] => s
                    .transitions
                    .get(*id)
                    .is_some_and(|t| clip_locked(&t.left) || clip_locked(&t.right)),
                [] => s.tracks.keys().any(|id| locked(id)),
                _ => false,
            }
        }),
    }
}

/// Three-way merge: disjoint and identical edits apply cleanly; same-path
/// divergences, ancestor/descendant overlaps (delete-vs-edit), and conflicting
/// orderings become [`Conflict`]s with `project: None`. A clean apply is
/// validated (including overlap checks); validation failure also yields
/// `project: None` with a structured conflict. No store/IO side effects.
pub fn merge(base: &Project, ours: &Project, theirs: &Project) -> OvpResult<MergeResult> {
    check_compatible(base, ours)?;
    check_compatible(base, theirs)?;
    let base_v = to_value(base)?;
    let ours_v = to_value(ours)?;
    let theirs_v = to_value(theirs)?;

    let om: BTreeMap<String, Change> = diff(base, ours)?
        .into_iter()
        .map(|c| (c.path.clone(), c))
        .collect();
    let tm: BTreeMap<String, Change> = diff(base, theirs)?
        .into_iter()
        .map(|c| (c.path.clone(), c))
        .collect();
    let keys: BTreeSet<String> = om.keys().chain(tm.keys()).cloned().collect();

    // Same-path divergences first.
    let mut conflicts: Vec<Conflict> = Vec::new();
    let mut bad: BTreeSet<String> = BTreeSet::new();
    for path in &keys {
        match (om.get(path), tm.get(path)) {
            (Some(o), Some(t)) if !opt_equal(&o.after, &t.after) => {
                let reason = if o.after.is_none() || t.after.is_none() {
                    "delete-vs-edit"
                } else {
                    "conflicting edits"
                };
                conflicts.push(Conflict {
                    path: path.clone(),
                    reason: reason.into(),
                    base: o.before.clone(),
                    ours: o.after.clone(),
                    theirs: t.after.clone(),
                });
                bad.insert(path.clone());
            }
            _ => {}
        }
    }
    // Ancestor/descendant overlaps across sides (e.g. one side deletes a clip
    // while the other edits a field inside it) are delete-vs-edit conflicts
    // reported once at the ancestor path.
    // Check only component boundaries. Comparing every changed path with every
    // path on the other side becomes quadratic on independent bulk edits.
    for (side, other) in [(&om, &tm), (&tm, &om)] {
        for path in side.keys() {
            for (separator, _) in path.match_indices('/').skip(1) {
                let ancestor = &path[..separator];
                if other.contains_key(ancestor) && bad.insert(ancestor.to_owned()) {
                    conflicts.push(Conflict {
                        path: ancestor.to_owned(),
                        reason: "delete-vs-edit".into(),
                        base: value_at(&base_v, ancestor),
                        ours: value_at(&ours_v, ancestor),
                        theirs: value_at(&theirs_v, ancestor),
                    });
                }
            }
        }
    }
    for (locking, editing, locks, edits) in [(ours, theirs, &om, &tm), (theirs, ours, &tm, &om)] {
        for path in edits.keys() {
            if !locks.contains_key(path)
                && touches_new_lock(base, locking, editing, path)
                && bad.insert(path.clone())
            {
                conflicts.push(Conflict {
                    path: path.clone(),
                    reason: "track locked on other branch".into(),
                    base: value_at(&base_v, path),
                    ours: value_at(&ours_v, path),
                    theirs: value_at(&theirs_v, path),
                });
            }
        }
    }
    conflicts.sort_by(|a, b| a.path.cmp(&b.path));
    if !conflicts.is_empty() {
        return Ok(MergeResult {
            project: None,
            conflicts,
        });
    }

    let mut merged = base_v.clone();
    for path in &keys {
        if let (Some(change), None) = (om.get(path), tm.get(path)) {
            apply(&mut merged, path, &change.after)?;
        } else if let (None, Some(change)) = (om.get(path), tm.get(path)) {
            apply(&mut merged, path, &change.after)?;
        } else if let (Some(change), Some(_)) = (om.get(path), tm.get(path)) {
            apply(&mut merged, path, &change.after)?;
        }
    }

    let mut project: Project = serde_json::from_value(merged)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()))?;
    project.revision = ours
        .revision
        .checked_add(1)
        .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "revision overflow"))?;
    if let Err(e) = crate::validate::validate_change(&project, ours) {
        let path = e.path.clone().unwrap_or_else(|| "/".into());
        conflicts.push(Conflict {
            path: path.clone(),
            reason: format!(
                "merged project invalid ({}): {}",
                e.code.as_str(),
                e.message
            ),
            base: value_at(&base_v, &path),
            ours: value_at(&ours_v, &path),
            theirs: value_at(&theirs_v, &path),
        });
        return Ok(MergeResult {
            project: None,
            conflicts,
        });
    }
    Ok(MergeResult {
        project: Some(project),
        conflicts: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_format::parse_dto;
    use std::path::PathBuf;

    fn kit_fixture(rel: &str) -> Project {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4");
        parse_dto(&std::fs::read_to_string(root.join(rel)).unwrap()).unwrap()
    }

    fn base_project() -> Project {
        kit_fixture("fixture/project.json")
    }

    #[test]
    fn diff_empty_when_only_revision_differs() {
        let base = base_project();
        let mut other = base.clone();
        other.revision += 7;
        assert!(diff(&base, &other).unwrap().is_empty());
    }

    #[test]
    fn diff_rejects_identity_and_schema_mismatch() {
        let base = base_project();
        let mut other = base.clone();
        other.project_id = "other".into();
        assert!(diff(&base, &other).is_err());
        let mut other = base.clone();
        other.schema_version = "0.0.0".into();
        assert!(diff(&base, &other).is_err());
        assert!(merge(&base, &base, &other).is_err());
    }

    #[test]
    fn diff_paths_sorted_and_rational_plus_keys_atomic() {
        let base = base_project();
        let mut other = base.clone();
        // Rational half-edit surfaces once at the pair path.
        other.sequences.get_mut("main").unwrap().fps.n = 30000;
        other.sequences.get_mut("main").unwrap().fps.d = 1001;
        // Keyframe edit surfaces once at the keys array path.
        let clip = other
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap();
        clip.effects.insert(
            "light".into(),
            ovp_format::Effect {
                effect_type: "color.exposure".into(),
                version: "1.0.0".into(),
                enabled: true,
                params: [(
                    "stops".into(),
                    serde_json::json!({"keys": [{"at": 0, "value": 0.2, "toNext": "linear"}, {"at": 20, "value": 0.7, "toNext": "hold"}]}),
                )]
                .into_iter()
                .collect(),
                package_hash: None,
            },
        );
        let mut base2 = base.clone();
        base2
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .effects
            .insert(
                "light".into(),
                ovp_format::Effect {
                    effect_type: "color.exposure".into(),
                    version: "1.0.0".into(),
                    enabled: true,
                    params: [(
                        "stops".into(),
                        serde_json::json!({"keys": [{"at": 0, "value": 0.5, "toNext": "linear"}, {"at": 20, "value": 0.7, "toNext": "hold"}]}),
                    )]
                    .into_iter()
                    .collect(),
                    package_hash: None,
                },
            );
        let changes = diff(&base2, &other).unwrap();
        let paths: Vec<&str> = changes.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, {
            let mut s = paths.clone();
            s.sort();
            s
        });
        assert!(paths.contains(&"/sequences/main/fps"));
        assert!(!paths
            .iter()
            .any(|p| p.ends_with("/fps/n") || p.ends_with("/fps/d")));
        assert!(paths.contains(&"/sequences/main/clips/opening/effects/light/params/stops/keys"));
        assert!(!paths.iter().any(|p| p.contains("/keys/")));
        // Before/after carry whole atomic values.
        let fps = changes
            .iter()
            .find(|c| c.path == "/sequences/main/fps")
            .unwrap();
        assert!(fps.before.is_some() && fps.after.is_some());
    }

    #[test]
    fn merge_disjoint_and_identical_edits_clean_with_revision_bump() {
        let base = base_project();
        let mut ours = base.clone();
        ours.revision = 3;
        ours.name = "Ours".into();
        let mut theirs = base.clone();
        theirs.revision = 5;
        theirs
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .name = "Theirs".into();
        let m = merge(&base, &ours, &theirs).unwrap();
        assert!(m.conflicts.is_empty());
        let p = m.project.unwrap();
        assert_eq!(p.name, "Ours");
        assert_eq!(p.sequences["main"].clips["opening"].name, "Theirs");
        assert_eq!(p.revision, 4);

        // Identical edits on both sides merge once, cleanly.
        let mut both = base.clone();
        both.name = "Same".into();
        let m = merge(&base, &both, &both).unwrap();
        assert!(m.conflicts.is_empty());
        assert_eq!(m.project.unwrap().name, "Same");
    }

    #[test]
    fn merge_conflicting_scalar_and_ordering_yield_no_project() {
        let base = base_project();
        let mut ours = base.clone();
        ours.name = "Ours".into();
        let mut theirs = base.clone();
        theirs.name = "Theirs".into();
        let m = merge(&base, &ours, &theirs).unwrap();
        assert!(m.project.is_none());
        assert_eq!(m.conflicts.len(), 1);
        assert_eq!(m.conflicts[0].path, "/name");

        // Conflicting orderings of the same array conflict atomically.
        let mut base2 = base.clone();
        {
            let seq = base2.sequences.get_mut("main").unwrap();
            let v1 = seq.tracks["v1"].clone();
            seq.tracks.insert("v2".into(), v1.clone());
            seq.tracks.insert("v3".into(), v1);
            seq.track_order = vec!["v1".into(), "v2".into(), "v3".into()];
        }
        let mut o = base2.clone();
        o.sequences.get_mut("main").unwrap().track_order =
            vec!["v2".into(), "v1".into(), "v3".into()];
        let mut t = base2.clone();
        t.sequences.get_mut("main").unwrap().track_order =
            vec!["v3".into(), "v2".into(), "v1".into()];
        let m = merge(&base2, &o, &t).unwrap();
        assert!(m.project.is_none());
        assert!(m
            .conflicts
            .iter()
            .any(|c| c.path == "/sequences/main/trackOrder"));
    }

    #[test]
    fn merge_new_lock_conflicts_with_lane_edits_in_either_direction() {
        let base = base_project();
        let mut locked = base.clone();
        locked
            .sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("v1")
            .unwrap()
            .locked = true;
        let mut edit = base.clone();
        edit.name = "Independent".into();
        assert!(merge(&base, &locked, &edit).unwrap().project.is_some());
        edit.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .name = "Changed".into();
        for (a, b) in [(&locked, &edit), (&edit, &locked)] {
            let result = merge(&base, a, b).unwrap();
            assert!(result.project.is_none());
            assert_eq!(
                result.conflicts[0].path,
                "/sequences/main/clips/opening/name"
            );
            assert_eq!(result.conflicts[0].reason, "track locked on other branch");
        }
    }

    #[test]
    fn merge_delete_vs_edit_conflicts() {
        let base = base_project();
        let mut ours = base.clone();
        ours.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .name = "Edited".into();
        let mut theirs = base.clone();
        theirs
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .remove("opening");
        let m = merge(&base, &ours, &theirs).unwrap();
        assert!(m.project.is_none());
        assert!(!m.conflicts.is_empty());
        assert!(m.conflicts.iter().all(|c| c.reason == "delete-vs-edit"));
    }

    #[test]
    fn merge_two_valid_edits_causing_overlap_is_structured_conflict() {
        let mut base = base_project();
        let mut second = base.sequences["main"].clips["opening"].clone();
        second.name = "Second".into();
        second.start = 300;
        second.length = 100;
        base.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .insert("second".into(), second);
        validate_project(&base).unwrap();

        // Each side alone stays valid: gap remains on both sides.
        let mut ours = base.clone();
        ours.revision = 1;
        ours.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .length = 160;
        validate_project(&ours).unwrap();
        let mut theirs = base.clone();
        theirs.revision = 1;
        theirs
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("second")
            .unwrap()
            .start = 150;
        validate_project(&theirs).unwrap();

        // Together they overlap ([0,160) vs [150,250)): no project, one
        // structured validation conflict.
        let m = merge(&base, &ours, &theirs).unwrap();
        assert!(m.project.is_none());
        assert_eq!(m.conflicts.len(), 1);
        assert!(m.conflicts[0].reason.starts_with("merged project invalid"));
    }
}
