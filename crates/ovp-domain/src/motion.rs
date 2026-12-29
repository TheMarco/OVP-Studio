//! Versioned motion effects. Only data crosses the project boundary.
use crate::{eval_param, parse_param_value};
use ovp_format::{
    Clip, ClipSource, Effect, ErrorCode, OvpError, OvpResult, ParamValue, Project, Stream,
    TrackKind,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::OnceLock};

pub const FEATURE: &str = "studio.motion";
const CATALOG: &str = include_str!("motion.json");
pub fn catalog() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut v: Value = serde_json::from_str(CATALOG).expect("motion descriptor");
        v["packageHash"] = json!(ovp_format::sha256_hex(CATALOG.as_bytes()));
        v["shaderTokens"] = json!(TOKENS);
        v
    })
}
pub fn definition(kind: &str) -> Option<&'static Value> {
    if !kind.starts_with("motion.") {
        return None;
    }
    catalog()["effects"].get(kind)
}
pub fn package_hash() -> &'static str {
    catalog()["packageHash"].as_str().unwrap()
}
pub fn range(kind: &str, key: &str) -> Option<(f64, f64)> {
    let p = &definition(kind)?["params"][key];
    Some((p.get("min")?.as_f64()?, p.get("max")?.as_f64()?))
}
pub fn effect(kind: &str, overrides: Value) -> OvpResult<Effect> {
    let def = definition(kind).ok_or_else(|| error("unknown motion effect"))?;
    let mut params: BTreeMap<_, _> = def["params"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v["default"].clone()))
        .collect();
    for (k, v) in overrides
        .as_object()
        .ok_or_else(|| error("expected motion parameters"))?
    {
        params.insert(k.clone(), v.clone());
    }
    Ok(Effect {
        effect_type: kind.into(),
        enabled: true,
        version: "1.0.0".into(),
        params,
        package_hash: Some(package_hash().to_owned()),
    })
}
pub fn value<'a>(fx: &'a Effect, key: &str) -> &'a Value {
    fx.params
        .get(key)
        .unwrap_or_else(|| &catalog()["effects"][&fx.effect_type]["params"][key]["default"])
}
pub fn number(fx: &Effect, key: &str, at: i64) -> f32 {
    let raw = value(fx, key);
    raw.as_f64()
        .or_else(|| parse_param_value(raw).ok().map(|v| eval_param(&v, at)))
        .unwrap_or(0.) as f32
}
pub fn option<'a>(fx: &'a Effect, key: &str) -> &'a str {
    value(fx, key).as_str().unwrap_or("")
}
pub fn uses(clip: &Clip) -> bool {
    matches!(clip.source, ClipSource::Generator)
        || clip
            .effects
            .values()
            .any(|f| f.effect_type == crate::shader::KIND || definition(&f.effect_type).is_some())
}
pub fn required(p: &Project) -> bool {
    p.sequences.values().any(|s| s.clips.values().any(uses))
}
fn error(message: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::SchemaInvalid, message)
}

/// A bounded expression over RGB vectors. No branches, resource access or loops.
/// Program words encode as (instruction, literal) for both native and reference kernels.
pub const TOKENS: &[&str] = &[
    "literal", "rgb", "x", "y", "time", "a", "b", "c", "d", "sin", "cos", "abs", "fract", "invert",
    "luma", "red", "green", "blue", "saturate", "add", "sub", "mul", "min", "max", "vec3", "mix",
];
pub fn program(src: &str) -> OvpResult<Vec<[f32; 2]>> {
    if src.len() > 1024 {
        return Err(error("shader program is too long"));
    }
    let mut code = Vec::new();
    let mut depth = 0usize;
    for word in src.split_whitespace() {
        let (op, v) = if let Ok(n) = word.parse::<f32>() {
            if !(n.abs() <= 10000.) {
                return Err(error("invalid shader literal"));
            }
            (0, n)
        } else {
            let op = TOKENS
                .iter()
                .position(|&s| s == word)
                .filter(|&i| i != 0)
                .ok_or_else(|| error(format!("unknown shader token {word}")))?;
            (op, 0.)
        };
        let take = match op {
            0..=8 => 0,
            9..=18 => 1,
            19..=23 => 2,
            _ => 3,
        };
        if depth < take {
            return Err(error("shader operand missing"));
        }
        depth = depth - take + 1;
        if depth > 16 || code.len() >= 64 {
            return Err(error("shader exceeds 16 values or 64 instructions"));
        }
        code.push([op as f32, v]);
    }
    if depth != 1 {
        return Err(error("shader must leave one RGB result"));
    }
    Ok(code)
}
fn pairs(v: &Value, timed: bool) -> bool {
    let Some(rows) = v.as_array() else {
        return false;
    };
    if rows.len() > if timed { 4096 } else { 128 } {
        return false;
    }
    let mut end = -ovp_time::MAX_SAFE_INT;
    for row in rows {
        let Some([x, y]) = row.as_array().map(|a| a.as_slice()) else {
            return false;
        };
        if timed {
            let (Some(a), Some(b)) = (x.as_i64(), y.as_i64()) else {
                return false;
            };
            if a < end || b <= a || b > ovp_time::MAX_SAFE_INT {
                return false;
            }
            end = b;
        } else if ![x, y]
            .iter()
            .all(|p| p.as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)))
        {
            return false;
        }
    }
    true
}
fn valid_maps(v: &Value) -> bool {
    let Some(rows) = v.as_array() else {
        return false;
    };
    if rows.len() > 1800 {
        return false;
    }
    let mut last = -ovp_time::MAX_SAFE_INT - 1;
    let mut size = 0;
    for row in rows {
        let Some([f, png]) = row.as_array().map(|r| r.as_slice()) else {
            return false;
        };
        let (Some(f), Some(png)) = (f.as_i64(), png.as_str()) else {
            return false;
        };
        size += png.len();
        if f <= last
            || f > ovp_time::MAX_SAFE_INT
            || size > 8_000_000
            || png.len() > 65536
            || !png.starts_with("89504e470d0a1a0a0000000d49484452000000c00000006c0800")
            || !png.as_bytes().iter().all(u8::is_ascii_hexdigit)
            || png.len() % 2 != 0
        {
            return false;
        }
        last = f;
    }
    true
}
// 0.3.0 / 0.3.1 used identical definitions for these effects. Keep their
// recorded identity. A newly introduced effect cannot claim that identity.
const ORIGINAL_CATALOG: &str = "a41d171024d0108bfa0dc7d4f3d729d69b50a1793edef15ce609c95f78c3c889";
pub fn validate(fx: &Effect, track: TrackKind) -> OvpResult<()> {
    let original = fx.package_hash.as_deref() == Some(ORIGINAL_CATALOG)
        && matches!(
            fx.effect_type.as_str(),
            "motion.blend"
                | "motion.mask"
                | "motion.adjustment"
                | "motion.finish"
                | "motion.camera"
                | "motion.trail"
                | "motion.transition"
                | "motion.depth"
                | "motion.pin"
                | "motion.type"
                | "motion.graphic"
                | "motion.background"
                | "motion.shader"
                | "motion.link"
        );
    let quad_catalog = fx.package_hash.as_deref()
        == Some("ac5aa15a9c2e2f99ec5cedd127d755455c663a1e9c049bbb45c58e60fd27f541")
        && (fx.effect_type != "motion.window"
            || fx.params.keys().all(|key| {
                !matches!(key.as_str(), "count" | "shape")
                    && !key
                        .strip_prefix(['x', 'y'])
                        .and_then(|n| n.parse::<usize>().ok())
                        .is_some_and(|i| i >= 4)
            }));
    if fx.effect_type == "motion.window"
        && fx
            .params
            .get("count")
            .is_some_and(|v| !v.as_f64().is_some_and(|n| n.fract() == 0.0))
    {
        return Err(error("Mask vertex count must be a whole number"));
    }
    if track == TrackKind::Audio
        || (track == TrackKind::Caption && fx.effect_type == "motion.blend")
        || fx.version != "1.0.0"
        || (!original && !quad_catalog && fx.package_hash.as_deref() != Some(package_hash()))
    {
        return Err(error(
            "motion effects require a picture track, v1.0.0 and the registered packageHash",
        ));
    }
    let d = definition(&fx.effect_type).ok_or_else(|| error("unsupported motion effect"))?;
    for (key, v) in &fx.params {
        let spec = &d["params"][key];
        let valid = match spec["type"].as_str() {
            Some("number") => {
                let (lo, hi) = range(&fx.effect_type, key).unwrap();
                let valid = |n: f64| n.is_finite() && (lo..=hi).contains(&n);
                match parse_param_value(v)? {
                    ParamValue::Scalar(n) => valid(n),
                    ParamValue::Curve(c) => {
                        !c.keys.is_empty()
                            && c.keys.len() <= 100_000
                            && c.keys.iter().all(|k| {
                                k.at.unsigned_abs() <= ovp_time::MAX_SAFE_INT as u64
                                    && valid(k.value)
                            })
                            && c.keys.windows(2).all(|k| k[0].at < k[1].at)
                    }
                }
            }
            Some("choice") => spec["values"].as_array().unwrap().contains(v),
            Some("color") => v.as_str().is_some_and(ovp_format::is_valid_rgba_hex),
            Some("id") => v.as_str().is_some_and(ovp_format::is_valid_id),
            Some("asset") => v
                .as_str()
                .is_some_and(|s| s.is_empty() || ovp_format::is_valid_id(s)),
            Some("program") => {
                program(
                    v.as_str()
                        .ok_or_else(|| error("shader requires an expression"))?,
                )?;
                true
            }
            Some("maps") => valid_maps(v),
            Some("points") => pairs(v, false),
            Some("cues") => pairs(v, true),
            _ => false,
        };
        if !valid {
            return Err(error(format!("invalid {} parameter {key}", fx.effect_type)));
        }
    }
    Ok(())
}
pub fn check_clip(p: &Project, clip: &Clip) -> OvpResult<()> {
    if !uses(clip) {
        return Ok(());
    }
    if p.schema_version != ovp_format::V5_SCHEMA_VERSION
        || !p.required_features.iter().any(|s| s == FEATURE)
    {
        return Err(error(
            "V5 motion layers require studio.motion in requiredFeatures",
        ));
    }
    let stack = clip
        .effects
        .values()
        .any(|f| f.effect_type == "motion.adjustment");
    if stack
        && clip
            .effects
            .values()
            .any(|f| matches!(f.effect_type.as_str(), "motion.blend" | "motion.trail"))
    {
        return Err(error(
            "use blend and trail on picture layers, not adjustments",
        ));
    }
    let mut linked = std::collections::BTreeSet::new();
    let mut single = std::collections::BTreeSet::new();
    for fx in clip.effects.values() {
        let kind = fx.effect_type.as_str();
        if matches!(
            kind,
            "motion.blend" | "motion.type" | "motion.adjustment" | "motion.trail"
        ) && !single.insert(kind)
        {
            return Err(error(format!("multiple {kind} effects on a clip")));
        }
        match kind {
            "motion.type" if !matches!(clip.source, ClipSource::Text { .. }) => {
                return Err(error("animated type requires a text source"))
            }
            "motion.adjustment" if !matches!(clip.source, ClipSource::Generator) => {
                return Err(error("adjustment requires a generator layer"))
            }
            "motion.mask" | "motion.depth" => {
                let id = option(fx, "assetId");
                if value(fx, "maps").as_array().is_some_and(|a| !a.is_empty()) {
                    if !id.is_empty() || (kind == "motion.mask" && option(fx, "shape") != "luma") {
                        return Err(error(
                            "saved maps need luma or depth without an external asset",
                        ));
                    }
                    continue;
                }
                if !id.is_empty()
                    || kind == "motion.depth"
                    || matches!(option(fx, "shape"), "luma" | "alpha")
                {
                    let st = p
                        .assets
                        .get(id)
                        .and_then(|a| a.streams.get(option(fx, "streamId")));
                    if !matches!(st, Some(Stream::Video { .. } | Stream::Still { .. })) {
                        return Err(error(format!(
                            "{kind} needs an imported video or still map"
                        )));
                    }
                }
            }
            "motion.link" => {
                if !value(fx, "band").as_f64().is_some_and(|v| v.fract() == 0.) {
                    return Err(error("choose a whole frequency band from 0 through 47"));
                }
                let (id, key) = (option(fx, "target"), option(fx, "param"));
                let dst = clip
                    .effects
                    .get(id)
                    .ok_or_else(|| error("audio link target does not exist"))?;
                let (lo, hi) = crate::param_spec(&dst.effect_type, key)
                    .ok_or_else(|| error("link target must be an animated number"))?;
                if matches!(dst.effect_type.as_str(), "core.timewarp" | "motion.link")
                    || !linked.insert((id, key))
                {
                    return Err(error("invalid or duplicate audio link target"));
                }
                for k in ["low", "high"] {
                    let bound = value(fx, k)
                        .as_f64()
                        .ok_or_else(|| error("audio link limits must be numbers"))?;
                    if !(lo..=hi).contains(&bound) {
                        return Err(error(format!("link limit outside {lo}..{hi}")));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn motion_descriptor_and_expression_validation() {
        for kind in catalog()["effects"].as_object().unwrap().keys() {
            let mut f = effect(kind, json!({})).unwrap();
            if kind == "motion.link" {
                f.params.insert("target".into(), json!("zoom"));
                f.params.insert("param".into(), json!("scale"));
            }
            validate(&f, TrackKind::Video).unwrap();
            assert!(validate(&f, TrackKind::Audio).is_err());
            f.params.insert("surprise".into(), json!(1));
            assert!(validate(&f, TrackKind::Video).is_err());
        }
        for s in [
            "",
            "mul",
            "rgb rgb",
            "loop",
            "1 NaN mul",
            "rgb ".repeat(65).as_str(),
        ] {
            assert!(program(s).is_err())
        }
    }
}
