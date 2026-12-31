//! Editors register only the manifests of approved shader packages. A project
//! stores the immutable package digest, control values and auxiliary clip ID.
use crate::parse_param_value;
use ovp_format::{
    is_valid_hash, is_valid_id, Clip, Effect, ErrorCode, OvpError, OvpResult, ParamValue, Sequence,
    TrackKind,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{OnceLock, RwLock},
};

pub const KIND: &str = "shader.plugin";
fn invalid(s: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::SchemaInvalid, s)
}
static APPROVED: OnceLock<RwLock<BTreeMap<String, Value>>> = OnceLock::new();
pub fn register(hash: &str, manifest: &Value) {
    APPROVED
        .get_or_init(Default::default)
        .write()
        .unwrap()
        .insert(hash.into(), manifest.clone());
}

/// Only approved slider controls have an animation range. Reserved host
/// parameters such as ovpMix accept scalars only.
pub fn slider_range(fx: &Effect, key: &str) -> Option<(f64, f64)> {
    let approved = APPROVED.get()?.read().ok()?;
    let manifest = approved.get(fx.package_hash.as_ref()?)?;
    let control = &manifest["controls"][key];
    if control["type"] != "slider" {
        return None;
    }
    Some((control["min"].as_f64()?, control["max"].as_f64()?))
}

pub fn check_value(name: &str, c: &Value, v: &Value, animated: bool) -> OvpResult<()> {
    let valid = match c["type"].as_str() {
        Some("slider") => {
            let ok = |x: f64| {
                x.is_finite()
                    && c["min"].as_f64().is_some_and(|a| x >= a)
                    && c["max"].as_f64().is_some_and(|b| x <= b)
            };
            match parse_param_value(v)? {
                ParamValue::Scalar(n) => ok(n),
                ParamValue::Curve(curve) => {
                    animated
                        && !curve.keys.is_empty()
                        && curve.keys.iter().all(|k| {
                            k.at.abs_diff(0) <= ovp_time::MAX_SAFE_INT as u64 && ok(k.value)
                        })
                        && curve.keys.windows(2).all(|w| w[0].at < w[1].at)
                }
            }
        }
        Some("color") => v.as_str().is_some_and(|s| {
            matches!(s.len(), 7 | 9)
                && s.starts_with('#')
                && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
        }),
        Some("toggle") => v.is_boolean(),
        Some("choice") => c["values"]
            .as_array()
            .is_some_and(|values| values.contains(v)),
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(invalid(format!(
            "Invalid value for shader control '{name}'"
        )))
    }
}

pub(crate) fn validate_effect(fx: &Effect, track: TrackKind) -> OvpResult<()> {
    let hash = fx
        .package_hash
        .as_deref()
        .filter(|v| is_valid_hash(v))
        .ok_or_else(|| invalid("Shader requires a packageHash"))?;
    if track != TrackKind::Video {
        return Err(invalid("A shader requires a video track"));
    }
    // These host fields must be sound even if the package is offline.
    let mut parts = fx.version.split('.');
    if !(0..3).all(|_| {
        parts.next().is_some_and(|part| {
            (1..=5).contains(&part.len()) && part.bytes().all(|c| c.is_ascii_digit())
        })
    }) || parts.next().is_some()
    {
        return Err(invalid("Invalid shader version"));
    }
    for (key, value) in &fx.params {
        let valid = match key.as_str() {
            "ovpMix" => value.as_f64().is_some_and(|n| (0.0..=1.).contains(&n)),
            "ovpAux" => value.as_str().is_some_and(is_valid_id),
            _ => !key.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("ovp")),
        };
        if !valid {
            return Err(invalid(format!("Invalid shader parameter '{key}'")));
        }
    }
    let entries = APPROVED.get_or_init(Default::default).read().unwrap();
    let m = entries.get(hash).ok_or_else(|| {
        OvpError::new(
            ErrorCode::EffectUnavailable,
            format!("Install the shader package {hash} in Shader Studio"),
        )
    })?;
    if m["version"] != fx.version {
        return Err(invalid(
            "Shader version does not match the approved package",
        ));
    }
    if m["type"] == "transition" && !fx.params.contains_key("ovpAux") {
        return Err(invalid("Select a second video clip for the transition"));
    }
    for (key, v) in &fx.params {
        if !matches!(key.as_str(), "ovpMix" | "ovpAux") {
            check_value(key, &m["controls"][key], v, true)?;
        }
    }
    Ok(())
}

pub(crate) fn check_inputs(seq: &Sequence, cid: &str, c: &Clip) -> OvpResult<()> {
    for fx in c.effects.values().filter(|f| f.effect_type == KIND) {
        if let Some(id) = fx.params.get("ovpAux").and_then(Value::as_str) {
            if id == cid
                || seq
                    .clips
                    .get(id)
                    .and_then(|clip| seq.tracks.get(&clip.track_id))
                    .is_none_or(|t| t.kind != TrackKind::Video)
            {
                return Err(invalid(format!(
                    "Shader on {cid} needs another video clip as its second input"
                )));
            }
        }
    }
    Ok(())
}
