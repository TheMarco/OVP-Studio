//! Lossless v3 (3.0.0-draft.1) to v4 (4.0.0-draft.1) project migration.

use crate::error::{ErrorCode, OvpError, OvpResult};
use crate::jcs::digest_json;
use crate::model::{Project, SCHEMA_VERSION, V3_SCHEMA_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationReport {
    pub from_version: String,
    pub to_version: String,
    pub old_digest: String,
    pub new_digest: String,
    pub migrated_streams: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn migrate_v3_to_v4(doc: &Value) -> OvpResult<(Project, MigrationReport)> {
    let obj = doc
        .as_object()
        .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "project must be an object"))?;
    if obj.get("format").and_then(Value::as_str) != Some("ovp") {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "expected format='ovp'",
        ));
    }
    let ver = obj
        .get("schemaVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    if ver != V3_SCHEMA_VERSION {
        return Err(OvpError::new(
            ErrorCode::UnsupportedFeature,
            format!("expected schemaVersion {V3_SCHEMA_VERSION}, got '{ver}'"),
        ));
    }

    let old_digest = digest_json(doc)?;
    let mut out = doc.clone();
    let root = out.as_object_mut().unwrap();
    root.insert("schemaVersion".into(), Value::String(SCHEMA_VERSION.into()));

    let mut migrated_streams = Vec::new();
    let mut warnings = Vec::new();

    if let Some(assets) = root.get_mut("assets").and_then(Value::as_object_mut) {
        for (aid, asset_val) in assets.iter_mut() {
            let asset_obj = asset_val.as_object_mut().ok_or_else(|| {
                OvpError::new(ErrorCode::SchemaInvalid, format!("asset {aid} not object"))
            })?;
            let dur = asset_obj.remove("duration");
            let streams = asset_obj
                .get_mut("streams")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| {
                    OvpError::new(
                        ErrorCode::SchemaInvalid,
                        format!("asset {aid} missing streams"),
                    )
                })?;
            let mut all_still = true;
            for (sid, st_val) in streams.iter_mut() {
                let st_obj = st_val.as_object_mut().ok_or_else(|| {
                    OvpError::new(
                        ErrorCode::SchemaInvalid,
                        format!("stream {aid}/{sid} not object"),
                    )
                })?;
                if st_obj.get("kind").and_then(Value::as_str) != Some("still") {
                    all_still = false;
                    let d = dur.clone().ok_or_else(|| {
                        OvpError::new(
                            ErrorCode::MissingDuration,
                            format!("{aid}/{sid} missing asset duration"),
                        )
                    })?;
                    st_obj.insert("duration".into(), d);
                    migrated_streams.push(format!("{aid}/{sid}"));
                }
            }
            if dur.is_some() && all_still {
                warnings.push(format!(
                    "Dropped unused asset duration on still-only asset {aid}"
                ));
            }
        }
    }

    migrated_streams.sort();
    let project: Project = serde_json::from_value(out.clone()).map_err(|e| {
        OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("migrated project invalid: {e}"),
        )
    })?;
    let new_digest = digest_json(&serde_json::to_value(&project).unwrap())?;

    let report = MigrationReport {
        from_version: V3_SCHEMA_VERSION.into(),
        to_version: SCHEMA_VERSION.into(),
        old_digest,
        new_digest,
        migrated_streams,
        warnings,
    };
    Ok((project, report))
}

/// Upgrade a decoded V4 snapshot without changing its lineage or inferring edits.
/// The caller validates both versions and publishes to a *new* workspace.
pub fn migrate_v4_to_v5(source: &Project) -> OvpResult<Project> {
    if source.schema_version != SCHEMA_VERSION {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "upgrade requires a V4 project",
        ));
    }
    for seq in source.sequences.values() {
        if seq
            .extensions
            .as_ref()
            .is_some_and(|e| e.contains_key("ovp.routing"))
        {
            return Err(OvpError::new(
                ErrorCode::UnsupportedFeature,
                "V4 extension conflicts with the V5 reserved ovp.routing namespace",
            ));
        }
    }
    let mut result = source.clone();
    result.schema_version = crate::V5_SCHEMA_VERSION.into();
    if result
        .sequences
        .values()
        .flat_map(|s| s.clips.values())
        .any(|c| {
            c.effects
                .values()
                .any(|fx| fx.effect_type == "core.timewarp")
        })
        && !result
            .required_features
            .iter()
            .any(|f| f == "core.timewarp")
    {
        result.required_features.push("core.timewarp".into());
        result.required_features.sort();
    }
    Ok(result)
}
