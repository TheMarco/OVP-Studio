//! Portable, content-addressed shader packages. Only local UI actions can install.
mod compiler;
pub(crate) mod gpu;
use ovp_format::{digest_json, is_valid_hash, parse_strict_json, ErrorCode, OvpError, OvpResult};
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
};

const LIMIT: u64 = 65536;
fn invalid(msg: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, msg)
}
fn io(e: impl std::fmt::Display) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}

#[derive(Debug)]
pub(crate) struct Package {
    pub manifest: Value,
    pub source: String,
    pub hash: String,
}
impl Package {
    pub fn controls(&self) -> &Map<String, Value> {
        static EMPTY: OnceLock<Map<String, Value>> = OnceLock::new();
        self.manifest["controls"]
            .as_object()
            .unwrap_or_else(|| EMPTY.get_or_init(Map::new))
    }
    // Package hashes ignore object member order. The pipeline and its
    // uniforms must therefore share a stable layout even if a client or
    // editor reorders controls. Keep the author's display order in the UI.
    fn bindings(&self) -> impl Iterator<Item = (&String, &Value)> {
        let mut entries: Vec<_> = self.controls().iter().collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
        entries.into_iter()
    }

    fn wgsl(&self) -> bool {
        self.manifest["language"] == "wgsl"
    }
    pub fn history(&self) -> i64 {
        self.manifest["history"].as_f64().unwrap_or(0.) as i64
    }
    fn passes(&self) -> u64 {
        self.manifest["passes"].as_f64().unwrap_or(1.) as u64
    }
    pub fn kind(&self) -> &str {
        self.manifest["type"].as_str().unwrap()
    }
    fn as_json(&self) -> Value {
        json!({"manifest":self.manifest,"source":self.source})
    }
    fn entry(&self, builtin: bool) -> Value {
        let mut object = self.as_json();
        object["hash"] = json!(self.hash);
        object["builtin"] = json!(builtin);
        object
    }
    pub fn params(&self, params: &Value, animate: bool) -> OvpResult<BTreeMap<String, Value>> {
        let mut result: BTreeMap<_, _> = self
            .controls()
            .iter()
            .map(|(key, c)| (key.clone(), c["default"].clone()))
            .collect();
        for (key, val) in params
            .as_object()
            .ok_or_else(|| invalid("Expected a shader control map"))?
        {
            let ctrl = self
                .controls()
                .get(key)
                .ok_or_else(|| invalid(format!("Unknown shader control {key}")))?;
            ovp_domain::shader::check_value(key, ctrl, val, animate)?;
            result.insert(key.clone(), val.clone());
        }
        Ok(result)
    }
}
fn schema() -> &'static jsonschema::Validator {
    static SCHEMA: OnceLock<jsonschema::Validator> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        jsonschema::validator_for(
            &serde_json::from_str(include_str!(
                "../../../../OVP-Shader-SDK/package.schema.json"
            ))
            .expect("shader schema JSON"),
        )
        .expect("bundled shader schema")
    })
}

fn parse(raw: &Value) -> OvpResult<Package> {
    if serde_json::to_vec(raw).map_err(io)?.len() as u64 > LIMIT {
        return Err(invalid("Shader package exceeds 64 KiB"));
    }
    schema().validate(raw).map_err(|e| {
        invalid(format!(
            "{}: {}",
            e.instance_path,
            e.to_string().chars().take(300).collect::<String>()
        ))
    })?;
    let p = Package {
        hash: digest_json(raw)?,
        manifest: raw["manifest"].clone(),
        source: raw["source"].as_str().unwrap().to_owned(),
    };
    if !p.source.is_ascii() || p.source.len() > 8192 {
        return Err(invalid("Shader source must be at most 8192 ASCII bytes"));
    }
    for (name, c) in p.controls() {
        if c["type"] == "slider" && c["min"].as_f64() >= c["max"].as_f64() {
            return Err(invalid(format!("Set min below max for {name}")));
        }
        ovp_domain::shader::check_value(name, c, &c["default"], false)?;
    }
    if let Some(presets) = p.manifest["presets"].as_object() {
        for values in presets.values() {
            p.params(values, false)?;
        }
    }
    Ok(p)
}
pub(crate) fn checked(raw: &Value) -> OvpResult<Package> {
    let package = parse(raw)?;
    compiler::compile(&package)?;
    Ok(package)
}
pub fn validate(package: &Value) -> OvpResult<String> {
    Ok(checked(package)?.hash)
}

macro_rules! sample {
    ($name:literal,$ext:literal)=>{{
        let m:Value=serde_json::from_str(include_str!(concat!("../../../../OVP-Shader-SDK/examples/",$name,".ovpshader/manifest.json"))).unwrap();
        json!({"manifest":m,"source":include_str!(concat!("../../../../OVP-Shader-SDK/examples/",$name,".ovpshader/shader.",$ext))})
    }};
}
fn builtins() -> &'static [Arc<Package>] {
    static LIB: OnceLock<Vec<Arc<Package>>> = OnceLock::new();
    LIB.get_or_init(|| {
        [
            sample!("NeonPulse", "glsl"),
            sample!("LiquidChrome", "glsl"),
            sample!("PrismEcho", "glsl"),
            sample!("VelvetBloom", "glsl"),
            sample!("SolarFlare", "glsl"),
            sample!("Aurora", "glsl"),
            sample!("Halftone", "glsl"),
            sample!("BeatRings", "glsl"),
            sample!("InkWipe", "glsl"),
            sample!("SplitTone", "wgsl"),
        ]
        .iter()
        .map(|v| Arc::new(parse(v).expect("built-in shader package")))
        .collect()
    })
}
fn read(path: &Path) -> OvpResult<String> {
    if path.is_symlink() || !path.is_file() {
        return Err(invalid("Select a regular shader file"));
    }
    String::from_utf8(ovp_format::read_document(path, LIMIT).map_err(io)?).map_err(io)
}
pub(crate) fn editor_json(text: &str) -> OvpResult<Value> {
    if text.len() as u64 > LIMIT {
        return Err(invalid("Shader JSON exceeds 64 KiB"));
    }
    parse_strict_json(text)
}
pub fn import(path: &Path) -> OvpResult<Value> {
    if path.is_symlink() {
        return Err(invalid("Select the package directly, not a symbolic link"));
    }
    if !path.is_dir() {
        return parse_strict_json(&read(path)?);
    }
    let manifest = parse_strict_json(&read(&path.join("manifest.json"))?)?;
    let filename = if manifest["language"] == "wgsl" {
        "shader.wgsl"
    } else {
        "shader.glsl"
    };
    Ok(json!({"manifest":manifest,"source":read(&path.join(filename))?}))
}
fn stage_package(path: &Path, value: &Value) -> OvpResult<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new_in(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )
    .map_err(io)?;
    serde_json::to_writer(&mut file, value).map_err(io)?;
    file.flush().map_err(io)?;
    file.as_file().sync_all().map_err(io)?;
    Ok(file)
}

fn write_new(path: &Path, value: &Value) -> OvpResult<()> {
    stage_package(path, value)?
        .persist_noclobber(path)
        .map_err(io)?;
    Ok(())
}

// Only an explicit local installation can repair the path for its own
// verified hash. Keep the old bytes even if publication is interrupted.
fn repair(path: &Path, raw: &Value) -> OvpResult<String> {
    if !path.symlink_metadata().map_err(io)?.is_file() {
        return Err(invalid("The installed shader is not a regular file."));
    }
    let staged = stage_package(path, raw)?;
    let suffix = staged.path().file_name().unwrap().to_string_lossy();
    let backup = path.with_extension(format!("{}.backup", suffix.trim_start_matches('.')));
    fs::hard_link(path, &backup)
        .map_err(|e| io(format!("Could not preserve the damaged shader: {e}")))?;
    staged.persist(path).map_err(|e| io(e.error))?;
    Ok(backup.file_name().unwrap().to_string_lossy().into_owned())
}

pub fn export(package: &Value, path: &Path) -> OvpResult<()> {
    validate(package)?;
    if path.extension().is_none_or(|e| e != "ovpshader") {
        return Err(invalid("Use a new .ovpshader file"));
    }
    write_new(path, package)
}

fn root(pending: bool) -> OvpResult<PathBuf> {
    Ok(super::plugins::root()?.join(if pending { "shader-inbox" } else { "shaders" }))
}
fn file(hash: &str, pending: bool) -> OvpResult<PathBuf> {
    if !is_valid_hash(hash) {
        return Err(invalid("Invalid shader package hash"));
    }
    Ok(root(pending)?.join(format!("{hash}.ovpshader")))
}
fn vetted(path: &Path, hash: &str) -> OvpResult<Package> {
    verified(&read(path)?, hash)
}
fn verified(bytes: &str, hash: &str) -> OvpResult<Package> {
    let package = parse(&parse_strict_json(bytes)?)?;
    if package.hash != hash {
        return Err(invalid(
            "Shader contents changed. Review the modified package again.",
        ));
    }
    compiler::compile(&package)?;
    Ok(package)
}
fn files(pending: bool) -> OvpResult<Vec<String>> {
    let dir = root(pending)?;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    if dir.is_symlink() {
        return Err(invalid("Invalid shader library folder"));
    }
    let mut keys = Vec::new();
    for entry in fs::read_dir(dir).map_err(io)? {
        let name = entry.map_err(io)?.file_name();
        if let Some(hash) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".ovpshader"))
            .filter(|n| is_valid_hash(n))
        {
            keys.push(hash.to_string());
        }
    }
    keys.sort();
    Ok(keys)
}
fn register(p: &Package) {
    ovp_domain::shader::register(&p.hash, &p.manifest);
}
pub(crate) fn installed(hash: &str) -> OvpResult<Arc<Package>> {
    if let Some(p) = builtins().iter().find(|p| p.hash == hash) {
        register(p);
        return Ok(p.clone());
    }
    let path = file(hash, false)?;
    if !path.is_file() || path.is_symlink() {
        return Err(OvpError::new(
            ErrorCode::EffectUnavailable,
            format!("Install shader {hash} in Shader Studio"),
        ));
    }
    // Immutable verified bytes are the only executable input to the renderer.
    type Cache = BTreeMap<String, (String, Arc<Package>)>;
    static CACHE: OnceLock<RwLock<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let bytes = read(&path)?;
    if let Some((known, p)) = cache.read().unwrap().get(hash) {
        if known == &bytes {
            return Ok(p.clone());
        }
    }
    let p = Arc::new(verified(&bytes, hash)?);
    register(&p);
    let mut cache = cache.write().unwrap();
    if cache.len() >= 128 {
        cache.clear()
    }
    cache.insert(hash.into(), (bytes, p.clone()));
    Ok(p)
}
pub(crate) fn refresh() -> OvpResult<()> {
    for p in builtins() {
        register(p)
    }
    for hash in files(false)? {
        if let Err(e) = installed(&hash) {
            eprintln!("Skipping shader {hash}: {}", e.message);
        }
    }
    Ok(())
}
pub fn list() -> OvpResult<Value> {
    let mut plugins: Vec<_> = builtins().iter().map(|p| p.entry(true)).collect();
    let mut pending = vec![];
    let mut warnings = Vec::new();
    for h in files(false)? {
        match installed(&h) {
            Ok(p) => plugins.push(p.entry(false)),
            Err(e) => warnings.push(format!(
                "Shader {} is unavailable. Reinstall the original .ovpshader package. {}",
                &h[..12],
                e.message
            )),
        }
    }
    for h in files(true)? {
        match vetted(&file(&h, true)?, &h) {
            Ok(p) => pending.push(p.entry(false)),
            Err(e) => warnings.push(e.message),
        }
    }
    Ok(json!({"plugins":plugins,"pending":pending,"warnings":warnings}))
}
pub(crate) fn save(raw: &Value, pending: bool) -> OvpResult<Value> {
    let p = checked(raw)?;
    let path = file(&p.hash, pending)?;
    if pending && installed(&p.hash).is_ok() {
        return Ok(json!({"hash":p.hash,"installed":true}));
    }
    let mut report = json!({"hash":p.hash,"installed":!pending});
    if !builtins().iter().any(|b| b.hash == p.hash) {
        let dir = root(pending)?;
        fs::create_dir_all(&dir).map_err(io)?;
        if dir.is_symlink() {
            return Err(invalid("Invalid shader library folder"));
        }
        if path.try_exists().map_err(io)? {
            if let Err(err) = vetted(&path, &p.hash) {
                if pending {
                    return Err(err);
                }
                report["backupName"] = json!(repair(&path, raw)?);
            }
        } else {
            if pending && files(true)?.len() >= 32 {
                return Err(invalid("Review or dismiss pending shaders first"));
            }
            write_new(&path, raw)?;
        }
    }
    if !pending {
        register(&p);
        reject(&p.hash)?;
    }
    Ok(report)
}
pub(crate) fn reject(hash: &str) -> OvpResult<Value> {
    let path = file(hash, true)?;
    if path.try_exists().map_err(io)? {
        fs::remove_file(path).map_err(io)?;
    }
    Ok(json!({"hash":hash}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shader_rejects_unsafe_or_ambiguous_packages() {
        let make = |source: &str| json!({"manifest":{"name":"Review me","version":"1.0.0","type":"effect"},"source":source});
        let body = "vec4 effect(vec2 uv){return source(uv);}";
        for src in [
            "#version 450\nvec4 effect(vec2 uv){return source(uv);}",
            "vec4 effect(vec2 uv){for /* no */ (;;){} return source(uv);}",
            "vec4 effect(vec2 uv){return previous(uv);}",
            "vec4 effect(vec2 uv){return ovpData.v[0];}",
            "vec4 effect(vec2 uv){return dFdxFine(source(uv));}",
            "vec4 effect(vec2 uv){return source(uv);} void main(){}",
            "vec4 effect(vec2 uv){return unknown(uv);}",
            "vec4 effect(vec2 uv){return source(uv);} /*",
        ] {
            assert!(validate(&make(src)).is_err(), "{src}");
        }
        let mut raw = make(body);
        for (field, val) in [
            ("passes", json!(5)),
            ("history", json!(-1)),
            ("binary", json!("abc")),
            (
                "controls",
                json!({"ovpAux":{"type":"toggle","default":false}}),
            ),
            (
                "controls",
                json!({"tone":{"type":"choice","values":["a","b"],"default":"c"}}),
            ),
            (
                "controls",
                json!({"amp":{"type":"slider","min":1,"max":1,"default":1}}),
            ),
            ("presets", json!({"hot":{"absent":1}})),
        ] {
            raw["manifest"][field] = val;
            assert!(validate(&raw).is_err(), "{field}");
            raw["manifest"].as_object_mut().unwrap().remove(field);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.ovpshader");
        export(&raw, &path).unwrap();
        assert_eq!(
            validate(&import(&path).unwrap()).unwrap(),
            validate(&raw).unwrap()
        );
        assert!(export(&raw, &path).is_err());
        std::fs::write(&path, r#"{"manifest":{},"source":"bad","source":"bad"}"#).unwrap();
        assert!(import(&path).is_err());
    }

    #[test]
    fn shader_library_compiles() {
        assert_eq!(builtins().len(), 10);
        for p in builtins() {
            compiler::compile(p)
                .unwrap_or_else(|e| panic!("{}: {}", p.manifest["name"], e.message));
        }
    }
}

pub(crate) fn png(pixels: &[u8]) -> OvpResult<Vec<u8>> {
    let mut out = vec![];
    {
        let mut enc = png::Encoder::new(&mut out, 320, 180);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        enc.write_header()
            .map_err(io)?
            .write_image_data(pixels)
            .map_err(io)?;
    }
    Ok(out)
}

// A moving sunset, with a high contrast silhouette and a second cool palette.
// This is also available without a project, so authors need no user footage.
pub(crate) fn demo(frame: i64, cool: bool) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(320 * 180 * 4);
    let phase = frame as f32 / 60.;
    for y in 0..180 {
        for x in 0..320 {
            let u = x as f32 / 320.;
            let v = y as f32 / 180.;
            let dx = (u - 0.62 - 0.17 * phase.sin()) * 1.778;
            let dy = v - 0.41;
            let r = dx.hypot(dy);
            let glow = (1. - r * 1.6).max(0.).powi(4);
            let ridge = 0.55 + 0.06 * (u * 10. + phase).sin() + 0.025 * (u * 29.).cos();
            let [a, b, c] = if v > ridge {
                let line = (v * 220. + (u * 26. + v * 16.).cos() + phase * 4.)
                    .sin()
                    .max(0.);
                let sun = (1. - (dx.abs() * 3. - (v - 0.55) * 0.5).max(0.)).max(0.) * line;
                [18. + 192. * sun, 19. + 75. * sun, 48. + 60. * sun]
            } else if r < 0.115 {
                [255., 238., 174.]
            } else {
                [
                    40. + 330. * v + 120. * glow,
                    23. + 136. * v + 91. * glow,
                    99. + 26. * v - 50. * glow,
                ]
            };
            let rgb = if cool { [b, c + 45., a] } else { [a, b, c] };
            pixels.extend(rgb.map(|n| n as u8));
            pixels.push(255);
        }
    }
    pixels
}
pub(crate) fn demo_preview(
    p: &Package,
    params: &Value,
    frame: i64,
    mix: f32,
    before: bool,
) -> OvpResult<Vec<u8>> {
    if !(0..=ovp_time::MAX_SAFE_INT).contains(&frame) {
        return Err(invalid("Preview frame is outside the timeline"));
    }
    let params = p.params(params, true)?;
    if before {
        return png(&demo(frame, false));
    }
    let mut past: Option<Vec<u8>> = None;
    for at in (frame - p.history()).max(0)..=frame {
        let input = demo(at, false);
        let aux = demo(at, true);
        let time = at as f32 / 24.;
        let beat = 1. - (time * 2.).fract();
        past = Some(gpu::draw(
            p,
            &params,
            &gpu::Frame {
                width: 320,
                height: 180,
                pixels: &input,
                aux: Some(&aux),
                previous: past.as_deref(),
                at,
                time,
                progress: (at % 96) as f32 / 95.,
                audio: [beat, 0.5, 0.3, beat, 0.4],
                mix,
            },
        )?);
    }
    png(&past.unwrap())
}
pub fn preview_png(package: &Value, params: &Value, frame: i64) -> OvpResult<Vec<u8>> {
    demo_preview(&parse(package)?, params, frame, 1., false)
}

#[cfg(test)]
#[test]
fn shader_pixels_match_identity_and_all_examples_draw() {
    let raw = json!({"manifest":{"name":"Identity","version":"1.0.0","type":"effect"},"source":"vec4 effect(vec2 uv){return source(uv);}"});
    let params = json!({});
    let preview = |p: &Value, at| preview_png(p, &params, at).unwrap();
    let original = png(&demo(28, false)).unwrap();
    assert!(preview(&raw, 28) == original);
    for p in builtins() {
        let package = p.as_json();
        let pixels = preview(&package, 28);
        assert!(pixels != original, "{} has no effect", p.manifest["name"]);
        assert!(pixels == preview(&package, 28));
        // Exercise a cache hit from a different JSON serializer.
        let mut reordered = package.clone();
        if let Some(controls) = reordered["manifest"]["controls"].as_object_mut() {
            *controls = controls
                .iter()
                .rev()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            assert_eq!(digest_json(&reordered).unwrap(), p.hash);
            assert!(
                pixels == preview(&reordered, 28),
                "{} changed when controls were reordered",
                p.manifest["name"]
            );
        }
        if p.kind() == "transition" {
            assert!(preview(&package, 0) == png(&demo(0, false)).unwrap());
            assert!(preview(&package, 95) == png(&demo(95, true)).unwrap());
        }
    }
}
