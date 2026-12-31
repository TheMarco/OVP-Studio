//! Pure domain validator, parameter registry, curve evaluator, and DAG checker.

use ovp_format::{
    is_valid_ext_key, is_valid_hash, is_valid_id, is_valid_rgba_hex, Clip, ClipSource, ColorConfig,
    Effect, ErrorCode, Extensions, Interpolation, Keyframe, OvpError, OvpResult, ParamValue,
    PlaceholderKind, Project, Sequence, Stream, TrackKind, TransitionKind, SCHEMA_VERSION,
};
use ovp_time::{source_time, Rational, AUDIO_RATE, MAX_SAFE_INT};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub fn param_spec(effect_type: &str, param: &str) -> Option<(f64, f64)> {
    match (effect_type, param) {
        ("core.opacity", "amount") => Some((0.0, 1.0)),
        ("color.exposure", "stops") => Some((-10.0, 10.0)),
        ("audio.gain", "db") => Some((-96.0, 24.0)),
        ("core.transform", "x") => Some((-8.0, 8.0)),
        ("core.transform", "y") => Some((-8.0, 8.0)),
        ("core.transform", "scale") => Some((0.001, 100.0)),
        ("core.transform", "rotation") => Some((-3600.0, 3600.0)),
        ("core.crop", "left") => Some((0.0, 1.0)),
        ("core.crop", "right") => Some((0.0, 1.0)),
        ("core.crop", "top") => Some((0.0, 1.0)),
        ("core.crop", "bottom") => Some((0.0, 1.0)),
        // Built-in 3-way linear Rec.709 color grader (Track #3)
        ("color.grade", "liftR") => Some((-1.0, 1.0)),
        ("color.grade", "liftG") => Some((-1.0, 1.0)),
        ("color.grade", "liftB") => Some((-1.0, 1.0)),
        ("color.grade", "gammaR") => Some((0.1, 4.0)),
        ("color.grade", "gammaG") => Some((0.1, 4.0)),
        ("color.grade", "gammaB") => Some((0.1, 4.0)),
        ("color.grade", "gainR") => Some((0.0, 4.0)),
        ("color.grade", "gainG") => Some((0.0, 4.0)),
        ("color.grade", "gainB") => Some((0.0, 4.0)),
        ("color.grade", "temp") => Some((-1.0, 1.0)),
        ("color.grade", "tint") => Some((-1.0, 1.0)),
        ("color.grade", "saturation") => Some((0.0, 3.0)),
        ("color.grade", "contrast") => Some((0.1, 3.0)),
        // Built-in .cube 3D LUT loader (Track #3)
        ("color.lut", "intensity") => Some((0.0, 1.0)),
        // Built-in variable speed ramp retime (P5 IO-001)
        ("core.timewarp", "rate") => Some((0.05, 16.0)),
        _ => crate::motion::range(effect_type, param),
    }
}

pub fn builtin_param_keys(effect_type: &str) -> Option<&'static [&'static str]> {
    match effect_type {
        "core.opacity" => Some(&["amount"]),
        "color.exposure" => Some(&["stops"]),
        "audio.gain" => Some(&["db"]),
        "core.transform" => Some(&["x", "y", "scale", "rotation"]),
        "core.crop" => Some(&["left", "right", "top", "bottom"]),
        "color.grade" => Some(&[
            "liftR",
            "liftG",
            "liftB",
            "gammaR",
            "gammaG",
            "gammaB",
            "gainR",
            "gainG",
            "gainB",
            "temp",
            "tint",
            "saturation",
            "contrast",
        ]),
        "color.lut" => Some(&["lutPath", "intensity"]),
        "core.timewarp" => Some(&["rate"]),
        _ => None,
    }
}

pub fn track_rate(seq: &Sequence, clip: &Clip) -> OvpResult<Rational> {
    let tr = seq
        .tracks
        .get(&clip.track_id)
        .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("track {}", clip.track_id)))?;
    if tr.kind == TrackKind::Audio {
        Ok(Rational::from_i64(AUDIO_RATE))
    } else {
        Ok(Rational::from_wire_positive(seq.fps)?)
    }
}

pub fn clip_end(c: &Clip) -> OvpResult<i64> {
    let end = (c.start as i128) + (c.length as i128);
    if end > MAX_SAFE_INT as i128 {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            "clip end exceeds safe integer range",
        ));
    }
    Ok(end as i64)
}

pub fn sequence_duration(seq: &Sequence) -> OvpResult<Rational> {
    let mut best = Rational::ZERO;
    for clip in seq.clips.values() {
        let e = clip_end(clip)?;
        let rate = track_rate(seq, clip)?;
        let d = Rational::new(e as i128, 1)?.checked_div(rate)?;
        if d > best {
            best = d;
        }
    }
    Ok(best)
}

/// Identity of the shipped, explicitly trusted descriptor. Studio effects use
/// the v4 external-effect shape, never new unversioned wire built-ins.
pub fn studio_package(kind: &str) -> Option<String> {
    if crate::motion::definition(kind).is_some() {
        return Some(crate::motion::package_hash().to_owned());
    }
    if !matches!(kind, "color.grade" | "color.lut" | "core.timewarp") {
        return None;
    }
    static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    Some(
        HASH.get_or_init(|| ovp_format::sha256_hex(include_bytes!("studio-effects.json")))
            .clone(),
    )
}

/// Normalize native inspector actions before the immutable request is submitted.
pub fn prepare_inspector_tx(tx: &mut ovp_format::Transaction) {
    use ovp_format::Operation;
    fn prepare(effect: &mut Effect) {
        if effect.package_hash.is_none() {
            effect.package_hash = studio_package(&effect.effect_type);
        }
    }
    for op in &mut tx.operations {
        match op {
            Operation::EffectPut { effect, .. } => prepare(effect),
            Operation::EffectPutMany { entries, .. } => {
                for entry in entries {
                    prepare(&mut entry.effect);
                }
            }
            Operation::ClipInsert { clip, .. } => clip.effects.values_mut().for_each(prepare),
            Operation::SequenceEditMany { entries, .. } => {
                for entry in entries {
                    if let ovp_format::TimelineEdit::Place { clip, .. } = entry {
                        clip.effects.values_mut().for_each(prepare);
                    }
                }
            }
            Operation::SequenceAdd { sequence, .. } => {
                for clip in sequence.clips.values_mut() {
                    clip.effects.values_mut().for_each(prepare);
                }
            }
            _ => {}
        }
    }
}

pub fn clip_handle(seq: &Sequence, clip: &Clip, offset: i64) -> OvpResult<Rational> {
    if matches!(
        clip.source,
        ClipSource::Generator | ClipSource::Text { .. } | ClipSource::Placeholder { .. }
    ) {
        return Ok(Rational::ZERO);
    }
    mapped_source_time(clip, offset, track_rate(seq, clip)?)
}

/// Integrate hold/linear curves at integer output frames without walking the
/// timeline. Handles before frame zero run backwards from the same origin.
pub fn mapped_source_time(clip: &Clip, offset: i64, rate: Rational) -> OvpResult<Rational> {
    let origin = Rational::from_wire_nonneg(clip.source_in)?;
    let speed = Rational::from_wire(clip.speed)?;
    let mut warps = clip
        .effects
        .values()
        .filter(|fx| fx.enabled && fx.effect_type == "core.timewarp");
    let Some(fx) = warps.next() else {
        return Ok(source_time(origin, offset, rate, speed)?);
    };
    if warps.next().is_some() {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "multiple time mappings on one clip",
        ));
    }
    let value = parse_param_value(
        fx.params
            .get("rate")
            .ok_or_else(|| OvpError::new(ErrorCode::SchemaInvalid, "missing rate"))?,
    )?;
    let (lo, hi) = (offset.min(0), offset.max(0));
    let sum = match value {
        ParamValue::Scalar(v) => v * (hi - lo) as f64,
        ParamValue::Curve(curve) => {
            let mut at = lo;
            let mut total = 0.0;
            let keys = &curve.keys;
            if keys.is_empty() {
                return Err(OvpError::new(ErrorCode::InvalidCurve, "empty rate curve"));
            }
            for (idx, key) in keys.iter().enumerate() {
                if key.at <= at {
                    continue;
                }
                let end = hi.min(key.at);
                let count = (end - at) as f64;
                if idx == 0 {
                    total += count * key.value;
                } else {
                    let prev = &keys[idx - 1];
                    let slope = if prev.to_next == Interpolation::Hold {
                        0.0
                    } else {
                        (key.value - prev.value) / (key.at - prev.at) as f64
                    };
                    total += count
                        * (prev.value + slope * ((at - prev.at) as f64 + (count - 1.0) * 0.5));
                }
                at = end;
                if at == hi {
                    break;
                }
            }
            total + (hi - at) as f64 * keys.last().unwrap().value
        }
    };
    let scaled = Rational::new(
        (sum * 1e9).round() as i128 * offset.signum() as i128,
        1_000_000_000,
    )?;
    Ok(origin.checked_add(scaled.checked_mul(speed)?.checked_div(rate)?)?)
}

pub fn sample_curve(keys: &[Keyframe], x: i64) -> (f64, Interpolation) {
    if keys.is_empty() {
        return (0.0, Interpolation::Hold);
    }
    if x < keys[0].at {
        return (keys[0].value, Interpolation::Hold);
    }
    // Gain automation is sampled at 48 kHz. Long dialogue tracks can
    // contain thousands of keys. At a cut use the incoming key's mode.
    let i = keys.partition_point(|k| k.at <= x);
    let a = &keys[i - 1];
    if i == keys.len() || a.to_next == Interpolation::Hold {
        return (a.value, Interpolation::Hold);
    }
    let b = &keys[i];
    let t = (x - a.at) as f64 / (b.at - a.at) as f64;
    (a.value * (1.0 - t) + b.value * t, Interpolation::Linear)
}

pub fn parse_param_value(v: &Value) -> OvpResult<ParamValue> {
    serde_json::from_value(v.clone()).map_err(|e| {
        OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("invalid param value: {e}"),
        )
    })
}

pub fn eval_param(v: &ParamValue, x: i64) -> f64 {
    match v {
        ParamValue::Scalar(s) => *s,
        ParamValue::Curve(c) => sample_curve(&c.keys, x).0,
    }
}

fn check_extensions(ext: &Option<Extensions>) -> OvpResult<()> {
    if let Some(map) = ext {
        for k in map.keys() {
            if !is_valid_ext_key(k) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("invalid extension key {k}"),
                ));
            }
        }
    }
    Ok(())
}

fn check_perm(order: &[String], map_keys: impl Iterator<Item = impl AsRef<str>>) -> OvpResult<()> {
    let mut expected = BTreeSet::new();
    for k in map_keys {
        expected.insert(k.as_ref().to_string());
    }
    let mut seen = BTreeSet::new();
    for k in order {
        if !seen.insert(k.clone()) {
            return Err(OvpError::new(
                ErrorCode::InvalidOrder,
                format!("duplicate order entry {k}"),
            ));
        }
    }
    if seen != expected {
        return Err(OvpError::new(
            ErrorCode::InvalidOrder,
            "order array is not an exact permutation",
        ));
    }
    Ok(())
}

fn assert_dag(edges: &BTreeMap<String, Vec<String>>, max_depth: usize) -> OvpResult<()> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    fn walk(
        node: &str,
        stack: &mut Vec<String>,
        edges: &BTreeMap<String, Vec<String>>,
        seen: &mut HashMap<String, usize>,
        max_depth: usize,
    ) -> OvpResult<usize> {
        if stack.iter().any(|s| s == node) || stack.len() >= max_depth {
            return Err(OvpError::new(
                ErrorCode::CycleOrDepth,
                format!("cycle or depth exceeded at {node}"),
            )
            .with_path(node));
        }
        let depth = if let Some(&d) = seen.get(node) {
            d
        } else {
            let children = edges.get(node).ok_or_else(|| {
                OvpError::new(ErrorCode::NotFound, format!("missing node {node}")).with_path(node)
            })?;
            stack.push(node.to_string());
            let mut max_child = 0usize;
            for child in children {
                let cd = walk(child, stack, edges, seen, max_depth)?;
                if cd > max_child {
                    max_child = cd;
                }
            }
            stack.pop();
            let d = 1 + max_child;
            seen.insert(node.to_string(), d);
            d
        };
        if stack.len() + depth > max_depth {
            return Err(OvpError::new(
                ErrorCode::CycleOrDepth,
                format!("depth > {max_depth} at {node}"),
            )
            .with_path(node));
        }
        Ok(depth)
    }

    let mut stack = Vec::new();
    for node in edges.keys() {
        walk(node, &mut stack, edges, &mut seen, max_depth)?;
    }
    Ok(())
}

fn check_crop_pair(a: &ParamValue, b: &ParamValue, cid: &str) -> OvpResult<()> {
    let mut pts = BTreeSet::new();
    pts.insert(0i64);
    for pv in [a, b] {
        if let ParamValue::Curve(c) = pv {
            for k in &c.keys {
                pts.insert(k.at);
                if k.at > -MAX_SAFE_INT {
                    pts.insert(k.at - 1);
                }
            }
        }
    }
    for t in pts {
        if eval_param(a, t) + eval_param(b, t) >= 1.0 {
            return Err(OvpError::new(
                ErrorCode::InvalidCurve,
                format!("crop edges overlap on {cid}"),
            )
            .with_path(cid));
        }
    }
    Ok(())
}

type InstalledControls = BTreeMap<(String, String, String), Value>;
fn installed() -> &'static std::sync::RwLock<InstalledControls> {
    static ENTRIES: std::sync::OnceLock<std::sync::RwLock<InstalledControls>> =
        std::sync::OnceLock::new();
    ENTRIES.get_or_init(Default::default)
}

pub fn register_installed_effect(kind: &str, hash: &str, version: &str, controls: Value) {
    installed()
        .write()
        .unwrap()
        .insert((kind.into(), hash.into(), version.into()), controls);
}

fn check_installed(fx: &Effect, hash: &str) -> OvpResult<bool> {
    let entries = installed().read().unwrap();
    let Some(controls) = entries.get(&(fx.effect_type.clone(), hash.into(), fx.version.clone()))
    else {
        return Ok(false);
    };
    let bad = || {
        OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid installed effect parameters",
        )
    };
    let map = controls.as_object().ok_or_else(bad)?;
    if fx.params.len() != map.len() {
        return Err(bad());
    }
    for (name, c) in map {
        let v = fx.params.get(name).ok_or_else(bad)?;
        let valid = match c["type"].as_str() {
            Some("number" | "slider") => v.as_f64().is_some_and(|n| {
                n.is_finite()
                    && c["min"].as_f64().is_none_or(|m| n >= m)
                    && c["max"].as_f64().is_none_or(|m| n <= m)
            }),
            Some("toggle") => v.is_boolean(),
            Some("select") => c["choices"].as_array().is_some_and(|opts| opts.contains(v)),
            Some("color") => v.as_str().is_some_and(is_valid_rgba_hex),
            _ => false,
        };
        if !valid {
            return Err(bad());
        }
    }
    Ok(true)
}

fn validate_effect(
    fx: &Effect,
    track_kind: TrackKind,
    cid: &str,
    verified_plugins: &BTreeSet<(String, String)>,
) -> OvpResult<()> {
    if fx.effect_type == crate::shader::KIND {
        return crate::shader::validate_effect(fx, track_kind);
    }
    if crate::motion::definition(&fx.effect_type).is_some() {
        return crate::motion::validate(fx, track_kind);
    }
    if let Some(expected) = studio_package(&fx.effect_type) {
        if fx.package_hash.as_ref() != Some(&expected) {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "studio effect requires its registered packageHash",
            ));
        }
    } else if let Some(ref pkg_hash) = fx.package_hash {
        let valid_namespace = fx.effect_type.contains('.')
            && fx.effect_type.len() <= 120
            && fx.effect_type.split('.').enumerate().all(|(i, part)| {
                part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                    && part.bytes().all(|b| {
                        b.is_ascii_lowercase()
                            || b.is_ascii_digit()
                            || b == b'-'
                            || (i > 0 && b == b'_')
                    })
            });
        if !valid_namespace
            || fx.version.is_empty()
            || fx.version.chars().count() > 64
            || builtin_param_keys(&fx.effect_type).is_some()
        {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "invalid external effect identity",
            ));
        }
        if !is_valid_hash(pkg_hash) {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "invalid effect packageHash",
            ));
        }
        if track_kind == TrackKind::Video && check_installed(fx, pkg_hash)? {
            return Ok(());
        }
        if verified_plugins.contains(&(fx.effect_type.clone(), pkg_hash.clone())) {
            // Verified installed plugin — allow arbitrary schema-declared params!
            return Ok(());
        }
        return Err(OvpError::new(
            ErrorCode::EffectUnavailable,
            format!("external effect {}", fx.effect_type),
        ));
    }
    let keys = builtin_param_keys(&fx.effect_type).ok_or_else(|| {
        OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("unknown built-in effect {}", fx.effect_type),
        )
    })?;
    if fx.version != "1.0.0" {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("unsupported effect version {}", fx.version),
        ));
    }
    let is_audio_fx = fx.effect_type.starts_with("audio.");
    if (track_kind == TrackKind::Audio) != is_audio_fx
        || (fx.effect_type == "core.timewarp" && track_kind != TrackKind::Video)
    {
        return Err(OvpError::new(
            ErrorCode::EffectTarget,
            format!("effect {} incompatible with track", fx.effect_type),
        ));
    }
    if fx.params.len() != keys.len() || !keys.iter().all(|k| fx.params.contains_key(*k)) {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("invalid param keys for {}", fx.effect_type),
        ));
    }
    let mut parsed = BTreeMap::new();
    for (k, raw) in &fx.params {
        if fx.effect_type == "color.lut" && k == "lutPath" {
            match raw.as_str() {
                Some(s) if s.len() <= 4096 => continue,
                _ => {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "color.lut lutPath must be a string <= 4096 bytes",
                    ));
                }
            }
        }
        let (lo, hi) = param_spec(&fx.effect_type, k).unwrap();
        let pv = parse_param_value(raw)?;
        match &pv {
            ParamValue::Scalar(v) => {
                if !v.is_finite() || *v < lo || *v > hi {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        format!("param {k} out of range [{lo}, {hi}]"),
                    ));
                }
            }
            ParamValue::Curve(c) => {
                if c.keys.is_empty() {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        format!("empty curve on {k}"),
                    ));
                }
                let mut prev: Option<i64> = None;
                for kf in &c.keys {
                    if kf.at.abs() > MAX_SAFE_INT {
                        return Err(OvpError::new(
                            ErrorCode::NumberRange,
                            "keyframe coordinate out of range",
                        ));
                    }
                    if !kf.value.is_finite() || kf.value < lo || kf.value > hi {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            format!("keyframe value out of range [{lo}, {hi}]"),
                        ));
                    }
                    if let Some(p) = prev {
                        if kf.at <= p {
                            return Err(OvpError::new(
                                ErrorCode::InvalidCurve,
                                format!("non-increasing keyframe on {cid}"),
                            )
                            .with_path(cid));
                        }
                    }
                    prev = Some(kf.at);
                }
            }
        }
        parsed.insert(k.as_str(), pv);
    }
    if fx.effect_type == "core.crop" {
        check_crop_pair(&parsed["left"], &parsed["right"], cid)?;
        check_crop_pair(&parsed["top"], &parsed["bottom"], cid)?;
    }
    Ok(())
}

pub(crate) fn valid_text(s: &str, limit: usize) -> bool {
    !s.is_empty() && (s.len() <= limit || s.chars().nth(limit).is_none())
}

pub fn missing_features(p: &Project) -> Vec<String> {
    p.required_features
        .iter()
        .filter(|id| id.as_str() != "core.timewarp" && id.as_str() != crate::motion::FEATURE)
        .cloned()
        .collect()
}

pub fn uses_timewarp(p: &Project) -> bool {
    p.sequences.values().any(|seq| {
        seq.clips.values().any(|c| {
            c.effects
                .values()
                .any(|fx| fx.effect_type == "core.timewarp")
        })
    })
}

pub fn validate_project(p: &Project) -> OvpResult<()> {
    validate_project_with_plugins(p, &BTreeSet::new())
}

pub fn validate_project_with_plugins(
    p: &Project,
    verified_plugins: &BTreeSet<(String, String)>,
) -> OvpResult<()> {
    validate_with_prior(p, verified_plugins, None)
}

/// Permit only untouched, well-formed external effects to remain offline.
/// New or modified effects still need an installed implementation.
pub fn validate_snapshot(p: &Project) -> OvpResult<()> {
    validate_with_prior(p, &BTreeSet::new(), Some(p))
}

pub fn validate_change(p: &Project, prior: &Project) -> OvpResult<()> {
    validate_with_prior(p, &BTreeSet::new(), Some(prior))
}

pub(crate) fn validate_with_prior(
    p: &Project,
    verified_plugins: &BTreeSet<(String, String)>,
    prior: Option<&Project>,
) -> OvpResult<()> {
    validate_inner(p, verified_plugins, prior, ValidationMode::Full)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValidationMode {
    Full,
    Reduced,
    Export,
}

/// Export may bypass an explicitly disabled offline shader. Ordinary project
/// validation and new edits must still verify the exact installed package.
pub fn validate_for_export(p: &Project) -> OvpResult<()> {
    validate_inner(p, &BTreeSet::new(), None, ValidationMode::Export)
}

/// Only the reducer can supply a validated immutable baseline. An externally
/// supplied change or a cold open always checks every dependency.
pub(crate) fn validate_reduced(p: &Project, prior: &Project) -> OvpResult<()> {
    validate_inner(p, &BTreeSet::new(), Some(prior), ValidationMode::Reduced)
}

fn validate_inner(
    p: &Project,
    verified_plugins: &BTreeSet<(String, String)>,
    prior: Option<&Project>,
    mode: ValidationMode,
) -> OvpResult<()> {
    if p.format != "ovp" {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "format must be 'ovp'",
        ));
    }
    let v5 = p.schema_version == ovp_format::V5_SCHEMA_VERSION;
    if !v5 && p.schema_version != SCHEMA_VERSION {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("unsupported project schemaVersion {}", p.schema_version),
        ));
    }
    if !is_valid_id(&p.project_id) || p.revision < 0 || p.revision > MAX_SAFE_INT {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid projectId or revision",
        ));
    }
    if !valid_text(&p.name, 4096) {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid project name",
        ));
    }
    if p.audio_rate != AUDIO_RATE {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "audioRate must be 48000",
        ));
    }
    if let ColorConfig::Sdr { working, .. } = &p.color {
        if working != "linear-rec709" {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "sdr working space must be linear-rec709",
            ));
        }
    } else if let ColorConfig::Ocio {
        config_hash,
        working,
        display,
        view,
    } = &p.color
    {
        if [working, display, view]
            .iter()
            .any(|v| !valid_text(v, 4096))
        {
            return Err(OvpError::new(ErrorCode::SchemaInvalid, "invalid OCIO name"));
        }
        if !is_valid_hash(config_hash) {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "invalid ocio configHash",
            ));
        }
    }
    check_extensions(&p.extensions)?;
    if !missing_features(p).is_empty() {
        return Err(OvpError::new(
            ErrorCode::UnsupportedFeature,
            format!("unsupported requiredFeatures: {:?}", p.required_features),
        ));
    }
    if !p.sequences.contains_key(&p.main_sequence_id) {
        return Err(OvpError::new(
            ErrorCode::NotFound,
            format!("mainSequenceId {} not found", p.main_sequence_id),
        ));
    }

    // Validate styles
    for (sid, st) in &p.styles {
        if !is_valid_id(sid)
            || !valid_text(&st.family, 4096)
            || !is_valid_hash(&st.font_hash)
            || !st.size_px.is_finite()
            || st.size_px < 1.0
            || st.size_px > 4096.0
            || !is_valid_rgba_hex(&st.rgba)
        {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                format!("invalid style {sid}"),
            ));
        }
    }

    // Validate assets + provenance DAG
    let mut parents = BTreeMap::new();
    for (aid, asset) in &p.assets {
        if !is_valid_id(aid)
            || !valid_text(&asset.name, 4096)
            || !valid_text(&asset.uri, 4096)
            || !is_valid_hash(&asset.sha256)
        {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                format!("invalid asset {aid}"),
            ));
        }
        let provenance = &asset.provenance;
        if asset.reel.as_deref().is_some_and(|v| !valid_text(v, 256))
            || provenance
                .recipe_hash
                .as_deref()
                .is_some_and(|v| !is_valid_hash(v))
            || provenance.take.as_deref().is_some_and(|v| !is_valid_id(v))
            || [&provenance.provider, &provenance.model]
                .iter()
                .any(|v| v.as_deref().is_some_and(|s| !valid_text(s, 4096)))
        {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                format!("invalid reel or provenance for {aid}"),
            ));
        }
        if asset.streams.is_empty() {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                format!("asset {aid} has no streams"),
            ));
        }
        if let Some(fp) = &asset.fingerprint {
            if !is_valid_hash(fp) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "invalid fingerprint hash",
                ));
            }
        }
        if let Some(eh) = &asset.essence_hash {
            if !is_valid_hash(eh) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "invalid essenceHash",
                ));
            }
        }
        if let Some(stc) = &asset.source_timecode {
            Rational::from_wire_positive(stc.rate)?;
            if stc.start_frame.abs() > MAX_SAFE_INT {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    "sourceTimecode startFrame out of range",
                ));
            }
        }
        check_extensions(&asset.extensions)?;
        let mut parent_seen = BTreeSet::new();
        for pid in &asset.provenance.parents {
            if !parent_seen.insert(pid) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    "duplicate provenance parent",
                ));
            }
        }
        parents.insert(aid.clone(), asset.provenance.parents.clone());

        let mut indices = BTreeSet::new();
        for (sid, st) in &asset.streams {
            if !is_valid_id(sid) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("invalid stream id {sid}"),
                ));
            }
            match st {
                Stream::Video {
                    index,
                    time_base,
                    duration,
                    width,
                    height,
                    nominal_fps,
                    cadence,
                    color,
                    start_offset,
                    index_hash,
                    ..
                } => {
                    if *index < 0
                        || *width < 1
                        || *height < 1
                        || color.is_empty()
                        || color.chars().count() > 160
                    {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            format!("invalid video stream {aid}/{sid}"),
                        ));
                    }
                    if !indices.insert(*index) {
                        return Err(OvpError::new(
                            ErrorCode::DuplicateStream,
                            format!("duplicate stream index {index} on {aid}"),
                        ));
                    }
                    Rational::from_wire_positive(*time_base)?;
                    Rational::from_wire_positive(*duration)?;
                    Rational::from_wire_positive(*nominal_fps)?;
                    if let Some(off) = start_offset {
                        Rational::from_wire_nonneg(*off)?;
                    }
                    if *cadence == ovp_format::Cadence::Vfr && index_hash.is_none() {
                        return Err(OvpError::new(
                            ErrorCode::MissingIndex,
                            format!("vfr stream {aid}/{sid} requires indexHash"),
                        ));
                    }
                    if let Some(ih) = index_hash {
                        if !is_valid_hash(ih) {
                            return Err(OvpError::new(
                                ErrorCode::SchemaInvalid,
                                "invalid indexHash",
                            ));
                        }
                    }
                }
                Stream::Audio {
                    index,
                    time_base,
                    duration,
                    sample_rate,
                    channels,
                    layout,
                    start_offset,
                    sample_count,
                } => {
                    if *index < 0
                        || *sample_rate < 1
                        || *channels < 1
                        || *channels > 64
                        || !valid_text(&layout, 64)
                    {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            format!("invalid audio stream {aid}/{sid}"),
                        ));
                    }
                    if !indices.insert(*index) {
                        return Err(OvpError::new(
                            ErrorCode::DuplicateStream,
                            format!("duplicate stream index {index} on {aid}"),
                        ));
                    }
                    Rational::from_wire_positive(*time_base)?;
                    let dur = Rational::from_wire_positive(*duration)?;
                    if let Some(off) = start_offset {
                        Rational::from_wire_nonneg(*off)?;
                    }
                    if let Some(sc) = sample_count {
                        if *sc < 1 || *sc > MAX_SAFE_INT {
                            return Err(OvpError::new(
                                ErrorCode::NumberRange,
                                "sampleCount out of range",
                            ));
                        }
                        if Rational::new(*sc as i128, *sample_rate as i128)? != dur {
                            return Err(OvpError::new(
                                ErrorCode::InvalidInput,
                                format!(
                                    "audio stream {aid}/{sid} sampleCount/sampleRate != duration"
                                ),
                            ));
                        }
                    }
                }
                Stream::Still {
                    width,
                    height,
                    color,
                } => {
                    if *width < 1 || *height < 1 || color.is_empty() || color.chars().count() > 160
                    {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            format!("invalid still stream {aid}/{sid}"),
                        ));
                    }
                }
            }
        }
    }
    assert_dag(&parents, 64)?;

    // Validate sequences + nesting DAG
    let mut deps = BTreeMap::new();
    let stable_dependencies = prior.filter(|old| {
        mode == ValidationMode::Reduced
            && v5
            && old.assets == p.assets
            && old.styles == p.styles
            && old.required_features == p.required_features
            && old.color == p.color
            && old.schema_version == p.schema_version
    });
    for (seq_id, seq) in &p.sequences {
        // An untouched leaf cannot change validity when its external references
        // have not changed. Always recheck parents against new child durations.
        if stable_dependencies.and_then(|old| old.sequences.get(seq_id)) == Some(seq)
            && !seq
                .clips
                .values()
                .any(|c| matches!(c.source, ClipSource::Sequence { .. }))
        {
            deps.insert(seq_id.clone(), Vec::new());
            continue;
        }
        if v5 {
            crate::routing::validate(seq)?;
        }
        if !is_valid_id(seq_id)
            || !valid_text(&seq.name, 4096)
            || seq.width < 16
            || seq.width > 16384
            || seq.height < 16
            || seq.height > 16384
        {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                format!("invalid sequence {seq_id}"),
            ));
        }
        check_extensions(&seq.extensions)?;
        let fps = Rational::from_wire_positive(seq.fps)?;
        check_perm(&seq.track_order, seq.tracks.keys())?;

        for (tid, tr) in &seq.tracks {
            if !is_valid_id(tid) || !valid_text(&tr.name, 4096) {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("invalid track {tid}"),
                ));
            }
            check_extensions(&tr.extensions)?;
            if tr.mix.is_some() != (tr.kind == TrackKind::Audio) {
                return Err(OvpError::new(
                    ErrorCode::InvalidMix,
                    format!("track {tid} mix mismatch"),
                ));
            }
            if let Some(mix) = tr.mix {
                if !mix.gain_db.is_finite()
                    || mix.gain_db < -96.0
                    || mix.gain_db > 24.0
                    || !mix.pan.is_finite()
                    || mix.pan < -1.0
                    || mix.pan > 1.0
                {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        format!("track {tid} mix out of range"),
                    ));
                }
            }
        }

        let mut seq_deps = Vec::new();
        let mut lanes: BTreeMap<String, Vec<(i64, i64, String)>> = BTreeMap::new();
        for tid in seq.tracks.keys() {
            lanes.insert(tid.clone(), Vec::new());
        }
        let mut coverage: BTreeMap<String, Option<(Rational, Rational)>> = BTreeMap::new();

        for (cid, c) in &seq.clips {
            if !is_valid_id(cid) || !valid_text(&c.name, 4096) || c.start < 0 || c.length < 1 {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("invalid clip {cid}"),
                ));
            }
            if let Some(lg) = &c.link_group {
                if !is_valid_id(lg) {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        format!("invalid linkGroup {lg}"),
                    ));
                }
            }
            check_extensions(&c.extensions)?;
            let tr = seq.tracks.get(&c.track_id).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("track {} not found", c.track_id),
                )
            })?;
            let c_end = clip_end(c)?;
            lanes
                .get_mut(&c.track_id)
                .unwrap()
                .push((c.start, c_end, cid.clone()));

            check_perm(&c.effect_order, c.effects.keys())?;
            crate::motion::check_clip(p, c)?;
            crate::shader::check_inputs(seq, cid, c)?;
            for (fx_id, fx) in &c.effects {
                if !is_valid_id(fx_id) {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        format!("invalid effect id {fx_id}"),
                    ));
                }
                if v5
                    && fx.effect_type == "core.timewarp"
                    && !p.required_features.iter().any(|id| id == "core.timewarp")
                {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "time maps must declare core.timewarp in requiredFeatures",
                    )
                    .with_path("/requiredFeatures"));
                }
                if let Err(err) = validate_effect(fx, tr.kind, cid, verified_plugins) {
                    if mode == ValidationMode::Export
                        && !fx.enabled
                        && fx.effect_type == crate::shader::KIND
                        && err.code == ErrorCode::EffectUnavailable
                    {
                        continue;
                    }
                    let preserved =
                        prior
                            .and_then(|p| p.sequences.get(seq_id))
                            .is_some_and(|old| {
                                if old.clips.get(cid).and_then(|c| c.effects.get(fx_id)) == Some(fx)
                                {
                                    return true;
                                }
                                // Only a genuine split may carry an offline effect to
                                // another ID. Reproduce its keyframe window exactly.
                                old.clips.iter().any(|(original_id, original)| {
                                    if original.source != c.source
                                        || original.track_id != c.track_id
                                        || original.start > c.start
                                        || !original.effects.contains_key(fx_id)
                                    {
                                        return false;
                                    }
                                    let delta = c.start - original.start;
                                    let Some(left) = seq.clips.get(original_id) else {
                                        return false;
                                    };
                                    if left.start != original.start
                                        || left.length >= original.length
                                        || (cid != original_id && delta != left.length)
                                        || (cid != original_id
                                            && c.length != original.length - delta)
                                    {
                                        return false;
                                    }
                                    let mut slice = original.clone();
                                    crate::reducer::window_clip(&mut slice, delta, c.length).is_ok()
                                        && slice.effects.get(fx_id) == Some(fx)
                                })
                            });
                    if err.code != ErrorCode::EffectUnavailable || !preserved {
                        return Err(err);
                    }
                }
            }

            if let Some(fades) = &c.fades {
                if fades.head.is_none() && fades.tail.is_none() {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "empty fades object",
                    ));
                }
                let h = fades.head.unwrap_or(0);
                let t = fades.tail.unwrap_or(0);
                if fades.head.is_some_and(|v| v < 1) || fades.tail.is_some_and(|v| v < 1) {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "fade length must be positive",
                    ));
                }
                if (h as i128) + (t as i128) > c.length as i128 {
                    return Err(OvpError::new(
                        ErrorCode::InvalidFade,
                        format!("fades exceed clip length on {cid}"),
                    ));
                }
            }

            let origin = Rational::from_wire_nonneg(c.source_in)?;
            if tr.kind == TrackKind::Audio && c.speed.n <= 0 {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    "Audio speed must be positive. Reverse and freeze require video.",
                )
                .with_path(format!("/sequences/{seq_id}/clips/{cid}/speed")));
            }
            let speed = if v5 && tr.kind == TrackKind::Video {
                Rational::from_wire(c.speed)?
            } else {
                Rational::from_wire_positive(c.speed)?
            };
            let bounds: Option<(Rational, Rational)> = match &c.source {
                ClipSource::Asset {
                    asset_id,
                    stream_id,
                } => {
                    let asset = p.assets.get(asset_id).ok_or_else(|| {
                        OvpError::new(ErrorCode::NotFound, format!("asset {asset_id} not found"))
                    })?;
                    let st = asset.streams.get(stream_id).ok_or_else(|| {
                        OvpError::new(ErrorCode::NotFound, format!("stream {stream_id} not found"))
                    })?;
                    match (tr.kind, st) {
                        (
                            TrackKind::Video,
                            Stream::Video {
                                duration,
                                start_offset,
                                ..
                            },
                        ) => {
                            let lo = start_offset
                                .map(Rational::from_wire_nonneg)
                                .transpose()?
                                .unwrap_or(Rational::ZERO);
                            let hi = lo.checked_add(Rational::from_wire_positive(*duration)?)?;
                            Some((lo, hi))
                        }
                        (TrackKind::Video, Stream::Still { .. }) => None,
                        (
                            TrackKind::Audio,
                            Stream::Audio {
                                duration,
                                start_offset,
                                ..
                            },
                        ) => {
                            let lo = start_offset
                                .map(Rational::from_wire_nonneg)
                                .transpose()?
                                .unwrap_or(Rational::ZERO);
                            let hi = lo.checked_add(Rational::from_wire_positive(*duration)?)?;
                            Some((lo, hi))
                        }
                        _ => {
                            return Err(OvpError::new(
                                ErrorCode::StreamType,
                                format!("stream kind mismatch on {cid}"),
                            )
                            .with_path(cid));
                        }
                    }
                }
                ClipSource::Placeholder { brief, media_kind } => {
                    if brief.is_empty() || brief.chars().count() > 2048 {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            "invalid placeholder brief",
                        ));
                    }
                    let ok = (*media_kind == PlaceholderKind::Video && tr.kind == TrackKind::Video)
                        || (*media_kind == PlaceholderKind::Audio && tr.kind == TrackKind::Audio);
                    if !ok {
                        return Err(OvpError::new(
                            ErrorCode::StreamType,
                            "placeholder mediaKind mismatch",
                        ));
                    }
                    None
                }
                ClipSource::Sequence {
                    sequence_id: child_id,
                } => {
                    let child = p.sequences.get(child_id).ok_or_else(|| {
                        OvpError::new(
                            ErrorCode::NotFound,
                            format!("child sequence {child_id} not found"),
                        )
                    })?;
                    if tr.kind == TrackKind::Caption
                        || (!v5
                            && (fps != Rational::from_wire_positive(child.fps)?
                                || speed != Rational::ONE))
                    {
                        return Err(OvpError::new(
                            ErrorCode::NestedRate,
                            format!("nested sequence constraint failed on {cid}"),
                        ));
                    }
                    seq_deps.push(child_id.clone());
                    Some((Rational::ZERO, sequence_duration(child)?))
                }
                ClipSource::Generator => {
                    if tr.kind != TrackKind::Video {
                        return Err(OvpError::new(
                            ErrorCode::StreamType,
                            "generator requires a video track",
                        ));
                    }
                    None
                }
                ClipSource::Text { text, style_id } => {
                    if text.is_empty() || text.chars().count() > 16384 {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            "invalid text clip content",
                        ));
                    }
                    if tr.kind == TrackKind::Audio {
                        return Err(OvpError::new(
                            ErrorCode::StreamType,
                            "text clip cannot sit on audio track",
                        ));
                    }
                    if !p.styles.contains_key(style_id) {
                        return Err(OvpError::new(
                            ErrorCode::NotFound,
                            format!("style {style_id} not found"),
                        ));
                    }
                    None
                }
            };

            match bounds {
                None => {
                    if !origin.is_zero() || speed != Rational::ONE {
                        return Err(OvpError::new(
                            ErrorCode::StaticTime,
                            format!("static source on {cid} requires sourceIn=0/1 speed=1/1"),
                        ));
                    }
                }
                Some((lo, hi)) => {
                    // Reverse and freeze reference the first displayed sample, including frame zero.
                    let fits = if speed <= Rational::ZERO {
                        origin < hi && clip_handle(seq, c, c.length - 1)? >= lo
                    } else {
                        origin >= lo && clip_handle(seq, c, c.length)? <= hi
                    };
                    if !fits {
                        return Err(OvpError::new(
                            ErrorCode::SourceOutOfRange,
                            format!("clip {cid} exceeds source bounds"),
                        )
                        .with_path(cid));
                    }
                }
            }
            coverage.insert(cid.clone(), bounds);
        }

        for lane in lanes.values_mut() {
            lane.sort_by_key(|x| (x.0, x.1));
            for pair in lane.windows(2) {
                if pair[0].1 > pair[1].0 {
                    return Err(OvpError::new(
                        ErrorCode::Overlap,
                        format!("clip overlap at {}", pair[1].2),
                    )
                    .with_path(&pair[1].2));
                }
            }
        }

        let mut tspans: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
        for (tid, x) in &seq.transitions {
            if !is_valid_id(tid)
                || x.before
                    < if v5 && x.kind == TransitionKind::Dissolve {
                        0
                    } else {
                        1
                    }
                || x.after < 1
            {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("invalid transition {tid}"),
                ));
            }
            let a = seq.clips.get(&x.left).ok_or_else(|| {
                OvpError::new(ErrorCode::NotFound, format!("left clip {}", x.left))
            })?;
            let b = seq.clips.get(&x.right).ok_or_else(|| {
                OvpError::new(ErrorCode::NotFound, format!("right clip {}", x.right))
            })?;
            if [a, b].iter().any(|c| {
                c.effects.values().any(|f| {
                    f.enabled
                        && matches!(f.effect_type.as_str(), "motion.adjustment" | "motion.blend")
                })
            }) {
                return Err(OvpError::new(
                    ErrorCode::InvalidTransition,
                    "use fades on blend and adjustment layers",
                ));
            }
            let cut_pos = clip_end(a)?;
            if a.track_id != b.track_id
                || cut_pos != b.start
                || x.before > a.length
                || x.after > b.length
            {
                return Err(OvpError::new(
                    ErrorCode::InvalidTransition,
                    format!("transition {tid} geometry invalid"),
                )
                .with_path(tid));
            }
            let kind = seq.tracks[&a.track_id].kind;
            if let TransitionKind::Envelope(e) = &x.kind {
                if !v5
                    || kind != TrackKind::Video
                    || e.version != 1
                    || !is_valid_id(&e.id)
                    || !(2..=256).contains(&e.weights.len())
                    || e.weights.first() != Some(&0)
                    || e.weights.last() != Some(&10000)
                    || e.weights.iter().any(|w| *w > 10000)
                {
                    return Err(OvpError::new(
                        ErrorCode::InvalidTransition,
                        "invalid video mix envelope",
                    )
                    .with_path(tid));
                }
            }
            if let TransitionKind::Mask(m) = &x.kind {
                let stream = p
                    .assets
                    .get(&m.asset_id)
                    .and_then(|a| a.streams.get(&m.stream_id));
                if m.softness > 100
                    || !matches!(stream, Some(Stream::Video { .. } | Stream::Still { .. }))
                    || (m.reverse && matches!(stream, Some(Stream::Still { .. })))
                {
                    return Err(OvpError::new(ErrorCode::InvalidTransition,
                        "Choose a still or video mask and softness from 0 to 100. Only video can play backwards.")
                        .with_path(tid));
                }
            }
            let valid_kind =
                (v5 && matches!(
                    (&x.kind, kind),
                    (
                        TransitionKind::Spatial(_) | TransitionKind::Mask(_),
                        TrackKind::Video
                    )
                )) || matches!(
                    (&x.kind, kind),
                    (TransitionKind::Envelope(_), TrackKind::Video)
                        | (TransitionKind::Dissolve, TrackKind::Video)
                        | (TransitionKind::EqualPower, TrackKind::Audio)
                );
            if !valid_kind {
                return Err(OvpError::new(
                    ErrorCode::InvalidTransition,
                    format!("transition {tid} track kind mismatch"),
                )
                .with_path(tid));
            }
            if let Some((lo, hi)) = coverage[&x.left] {
                let end = a.length + x.after;
                let out_of_range = if a.speed.n <= 0 {
                    clip_handle(seq, a, end - 1)? < lo
                } else {
                    clip_handle(seq, a, end)? > hi
                };
                if out_of_range {
                    return Err(OvpError::new(
                        ErrorCode::NoHandles,
                        format!("transition {tid} lacks outgoing handle"),
                    )
                    .with_path(tid));
                }
            }
            if let Some((lo, hi)) = coverage[&x.right] {
                let start = clip_handle(seq, b, -x.before)?;
                if start < lo || start >= hi {
                    return Err(OvpError::new(
                        ErrorCode::NoHandles,
                        format!("transition {tid} lacks incoming handle"),
                    )
                    .with_path(tid));
                }
            }
            tspans
                .entry(a.track_id.clone())
                .or_default()
                .push((cut_pos - x.before, cut_pos + x.after));
        }
        for lane in tspans.values_mut() {
            lane.sort();
            for pair in lane.windows(2) {
                if pair[0].1 > pair[1].0 {
                    return Err(OvpError::new(
                        ErrorCode::TransitionOverlap,
                        "transitions overlap",
                    ));
                }
            }
        }

        for (mid, m) in &seq.markers {
            if !is_valid_id(mid) || !valid_text(&m.label, 4096) || m.frame < 0 || m.length < 0 {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("invalid marker {mid}"),
                ));
            }
            if (m.frame as i128) + (m.length as i128) > MAX_SAFE_INT as i128 {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    format!("marker {mid} range overflow"),
                ));
            }
        }
        deps.insert(seq_id.clone(), seq_deps);
    }
    assert_dag(&deps, 16)?;
    Ok(())
}
