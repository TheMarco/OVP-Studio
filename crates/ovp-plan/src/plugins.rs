//! P4 SUITE-001: Validated out-of-process plugin worker host strictly matching `plugin.schema.json`,
//! with SHA-256 `packageHash` verification, permission gating, and hard execution timeouts.

use ovp_format::{is_valid_id, ErrorCode, OvpError, OvpResult, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Strict 1:1 Rust model of `OVP-Developer-Kit-v4/schemas/plugin.schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginManifest {
    pub api_version: String,
    pub id: String,
    pub version: String,
    pub name: String,
    pub license: String,
    pub kind: PluginKind,
    pub permissions: Vec<PluginPermission>,
    pub entry: PluginEntry,
    pub controls: BTreeMap<String, PluginControlSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginKind {
    Effect,
    Provider,
    Macro,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginPermission {
    #[serde(rename = "frame.read")]
    FrameRead,
    #[serde(rename = "frame.write")]
    FrameWrite,
    #[serde(rename = "asset.read")]
    AssetRead,
    #[serde(rename = "proposal.write")]
    ProposalWrite,
    #[serde(rename = "provider.call")]
    ProviderCall,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginEntry {
    pub runtime: PluginRuntime,
    pub component: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginRuntime {
    Process,
    Declarative,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginControlSpec {
    pub label: String,
    #[serde(rename = "type")]
    pub control_type: String,
    pub unit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedPlugin {
    pub manifest: PluginManifest,
    pub package_hash: String,
    pub component_path: PathBuf,
}

impl VerifiedPlugin {
    pub fn wide_frames(&self) -> bool {
        // The V4 entry schema has a closed set of fields. A component suffix
        // lets existing packages keep their original, unambiguous wire format.
        self.manifest.entry.component.ends_with("_rgba16")
    }
}

pub fn validate_plugin_manifest(m: &PluginManifest) -> OvpResult<()> {
    if m.api_version != SCHEMA_VERSION {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "plugin apiVersion mismatch",
        ));
    }
    if !m.id.contains('.') || !is_valid_id(&m.entry.component) {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "invalid plugin id or entry.component",
        ));
    }
    for (k, c) in &m.controls {
        if !is_valid_id(k)
            || !matches!(
                c.control_type.as_str(),
                "slider" | "toggle" | "select" | "color" | "number"
            )
        {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                format!("invalid plugin control {k}"),
            ));
        }
        if let Some(st) = c.step {
            if st <= 0.0 || !st.is_finite() {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("control {k} step must be > 0"),
                ));
            }
        }
    }
    Ok(())
}

/// Load a plugin folder (`plugin.json` + component binary/script), validate against V4 schema,
/// and compute its deterministic SHA-256 `packageHash`.
pub fn load_verified_plugin(
    plugin_dir: impl AsRef<Path>,
    expected_hash: Option<&str>,
) -> OvpResult<VerifiedPlugin> {
    let dir = plugin_dir.as_ref().canonicalize().map_err(io)?;
    if dir.join("plugin.json").is_symlink() {
        return Err(denied());
    }
    let manifest_bytes = fs::read(dir.join("plugin.json"))
        .map_err(|e| OvpError::new(ErrorCode::NotFound, format!("plugin.json: {e}")))?;
    let document =
        ovp_format::parse_strict_json(std::str::from_utf8(&manifest_bytes).map_err(io)?)?;
    static VALIDATOR: std::sync::OnceLock<jsonschema::Validator> = std::sync::OnceLock::new();
    let validator = VALIDATOR.get_or_init(|| {
        jsonschema::validator_for(
            &serde_json::from_str(include_str!(
                "../../../OVP-Developer-Kit-v4/schemas/plugin.schema.json"
            ))
            .unwrap(),
        )
        .unwrap()
    });
    validator
        .validate(&document)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()))?;
    let manifest: PluginManifest = serde_json::from_value(document)
        .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, format!("plugin.json parse: {e}")))?;
    validate_plugin_manifest(&manifest)?;

    let component_path = dir.join(&manifest.entry.component);
    if component_path.is_symlink() {
        return Err(denied());
    }
    let comp_bytes = if manifest.entry.runtime == PluginRuntime::Process {
        fs::read(&component_path)
            .map_err(|e| OvpError::new(ErrorCode::NotFound, format!("plugin component: {e}")))?
    } else {
        Vec::new()
    };

    let mut hasher = Sha256::new();
    hasher.update(&manifest_bytes);
    hasher.update(b"\0");
    hasher.update(&comp_bytes);
    let package_hash = hex::encode(hasher.finalize());

    if let Some(exp) = expected_hash {
        if package_hash != exp {
            return Err(OvpError::new(
                ErrorCode::HashMismatch,
                format!("plugin packageHash mismatch: disk={package_hash} expected={exp}"),
            ));
        }
    }

    Ok(VerifiedPlugin {
        manifest,
        package_hash,
        component_path,
    })
}

/// Execute a verified out-of-process effect plugin with strict permission checks & timeout isolation.
/// A JSON line identifies the pixel encoding and extent. The worker must return
/// exactly the same extent and format. The version is pinned by the hashed entry name.
pub fn execute_process_effect_plugin(
    plugin: &VerifiedPlugin,
    width: u32,
    height: u32,
    rgba_in: &[u8],
    params: &BTreeMap<String, Value>,
    timeout_ms: u64,
) -> OvpResult<Vec<u8>> {
    WorkerPool::default().process(plugin, width, height, rgba_in, params, timeout_ms)
}

mod stream;
pub(crate) use stream::WorkerPool;

fn check_frame(
    plugin: &VerifiedPlugin,
    width: u32,
    height: u32,
    rgba_in: &[u8],
) -> OvpResult<usize> {
    if plugin.manifest.kind != PluginKind::Effect
        || plugin.manifest.entry.runtime != PluginRuntime::Process
    {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "plugin is not a process effect worker",
        ));
    }
    if !plugin
        .manifest
        .permissions
        .contains(&PluginPermission::FrameRead)
        || !plugin
            .manifest
            .permissions
            .contains(&PluginPermission::FrameWrite)
    {
        return Err(OvpError::new(
            ErrorCode::PermissionDenied,
            "plugin lacks frame.read / frame.write permissions",
        ));
    }
    let checked = load_verified_plugin(
        plugin.component_path.parent().ok_or_else(denied)?,
        Some(&plugin.package_hash),
    )?;
    if checked != *plugin {
        return Err(denied());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(if plugin.wide_frames() { 8 } else { 4 }))
        .filter(|&n| n <= 256 * 1024 * 1024 && n == rgba_in.len())
        .ok_or_else(denied)?;
    Ok(expected)
}

fn spawn_worker(checked: &VerifiedPlugin) -> OvpResult<std::process::Child> {
    let mut cmd = restricted_command(&checked.component_path)?;
    cmd.current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(io)
}

fn legacy_frame(
    plugin: &VerifiedPlugin,
    width: u32,
    height: u32,
    rgba_in: &[u8],
    params: &BTreeMap<String, Value>,
    timeout_ms: u64,
) -> OvpResult<Vec<u8>> {
    let expected = rgba_in.len();
    let mut child = spawn_worker(plugin)?;
    let mut input = crate::worker_input(&mut child)?;
    let mut output = child
        .stdout
        .take()
        .ok_or_else(denied)?
        .take(expected as u64 + 1);
    let (format, version) = if plugin.wide_frames() {
        ("rgba16le-linear-rec709", 2)
    } else {
        ("rgba8-srgb", 1)
    };
    let header = serde_json::json!({"width":width,"height":height,"params":params,"format":format,"version":version});
    // Drain both pipes concurrently. The deadline includes the first write.
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || -> std::io::Result<()> {
            writeln!(input, "{header}")?;
            input.write_all(rgba_in)
        });
        let reader = scope.spawn(move || -> std::io::Result<_> {
            let mut buf = Vec::with_capacity(expected);
            output.read_to_end(&mut buf)?;
            Ok(buf)
        });
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.clamp(50, 30000));
        loop {
            if let Some(status) = child.try_wait().map_err(io)? {
                if !status.success() {
                    return Err(OvpError::new(
                        ErrorCode::WorkerCrash,
                        format!("worker exited {status}"),
                    ));
                }
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(OvpError::new(
                    ErrorCode::WorkerCrash,
                    "worker deadline exceeded",
                ));
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        writer.join().map_err(|_| denied())?.map_err(io)?;
        let data = reader.join().map_err(|_| denied())?.map_err(io)?;
        if data.len() != expected {
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                "invalid worker frame extent",
            ));
        }
        Ok(data)
    })
}

fn io(e: impl std::fmt::Display) -> OvpError {
    OvpError::new(ErrorCode::IoFailure, e.to_string())
}
fn denied() -> OvpError {
    OvpError::new(
        ErrorCode::PermissionDenied,
        "untrusted or unsupported plugin",
    )
}

#[cfg(target_os = "macos")]
fn restricted_command(worker: &Path) -> OvpResult<Command> {
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.arg("-D")
        .arg(format!("WORKER={}", worker.display()))
        .arg("-p")
        .arg(include_str!("worker.sb"))
        .arg(worker);
    Ok(cmd)
}

#[cfg(target_os = "linux")]
fn restricted_command(worker: &Path) -> OvpResult<Command> {
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.args([
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--ro-bind",
        "/usr",
        "/usr",
        "--ro-bind-try",
        "/lib",
        "/lib",
        "--ro-bind-try",
        "/lib64",
        "/lib64",
        "--symlink",
        "usr/bin",
        "/bin",
        "--ro-bind",
    ])
    .arg(worker)
    .args(["/worker", "/worker"]);
    Ok(cmd)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn restricted_command(_: &Path) -> OvpResult<Command> {
    Err(denied())
}

#[cfg(test)]
thread_local! { pub(crate) static TEST_ROOT: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) }; }

pub fn root() -> OvpResult<PathBuf> {
    #[cfg(test)]
    if let Some(root) = TEST_ROOT.with(|p| p.borrow().clone()) {
        return Ok(root);
    }

    Ok(dirs::data_local_dir()
        .ok_or_else(denied)?
        .join("OVP Studio/plugins"))
}

pub fn installed(hash: &str) -> OvpResult<VerifiedPlugin> {
    if !ovp_format::is_valid_hash(hash) {
        return Err(denied());
    }
    let dir = root()?.join(hash);
    if dir.is_symlink() {
        return Err(denied());
    }
    let p = load_verified_plugin(dir, Some(hash))?;
    if p.manifest.kind != PluginKind::Effect
        || p.manifest.entry.runtime != PluginRuntime::Process
        || !p
            .manifest
            .permissions
            .contains(&PluginPermission::FrameRead)
        || !p
            .manifest
            .permissions
            .contains(&PluginPermission::FrameWrite)
        || p.manifest.permissions.len() != 2
        || ovp_domain::builtin_param_keys(&p.manifest.id).is_some()
    {
        return Err(denied());
    }
    Ok(p)
}

pub fn refresh() -> OvpResult<Vec<Value>> {
    crate::shaders::refresh()?;
    let mut list = Vec::new();
    let dir = root()?;
    if !dir.exists() {
        return Ok(list);
    }
    for item in fs::read_dir(dir).map_err(io)? {
        let id = match item {
            Ok(entry) => entry.file_name().to_string_lossy().to_string(),
            Err(err) => {
                eprintln!("Skipping unreadable plug-in entry. {err}");
                continue;
            }
        };
        if !ovp_format::is_valid_hash(&id) {
            continue;
        }
        let p = match installed(&id) {
            Ok(p) => p,
            Err(err) => {
                eprintln!("Skipping plug-in {id}. {}", err.message);
                continue;
            }
        };
        let m = p.manifest;
        ovp_domain::validate::register_installed_effect(
            &m.id,
            &id,
            &m.version,
            serde_json::json!(m.controls),
        );
        list.push(serde_json::json!({"id":m.id,"version":m.version,"name":m.name,"license":m.license,"packageHash":id}));
    }
    Ok(list)
}

pub fn install(dir: &Path, expected: &str) -> OvpResult<Value> {
    let p = load_verified_plugin(dir, Some(expected))?;
    restricted_command(&p.component_path)?;
    if p.manifest.permissions.len() != 2
        || !p
            .manifest
            .permissions
            .contains(&PluginPermission::FrameRead)
        || !p
            .manifest
            .permissions
            .contains(&PluginPermission::FrameWrite)
        || p.manifest.kind != PluginKind::Effect
        || p.manifest.entry.runtime != PluginRuntime::Process
        || ovp_domain::builtin_param_keys(&p.manifest.id).is_some()
    {
        return Err(denied());
    }
    let root = root()?;
    fs::create_dir_all(&root).map_err(io)?;
    let destination = root.join(expected);
    let installed = || -> OvpResult<Value> {
        if destination.is_symlink() {
            return Err(denied());
        }
        load_verified_plugin(&destination, Some(expected))?;
        Ok(serde_json::json!({"installed":p.manifest.id,"packageHash":expected}))
    };
    if destination.exists() {
        return installed();
    }
    let stage = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(&root)
        .map_err(io)?;
    let tmp = stage.path();
    fs::copy(dir.join("plugin.json"), tmp.join("plugin.json")).map_err(io)?;
    fs::copy(&p.component_path, tmp.join(&p.manifest.entry.component)).map_err(io)?;
    load_verified_plugin(&tmp, Some(expected))?;
    if let Err(e) = fs::rename(tmp, &destination) {
        if !destination.exists() {
            return Err(io(e));
        }
    }
    installed()
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn installed_effect_commits_and_processes_real_scene_pixels() {
    use ovp_domain::ProjectReducer;
    use ovp_format::{parse_dto, Project, Transaction};
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    TEST_ROOT.with(|p| *p.borrow_mut() = Some(tmp.path().join("installed")));
    let src = tmp.path().join("source");
    fs::create_dir_all(&src).unwrap();
    let manifest = json!({
        "apiVersion":SCHEMA_VERSION, "id":"studio.invert.alpha","version":"1.0.0",
        "name":"RGB Invert","license":"MIT","kind":"effect","permissions":["frame.read","frame.write"],
        "entry":{"runtime":"process","component":"worker"},"controls":{}
    });
    fs::write(src.join("plugin.json"), manifest.to_string()).unwrap();
    let worker = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ovp-suite/src/test_worker.c");
    assert!(Command::new("cc")
        .arg(worker)
        .arg("-o")
        .arg(src.join("worker"))
        .status()
        .unwrap()
        .success());
    let hash = load_verified_plugin(&src, None).unwrap().package_hash;
    assert!(install(&src, &"0".repeat(64)).is_err());
    install(&src, &hash).unwrap();
    let damaged = "a".repeat(64);
    fs::create_dir(root().unwrap().join(&damaged)).unwrap();
    assert!(installed(&damaged).is_err());
    let verified = refresh().unwrap();
    assert_eq!(verified.len(), 1);
    assert_eq!(verified[0]["packageHash"], hash);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
    let p: Project = parse_dto(&fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
    let tx:Transaction=parse_dto(&json!({"apiVersion":SCHEMA_VERSION,"projectId":"film",
        "branchId":"main","baseRevision":0,"description":"Apply the pinned effect","transactionId":"try_plugin",
        "operations":[{"op":"effect.put","sequenceId":"main","clipId":"opening","effectId":"inv","index":0,
        "effect":{"type":"studio.invert.alpha","version":"1.0.0","enabled":true,"packageHash":hash,"params":{}}}]}).to_string()).unwrap();
    let mut reducer = ProjectReducer::new(p.clone(), "main").unwrap();
    reducer.submit(&tx, "human", false, Some(1)).unwrap();
    let mut renderer = super::SceneRenderer::new(true).unwrap();
    let render = |r: &mut super::SceneRenderer, p: &Project| {
        r.render_frame_rgba(
            p,
            "main",
            5,
            &dir,
            true,
            Some(ovp_metal::TransferMode::Srgb),
        )
    };
    let a = render(&mut renderer, &p).unwrap().0;
    let b = render(&mut renderer, &reducer.project).unwrap().0;
    assert!(a
        .chunks_exact(4)
        .zip(b.chunks_exact(4))
        .all(|(x, y)| (0..3).all(|k| (x[k] as i16 + y[k] as i16 - 255).abs() <= 1)));
    let mut v2 = manifest.clone();
    v2["entry"]["component"] = json!("invert_rgba16");
    v2["id"] = json!("studio.wide.invert");
    fs::copy(src.join("worker"), src.join("invert_rgba16")).unwrap();
    fs::write(src.join("plugin.json"), v2.to_string()).unwrap();
    let wide_hash = load_verified_plugin(&src, None).unwrap().package_hash;
    install(&src, &wide_hash).unwrap();
    refresh().unwrap();
    let wide = installed(&wide_hash).unwrap();
    let pixels = [1u8, 0, 0, 1, 254, 255, 3, 4];
    assert_eq!(
        execute_process_effect_plugin(&wide, 1, 1, &pixels, &BTreeMap::new(), 2500).unwrap(),
        [254, 255, 255, 254, 1, 0, 3, 4]
    );
    assert!(
        execute_process_effect_plugin(&wide, 1, 1, &pixels[..4], &BTreeMap::new(), 2500).is_err()
    );
    v2["entry"]["component"] = json!("invert_stream_rgba16");
    fs::copy(src.join("worker"), src.join("invert_stream_rgba16")).unwrap();
    fs::write(src.join("plugin.json"), v2.to_string()).unwrap();
    let stream = load_verified_plugin(&src, None).unwrap();
    let mut pool = WorkerPool::default();
    for value in [1, 1, 2] {
        let params = BTreeMap::from([("gain".to_string(), json!(value))]);
        assert_eq!(
            pool.process(&stream, 1, 1, &pixels, &params, 2500).unwrap(),
            pixels
        );
    }
    pool.check_lifecycle();
    let mut project = reducer.project.clone();
    let fx = project
        .sequences
        .get_mut("main")
        .unwrap()
        .clips
        .get_mut("opening")
        .unwrap()
        .effects
        .get_mut("inv")
        .unwrap();
    fx.effect_type = "studio.wide.invert".into();
    fx.package_hash = Some(wide_hash);
    assert_ne!(render(&mut renderer, &project).unwrap().0, a);
    fs::write(root().unwrap().join(&hash).join("worker"), b"changed").unwrap();
    assert!(render(&mut renderer, &reducer.project).is_err());
}
