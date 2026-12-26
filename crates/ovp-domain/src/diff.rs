//! RFC 6901 JSON Pointer diffing and patch application matching OVP v4 reference semantics.

use ovp_format::{ErrorCode, OvpError, OvpResult, Project, Sequence};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Reversible patch entry `[path, before, after]` where absence = `[]` and presence = `[val]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchEntry(pub String, pub Vec<Value>, pub Vec<Value>);

fn escape_token(k: &str) -> String {
    k.replace('~', "~0").replace('/', "~1")
}

fn unescape_token(tok: &str) -> String {
    tok.replace("~1", "/").replace("~0", "~")
}

pub fn json_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(xi), Some(yi)) = (x.as_i64(), y.as_i64()) {
                xi == yi
            } else if let (Some(xf), Some(yf)) = (x.as_f64(), y.as_f64()) {
                xf == yf
            } else {
                x == y
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(u, v)| json_equal(u, v))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|yv| json_equal(v, yv)))
        }
        _ => false,
    }
}

/// Omit equal entities from both sides of a diff before producing JSON. Keep
/// every parent map, and the entire value for any added or removed sequence,
/// so that RFC 6901 paths and reversible before/after payloads are unchanged.
pub fn project_delta_inputs(old: &Project, new: &Project) -> OvpResult<(Value, Value)> {
    fn changed<T: PartialEq + Clone>(
        a: &BTreeMap<String, T>,
        b: &BTreeMap<String, T>,
    ) -> BTreeMap<String, T> {
        a.iter()
            .filter(|(k, v)| b.get(*k) != Some(*v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
    fn side(a: &Project, b: &Project) -> OvpResult<Value> {
        let sequences = a
            .sequences
            .iter()
            .map(|(id, seq)| {
                let subset = match b.sequences.get(id) {
                    None => seq.clone(),
                    Some(other) => Sequence {
                        name: seq.name.clone(),
                        fps: seq.fps,
                        width: seq.width,
                        height: seq.height,
                        track_order: seq.track_order.clone(),
                        tracks: changed(&seq.tracks, &other.tracks),
                        clips: changed(&seq.clips, &other.clips),
                        markers: changed(&seq.markers, &other.markers),
                        transitions: changed(&seq.transitions, &other.transitions),
                        extensions: seq.extensions.clone(),
                    },
                };
                (id.clone(), subset)
            })
            .collect();
        serde_json::to_value(Project {
            format: a.format.clone(),
            schema_version: a.schema_version.clone(),
            project_id: a.project_id.clone(),
            revision: a.revision,
            name: a.name.clone(),
            blend_space: a.blend_space,
            audio_rate: a.audio_rate,
            color: a.color.clone(),
            main_sequence_id: a.main_sequence_id.clone(),
            assets: changed(&a.assets, &b.assets),
            sequences,
            styles: changed(&a.styles, &b.styles),
            required_features: a.required_features.clone(),
            extensions: a.extensions.clone(),
        })
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()))
    }
    Ok((side(old, new)?, side(new, old)?))
}

pub fn changed_paths(a: &Value, b: &Value) -> Vec<String> {
    let mut out = Vec::new();
    walk_changed(a, b, "", &mut out);
    out
}

fn walk_changed(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    if let (Value::Object(ma), Value::Object(mb)) = (a, b) {
        let mut keys = BTreeSet::new();
        for k in ma.keys() {
            keys.insert(k.as_str());
        }
        for k in mb.keys() {
            keys.insert(k.as_str());
        }
        for k in keys {
            let here = format!("{path}/{}", escape_token(k));
            match (ma.get(k), mb.get(k)) {
                (Some(va), Some(vb)) => walk_changed(va, vb, &here, out),
                _ => out.push(here),
            }
        }
    } else if !json_equal(a, b) {
        out.push(path.to_string());
    }
}

pub fn read_pointer(root: &Value, path: &str) -> Vec<Value> {
    let mut cur = root;
    for raw in path.split('/').skip(1) {
        let k = unescape_token(raw);
        match cur.as_object().and_then(|m| m.get(&k)) {
            Some(next) => cur = next,
            None => return Vec::new(),
        }
    }
    vec![cur.clone()]
}

pub fn write_pointer(root: &mut Value, path: &str, data: &[Value]) -> OvpResult<()> {
    let parts: Vec<String> = path.split('/').skip(1).map(unescape_token).collect();
    if parts.is_empty() {
        return Err(OvpError::new(
            ErrorCode::RevertConflict,
            "empty pointer path",
        ));
    }
    let mut cur = root;
    for k in &parts[..parts.len() - 1] {
        cur = cur
            .as_object_mut()
            .and_then(|m| m.get_mut(k))
            .ok_or_else(|| {
                OvpError::new(ErrorCode::RevertConflict, format!("missing parent {path}"))
                    .with_path(path)
            })?;
    }
    let obj = cur.as_object_mut().ok_or_else(|| {
        OvpError::new(
            ErrorCode::RevertConflict,
            format!("target parent not object: {path}"),
        )
    })?;
    let last = &parts[parts.len() - 1];
    if let Some(val) = data.first() {
        obj.insert(last.clone(), val.clone());
    } else {
        obj.remove(last);
    }
    Ok(())
}

pub fn json_patches(a: &Value, b: &Value) -> Vec<PatchEntry> {
    changed_paths(a, b)
        .into_iter()
        .filter(|p| p != "/revision")
        .map(|k| PatchEntry(k.clone(), read_pointer(a, &k), read_pointer(b, &k)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sparse_inputs_preserve_all_paths_and_reversible_payloads() {
        let initial: Project = ovp_format::parse_dto(include_str!(
            "../../../OVP-Developer-Kit-v4/fixture/project.json"
        ))
        .unwrap();
        let mut next = initial.clone();
        let main = next.sequences.get_mut("main").unwrap();
        let mut added = main.clips["opening"].clone();
        added.name = "Second".into();
        main.clips.insert("second".into(), added);
        main.tracks.get_mut("v1").unwrap().enabled = false;
        next.sequences
            .insert("copy".into(), initial.sequences["main"].clone());
        next.revision += 1;
        next.assets.clear();
        for (a, b) in [(&initial, &next), (&next, &initial), (&initial, &initial)] {
            let (left, right) = project_delta_inputs(a, b).unwrap();
            let (full_a, full_b) = (
                serde_json::to_value(a).unwrap(),
                serde_json::to_value(b).unwrap(),
            );
            assert_eq!(
                changed_paths(&left, &right),
                changed_paths(&full_a, &full_b)
            );
            assert_eq!(json_patches(&left, &right), json_patches(&full_a, &full_b));
        }
    }

    #[test]
    fn json_equal_treats_integral_floats_as_equal_nested() {
        assert!(json_equal(&json!(1), &json!(1.0)));
        assert!(json_equal(&json!(-1), &json!(-1.0)));
        assert!(!json_equal(&json!(1), &json!(1.5)));
        assert!(json_equal(
            &json!([1, 2.0, {"v": 3.0}]),
            &json!([1.0, 2, {"v": 3}])
        ));
        assert!(!json_equal(&json!([1.0]), &json!([1.5])));
        assert!(json_equal(
            &json!({"a": {"b": [1.0, {"c": 2}]}}),
            &json!({"a": {"b": [1, {"c": 2.0}]}})
        ));
        assert!(!json_equal(&json!({"a": 1}), &json!({"a": 2.0})));
        assert!(!json_equal(&json!(1), &json!("1")));
    }
}
