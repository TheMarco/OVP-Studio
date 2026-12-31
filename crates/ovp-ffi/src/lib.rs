//! C ABI shared library (`libovp_engine.dylib`) exposing the complete OVP v4 Rust + Metal + FFmpeg +
//! CoreAudio + SQLite engine to the native macOS SwiftUI Studio app (`apps/macos`).

use ovp_audio::{write_wav_f32, AudioBuffer48k};
#[cfg(test)]
use ovp_domain::ProjectReducer;
use ovp_format::{
    parse_dto, BlendSpace, Clip, ClipFades, ClipSource, ColorConfig, EditorialIntent, ErrorCode,
    OvpError, OvpResult, Project, SdrView, Sequence, Stream, Track, TrackKind, TrackMix,
    Transaction,
};
use ovp_io::{
    export_aaf_manifest, export_cmx3600_edl, export_fcpxml, export_otio, import_fcpxml, import_otio,
};
use ovp_media::{probe_media_asset, VideoDecoder};
use ovp_plan::{preflight_export, proxy_path_for, ExportPreset, SceneRenderer};
use ovp_session::{Capability, Grant, SessionHost};
use ovp_store::BranchMergeMode;
use ovp_suite::{
    build_handoff_return_transaction, export_audacity_stem_handoff,
    export_neuralchroma_plate_handoff, JobCurrency, JobEgress, JobIntent, JobLedger,
};
use ovp_time::{frame_sample, Rational, WireRational, AUDIO_RATE};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const INSPECTOR_REGISTRY_JSON: &str =
    include_str!("../../../OVP-Developer-Kit-v5/schemas/inspector.json");

#[derive(Clone)]
struct ActiveWorkspace {
    _agent_host: Arc<ovp_mcp::ipc::DesktopHost>,
    dir: PathBuf,
    host: Arc<SessionHost>,
    human: Grant,
}

pub struct OvpEngine {
    workspace: Mutex<Option<ActiveWorkspace>>,
    #[cfg(target_os = "macos")]
    bridge: Mutex<Option<Arc<ovp_mcp::studio::Bridge>>>,
    renderer: Mutex<Option<SceneRenderer>>,
    audio_clock: Mutex<Option<ovp_media::SequencePlayback>>,
    import_progress: std::sync::atomic::AtomicI32,
    export_progress: std::sync::atomic::AtomicI32,
}

struct ExportReset<'a>(&'a std::sync::atomic::AtomicI32);
impl Drop for ExportReset<'_> {
    fn drop(&mut self) {
        self.0.store(-1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl OvpEngine {
    fn renderer_guard(&self) -> std::sync::MutexGuard<'_, Option<SceneRenderer>> {
        self.renderer.lock().unwrap_or_else(|err| {
            let mut slot = err.into_inner();
            *slot = None;
            self.renderer.clear_poison();
            slot
        })
    }

    fn new() -> Self {
        Self {
            workspace: Mutex::new(None),
            #[cfg(target_os = "macos")]
            bridge: Mutex::new(None),
            renderer: Mutex::new(None),
            audio_clock: Mutex::new(None),
            import_progress: std::sync::atomic::AtomicI32::new(-1),
            export_progress: std::sync::atomic::AtomicI32::new(-1),
        }
    }

    fn with_ws<T>(&self, f: impl FnOnce(&ActiveWorkspace) -> OvpResult<T>) -> OvpResult<T> {
        let ws = self
            .workspace
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "no project open"))?;
        f(&ws)
    }

    fn ensure_renderer<'a>(g: &'a mut Option<SceneRenderer>) -> OvpResult<&'a mut SceneRenderer> {
        if g.is_none() {
            *g = Some(SceneRenderer::new(true)?);
        }
        Ok(g.as_mut().unwrap())
    }

    fn prepare_workspace(
        dir: PathBuf,
        initial: Option<&Project>,
    ) -> OvpResult<(ActiveWorkspace, Project)> {
        let db = ovp_session::journal_path(&dir)?;
        let pfile = dir.join("project.json");
        let loaded_init =
            if initial.is_none() && pfile.exists() && !ovp_session::journal_initialized(&db)? {
                Some(ovp_session::load_editor_project(&dir, false)?)
            } else {
                None
            };
        let eff_init = initial.or(loaded_init.as_ref());
        ovp_plan::plugins::refresh()?;
        let mut session = SessionHost::open(&db, eff_init, Some(pfile))?;
        session.enable_editor()?;
        let host = Arc::new(session);
        let human = host.local_reviewer();
        let snap = host.snapshot(&human, None, "main")?;
        let agent_host = ovp_mcp::ipc::DesktopHost::start(&dir, &db, &host)?;
        Ok((
            ActiveWorkspace {
                _agent_host: agent_host,
                dir,
                host,
                human,
            },
            snap,
        ))
    }

    fn activate_workspace(&self, next: ActiveWorkspace) {
        *self.renderer_guard() = None;
        *self.audio_clock.lock().unwrap() = None;
        let mut workspace = self.workspace.lock().unwrap();
        #[cfg(target_os = "macos")]
        if let Some(bridge) = self.bridge.lock().unwrap().as_ref() {
            bridge.select(&next._agent_host);
        }
        *workspace = Some(next);
    }

    fn attach_workspace(&self, dir: PathBuf, initial: Option<&Project>) -> OvpResult<Project> {
        let (next, snap) = Self::prepare_workspace(dir, initial)?;
        self.activate_workspace(next);
        Ok(snap)
    }
}

fn cstr_opt(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(p).to_str().ok().map(|s| s.to_string()) }
}

fn cstr_or(p: *const c_char, fallback: &str) -> String {
    cstr_opt(p)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn to_cstring(s: String) -> *mut c_char {
    CString::new(s)
        .unwrap_or_else(|_| {
            CString::new(r#"{"ok":false,"error":{"code":"IO_FAILURE","message":"nul byte"}}"#)
                .unwrap()
        })
        .into_raw()
}

fn guard_json(f: impl FnOnce() -> *mut c_char) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| {
        to_cstring(r#"{"ok":false,"error":{"code":"WORKER_CRASH","message":"Engine panic contained at C boundary"}}"#.into())
    })
}

fn wrap_result<T: Serialize>(res: OvpResult<T>) -> *mut c_char {
    let val = match res {
        Ok(data) => json!({ "ok": true, "data": data }),
        Err(err) => json!({ "ok": false, "error": err }),
    };
    to_cstring(serde_json::to_string(&val).unwrap_or_else(|_| r#"{"ok":false}"#.into()))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn create_demo_workspace(demo_dir: &Path) -> OvpResult<Project> {
    fs::create_dir(demo_dir.join("media"))
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;

    // Synthesize a crisp 16-second 1280x720 HD H.264 clip via VideoToolbox so the studio opens
    // immediately with real zero-copy Metal playback and vivid motion!
    let hd_mov = demo_dir.join("media/demo_hd.mov");
    let ffmpeg_ok = ovp_media::media_tool("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1280x720:rate=24000/1001:duration=16",
            "-c:v",
            "h264_videotoolbox",
            "-b:v",
            "8M",
            "-pix_fmt",
            "nv12",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-color_range",
            "tv",
        ])
        .arg(&hd_mov)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let (video_path, video_uri, seq_w, seq_h, s_in1, s_in2, s_in3) = if ffmpeg_ok && hd_mov.exists()
    {
        (
            hd_mov,
            "media/demo_hd.mov",
            1280i64,
            720i64,
            WireRational::from_reduced(0, 1),
            WireRational::from_reduced(6, 1),
            WireRational::from_reduced(10, 1),
        )
    } else {
        // VideoToolbox can leave an empty file when hardware is unavailable.
        // The fallback must also work on a machine without the source tree.
        let _ = fs::remove_file(&hd_mov);
        let kit_fixture =
            include_bytes!("../../../OVP-Developer-Kit-v4/fixture/media/numbered.mov");
        let dst_mov = demo_dir.join("media/numbered.mov");
        fs::write(&dst_mov, kit_fixture)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        (
            dst_mov,
            "media/numbered.mov",
            320i64,
            180i64,
            WireRational::from_reduced(0, 1),
            WireRational::from_reduced(2, 1),
            WireRational::from_reduced(4, 1),
        )
    };

    // Synthesize a clean 16-second 48 kHz stereo studio WAV stem with pauses for waveforms & BS.1770
    let total_samples = 48_000 * 16;
    let mut wav_buf = AudioBuffer48k::silence(total_samples);
    for i in 0..total_samples {
        let t = i as f64 / 48_000.0;
        let pause = (t > 5.2 && t < 6.0) || (t > 10.5 && t < 11.3);
        if !pause {
            let env = (0.45 + 0.55 * (2.0 * std::f64::consts::PI * 1.6 * t).sin()) * 0.28;
            let l_sig = (2.0 * std::f64::consts::PI * 220.0 * t).sin() * 0.52
                + (2.0 * std::f64::consts::PI * 330.0 * t).sin() * 0.30
                + (2.0 * std::f64::consts::PI * 440.0 * t).sin() * 0.18;
            let r_sig = (2.0 * std::f64::consts::PI * 220.0 * t).sin() * 0.48
                + (2.0 * std::f64::consts::PI * 331.5 * t).sin() * 0.32
                + (2.0 * std::f64::consts::PI * 550.0 * t).sin() * 0.20;
            wav_buf.left[i] = (env * l_sig) as f32;
            wav_buf.right[i] = (env * r_sig) as f32;
        }
    }
    let dst_wav = demo_dir.join("media/voice.wav");
    write_wav_f32(&dst_wav, &wav_buf)?;

    let probed_v = probe_media_asset(&video_path, video_uri, None)?;
    let probed_a = probe_media_asset(&dst_wav, "media/voice.wav", None)?;
    let fps = WireRational::from_reduced(24000, 1001);
    let fps_r = Rational::new(24000, 1001).unwrap();
    let s144 = frame_sample(144, fps_r).unwrap();
    let s240 = frame_sample(240, fps_r).unwrap();
    let s360 = frame_sample(360, fps_r).unwrap();

    Ok(Project {
        format: "ovp".into(),
        schema_version: ovp_format::V5_SCHEMA_VERSION.into(),
        project_id: "film".into(),
        revision: 0,
        name: "OVP Studio Demo Cut".into(),
        blend_space: BlendSpace::Linear,
        audio_rate: AUDIO_RATE,
        color: ColorConfig::Sdr {
            working: "linear-rec709".into(),
            view: SdrView::Rec709Bt1886,
        },
        main_sequence_id: "main".into(),
        assets: BTreeMap::from([
            ("a_src".into(), probed_v.asset),
            ("a_voice".into(), probed_a.asset),
        ]),
        sequences: BTreeMap::from([(
            "main".into(),
            Sequence {
                name: "Main Cut".into(),
                fps,
                width: seq_w,
                height: seq_h,
                track_order: vec!["v1".into(), "v2".into(), "a1".into(), "a2".into()],
                tracks: BTreeMap::from([
                    (
                        "v1".into(),
                        Track {
                            name: "Picture A".into(),
                            kind: TrackKind::Video,
                            locked: false,
                            enabled: true,
                            mix: None,
                            extensions: None,
                        },
                    ),
                    (
                        "v2".into(),
                        Track {
                            name: "Overlay B".into(),
                            kind: TrackKind::Video,
                            locked: false,
                            enabled: true,
                            mix: None,
                            extensions: None,
                        },
                    ),
                    (
                        "a1".into(),
                        Track {
                            name: "Voice".into(),
                            kind: TrackKind::Audio,
                            locked: false,
                            enabled: true,
                            mix: Some(TrackMix {
                                gain_db: 0.0,
                                pan: 0.0,
                            }),
                            extensions: None,
                        },
                    ),
                    (
                        "a2".into(),
                        Track {
                            name: "Ambience".into(),
                            kind: TrackKind::Audio,
                            locked: false,
                            enabled: true,
                            mix: Some(TrackMix {
                                gain_db: -6.0,
                                pan: 0.0,
                            }),
                            extensions: None,
                        },
                    ),
                ]),
                clips: BTreeMap::from([
                    (
                        "c1".into(),
                        Clip {
                            name: "Opening Shot".into(),
                            track_id: "v1".into(),
                            source: ClipSource::Asset {
                                asset_id: "a_src".into(),
                                stream_id: "picture".into(),
                            },
                            start: 0,
                            length: 144,
                            source_in: s_in1,
                            speed: WireRational::from_reduced(1, 1),
                            enabled: true,
                            effects: BTreeMap::new(),
                            effect_order: vec![],
                            link_group: Some("lg1".into()),
                            extensions: None,
                            fades: None,
                        },
                    ),
                    (
                        "c2".into(),
                        Clip {
                            name: "Mid Beat".into(),
                            track_id: "v1".into(),
                            source: ClipSource::Asset {
                                asset_id: "a_src".into(),
                                stream_id: "picture".into(),
                            },
                            start: 144,
                            length: 96,
                            source_in: s_in2,
                            speed: WireRational::from_reduced(1, 1),
                            enabled: true,
                            effects: BTreeMap::new(),
                            effect_order: vec![],
                            link_group: Some("lg2".into()),
                            extensions: None,
                            fades: None,
                        },
                    ),
                    (
                        "c3".into(),
                        Clip {
                            name: "Closing Shot".into(),
                            track_id: "v1".into(),
                            source: ClipSource::Asset {
                                asset_id: "a_src".into(),
                                stream_id: "picture".into(),
                            },
                            start: 240,
                            length: 120,
                            source_in: s_in3,
                            speed: WireRational::from_reduced(1, 1),
                            enabled: true,
                            effects: BTreeMap::new(),
                            effect_order: vec![],
                            link_group: Some("lg3".into()),
                            extensions: None,
                            fades: None,
                        },
                    ),
                    (
                        "a_c1".into(),
                        Clip {
                            name: "Voice Take 1".into(),
                            track_id: "a1".into(),
                            source: ClipSource::Asset {
                                asset_id: "a_voice".into(),
                                stream_id: "sound".into(),
                            },
                            start: 0,
                            length: s144,
                            source_in: WireRational::from_reduced(0, 1),
                            speed: WireRational::from_reduced(1, 1),
                            enabled: true,
                            effects: BTreeMap::new(),
                            effect_order: vec![],
                            link_group: Some("lg1".into()),
                            extensions: None,
                            fades: Some(ClipFades {
                                head: Some(480),
                                tail: Some(480),
                            }),
                        },
                    ),
                    (
                        "a_c2".into(),
                        Clip {
                            name: "Voice Take 2".into(),
                            track_id: "a1".into(),
                            source: ClipSource::Asset {
                                asset_id: "a_voice".into(),
                                stream_id: "sound".into(),
                            },
                            start: s144,
                            length: s240 - s144,
                            source_in: WireRational::from_reduced(6, 1),
                            speed: WireRational::from_reduced(1, 1),
                            enabled: true,
                            effects: BTreeMap::new(),
                            effect_order: vec![],
                            link_group: Some("lg2".into()),
                            extensions: None,
                            fades: Some(ClipFades {
                                head: Some(480),
                                tail: Some(480),
                            }),
                        },
                    ),
                    (
                        "a_c3".into(),
                        Clip {
                            name: "Voice Closing".into(),
                            track_id: "a1".into(),
                            source: ClipSource::Asset {
                                asset_id: "a_voice".into(),
                                stream_id: "sound".into(),
                            },
                            start: s240,
                            length: s360 - s240,
                            source_in: WireRational::from_reduced(10, 1),
                            speed: WireRational::from_reduced(1, 1),
                            enabled: true,
                            effects: BTreeMap::new(),
                            effect_order: vec![],
                            link_group: Some("lg3".into()),
                            extensions: None,
                            fades: Some(ClipFades {
                                head: Some(480),
                                tail: Some(960),
                            }),
                        },
                    ),
                ]),
                markers: BTreeMap::new(),
                transitions: BTreeMap::new(),
                extensions: None,
            },
        )]),
        styles: BTreeMap::new(),
        required_features: vec![],
        extensions: None,
    })
}

// ============================================================================
// C ABI Exports
// ============================================================================

#[no_mangle]
pub extern "C" fn ovp_engine_create() -> *mut OvpEngine {
    std::panic::catch_unwind(|| Box::into_raw(Box::new(OvpEngine::new())))
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn ovp_engine_destroy(eng: *mut OvpEngine) {
    if !eng.is_null() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(Box::from_raw(eng))));
    }
}

/// Standalone help can run off the UI thread, even before a project opens.
/// No editor or project handle is accepted. Use ovp_string_free on the reply.
///
/// # Safety
/// `body` must be null or a valid NUL-terminated string for this call.
#[no_mangle]
pub unsafe extern "C" fn ovp_help_request_json(body: *const c_char) -> *mut c_char {
    guard_json(|| {
        wrap_result(
            ovp_help::request(&cstr_or(body, ""))
                .map_err(|message| OvpError::new(ErrorCode::InvalidInput, message)),
        )
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_string_free(s: *mut c_char) {
    if !s.is_null() {
        let _ =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(CString::from_raw(s))));
    }
}

#[no_mangle]
pub extern "C" fn ovp_inspector_registry_json() -> *mut c_char {
    guard_json(|| {
        let res = (|| -> OvpResult<Value> {
            let mut reg: Value = serde_json::from_str(INSPECTOR_REGISTRY_JSON)
                .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
            if let Some(obj) = reg.as_object_mut() {
                // Merge Studio built-in Track #3 Color Grade & 3D LUT specs without modifying frozen V4 kit
                obj.insert(
                    "color.grade".into(),
                    json!({
                        "version": "1.0.0",
                        "target": "video",
                        "controls": {
                            "liftR":      { "min": -1.0, "max": 1.0, "default": 0.0, "step": 0.01, "unit": "" },
                            "liftG":      { "min": -1.0, "max": 1.0, "default": 0.0, "step": 0.01, "unit": "" },
                            "liftB":      { "min": -1.0, "max": 1.0, "default": 0.0, "step": 0.01, "unit": "" },
                            "gammaR":     { "min": 0.1,  "max": 4.0, "default": 1.0, "step": 0.01, "unit": "" },
                            "gammaG":     { "min": 0.1,  "max": 4.0, "default": 1.0, "step": 0.01, "unit": "" },
                            "gammaB":     { "min": 0.1,  "max": 4.0, "default": 1.0, "step": 0.01, "unit": "" },
                            "gainR":      { "min": 0.0,  "max": 4.0, "default": 1.0, "step": 0.01, "unit": "" },
                            "gainG":      { "min": 0.0,  "max": 4.0, "default": 1.0, "step": 0.01, "unit": "" },
                            "gainB":      { "min": 0.0,  "max": 4.0, "default": 1.0, "step": 0.01, "unit": "" },
                            "temp":       { "min": -1.0, "max": 1.0, "default": 0.0, "step": 0.01, "unit": "" },
                            "tint":       { "min": -1.0, "max": 1.0, "default": 0.0, "step": 0.01, "unit": "" },
                            "saturation": { "min": 0.0,  "max": 3.0, "default": 1.0, "step": 0.01, "unit": "×" },
                            "contrast":   { "min": 0.1,  "max": 3.0, "default": 1.0, "step": 0.01, "unit": "×" }
                        }
                    }),
                );
                obj.insert(
                    "color.lut".into(),
                    json!({
                        "version": "1.0.0",
                        "target": "video",
                        "controls": {
                            "intensity": { "min": 0.0, "max": 1.0, "default": 1.0, "step": 0.01, "unit": "" }
                        }
                    }),
                );
            }
            Ok(reg)
        })();
        wrap_result(res)
    })
}

fn open_demo_at(eng: &OvpEngine, demo_dir: PathBuf, reset: bool) -> OvpResult<Value> {
    if reset {
        if let Some(ws) = eng
            .workspace
            .lock()
            .unwrap()
            .as_ref()
            .filter(|ws| ws.dir == demo_dir)
        {
            ws.host.flush_portable(ws.dir.join("project.json"))?;
        }
    }
    ovp_session::open_demo(&demo_dir, reset, create_demo_workspace, |initial| {
        let (next, project) = OvpEngine::prepare_workspace(demo_dir.clone(), initial)?;
        let document = demo_dir.join("project.json");
        if initial.is_some() || !document.exists() {
            next.host.flush_portable(&document)?;
        }
        let inspect = next.host.inspect(&next.human, "main")?;
        eng.activate_workspace(next);
        Ok(json!({
            "projectDir": demo_dir.to_string_lossy(),
            "project": project,
            "inspect": inspect
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_open_demo_json(eng: *mut OvpEngine, reset: bool) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        wrap_result(open_demo_at(
            &*eng,
            std::env::temp_dir().join("ovp-studio-demo-5"),
            reset,
        ))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_migrate_v3_json(dir: *const c_char) -> *mut c_char {
    guard_json(|| {
        let dir = PathBuf::from(cstr_or(dir, ""));
        wrap_result(ovp_session::load_editor_project(&dir, true).map(|_| true))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_open_project_json(
    eng: *mut OvpEngine,
    dir: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let res = (|| -> OvpResult<Value> {
            let d = PathBuf::from(cstr_or(dir, ""));
            // A failed open can roll back a package replacement. Keep the prior
            // workspace and agent connection live until the new one is ready.
            let (next, project) = OvpEngine::prepare_workspace(d, None)?;
            let inspect = next.host.inspect(&next.human, "main")?;
            let payload = json!({ "projectDir": next.dir.to_string_lossy(), "project": project, "inspect": inspect });
            eng.activate_workspace(next);
            Ok(payload)
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_create_project_json(
    eng: *mut OvpEngine,
    dir: *const c_char,
    name: *const c_char,
    fps_num: i64,
    fps_den: i64,
    width: i64,
    height: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let res = (|| -> OvpResult<Value> {
            let d = PathBuf::from(cstr_or(dir, ""));
            let fps = Rational::new(fps_num as i128, fps_den as i128)?.to_wire_nonneg()?;
            let proj = Project {
                format: "ovp".into(),
                schema_version: ovp_format::V5_SCHEMA_VERSION.into(),
                project_id: format!("p_{}", uuid::Uuid::new_v4().simple()),
                revision: 0,
                name: cstr_or(name, "Untitled Cut"),
                blend_space: BlendSpace::Linear,
                audio_rate: AUDIO_RATE,
                color: ColorConfig::Sdr {
                    working: "linear-rec709".into(),
                    view: SdrView::Rec709Bt1886,
                },
                main_sequence_id: "main".into(),
                assets: BTreeMap::new(),
                sequences: BTreeMap::from([(
                    "main".into(),
                    Sequence {
                        name: "Main Cut".into(),
                        fps,
                        width,
                        height,
                        track_order: vec!["v1".into(), "v2".into(), "a1".into(), "a2".into()],
                        tracks: BTreeMap::from([
                            (
                                "v1".into(),
                                Track {
                                    name: "Picture A".into(),
                                    kind: TrackKind::Video,
                                    locked: false,
                                    enabled: true,
                                    mix: None,
                                    extensions: None,
                                },
                            ),
                            (
                                "v2".into(),
                                Track {
                                    name: "Overlay B".into(),
                                    kind: TrackKind::Video,
                                    locked: false,
                                    enabled: true,
                                    mix: None,
                                    extensions: None,
                                },
                            ),
                            (
                                "a1".into(),
                                Track {
                                    name: "Voice".into(),
                                    kind: TrackKind::Audio,
                                    locked: false,
                                    enabled: true,
                                    mix: Some(TrackMix {
                                        gain_db: 0.0,
                                        pan: 0.0,
                                    }),
                                    extensions: None,
                                },
                            ),
                            (
                                "a2".into(),
                                Track {
                                    name: "Ambience".into(),
                                    kind: TrackKind::Audio,
                                    locked: false,
                                    enabled: true,
                                    mix: Some(TrackMix {
                                        gain_db: -4.0,
                                        pan: 0.0,
                                    }),
                                    extensions: None,
                                },
                            ),
                        ]),
                        clips: BTreeMap::new(),
                        markers: BTreeMap::new(),
                        transitions: BTreeMap::new(),
                        extensions: None,
                    },
                )]),
                styles: BTreeMap::new(),
                required_features: vec![],
                extensions: None,
            };
            ovp_domain::validate::validate_project(&proj)?;
            ovp_session::create_project_directory(&d)?;
            let project = eng.attach_workspace(d.clone(), Some(&proj))?;
            eng.with_ws(|ws| ws.host.flush_portable(ws.dir.join("project.json")))?;
            let inspect = eng.with_ws(|ws| ws.host.inspect(&ws.human, "main"))?;
            Ok(json!({ "projectDir": d.to_string_lossy(), "project": project, "inspect": inspect }))
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_agent_original_access(eng: *mut OvpEngine, enabled: bool) -> bool {
    if eng.is_null() {
        return false;
    }
    (*eng)
        .with_ws(|ws| {
            ws._agent_host.set_automatic_access(enabled);
            Ok(())
        })
        .is_ok()
}

/// Restrict the bridge to the viewed alternate without pausing its owner.
#[no_mangle]
pub unsafe extern "C" fn ovp_agent_watch_draft(eng: *mut OvpEngine, branch: *const c_char) -> bool {
    let (Some(engine), Some(branch)) = (eng.as_ref(), cstr_opt(branch)) else {
        return false;
    };
    if branch == "main" || !ovp_format::is_valid_id(&branch) {
        return false;
    }
    engine
        .with_ws(|ws| {
            ws._agent_host.set_original_access(false, Some(&branch));
            Ok(())
        })
        .is_ok()
}

#[no_mangle]
pub unsafe extern "C" fn ovp_snapshot_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let br = cstr_or(branch, "main");
        wrap_result(eng.with_ws(|ws| ws.host.snapshot(&ws.human, None, &br)))
    })
}

/// Return complete replacement clips for one adjacent, clip-only receipt.
/// A skipped revision, truncated path list, branch change or structural edit
/// requires the client to fetch a full snapshot.
#[no_mangle]
pub unsafe extern "C" fn ovp_clip_updates_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    previous_revision: i64,
    revision: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let br = cstr_or(branch, "main");
        wrap_result((&*eng).with_ws(|ws| {
            let Some(rc) = ws.host.history_list(&ws.human, &br, None, 1)?.pop() else {
                return Ok(Value::Null);
            };
            if rc.revision != revision
                || rc.previous_revision != previous_revision
                || rc.paths.is_empty()
                || rc.path_count != Some(rc.paths.len())
                || rc.branch_id.as_deref().unwrap_or("main") != br
            {
                return Ok(Value::Null);
            }
            let project = ws.host.snapshot(&ws.human, None, &br)?;
            if project.revision != revision {
                return Ok(Value::Null);
            }
            let sid = &project.main_sequence_id;
            let prefix = format!("/sequences/{sid}/clips/");
            let clips = &project.sequences[sid].clips;
            let mut changes = BTreeMap::new();
            for path in &rc.paths {
                let Some(id) = path
                    .strip_prefix(&prefix)
                    .and_then(|s| s.split('/').next())
                    .filter(|id| ovp_format::is_valid_id(id))
                else {
                    return Ok(Value::Null);
                };
                changes.insert(id, clips.get(id));
            }
            Ok(
                json!({"projectId":project.project_id, "sequenceId":sid, "revision":revision,
                      "transactionId":rc.transaction_id, "changes":changes}),
            )
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_clip_source_time_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    clip: *const c_char,
    revision: i64,
    local_frame: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let id = cstr_or(clip, "");
        wrap_result((*eng).with_ws(|ws| {
            let project = ws.host.preview_head(&ws.human, &cstr_or(branch, "main"))?;
            if project.revision != revision {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "refresh the selected clip",
                ));
            }
            let seq = &project.sequences[&project.main_sequence_id];
            let clip = seq
                .clips
                .get(&id)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "missing clip"))?;
            if !(0..clip.length).contains(&local_frame) {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "Move the playhead inside this clip",
                ));
            }
            Ok(ovp_domain::clip_handle(seq, clip, local_frame)?.to_wire_nonneg()?)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_collect_project_json(
    eng: *mut OvpEngine,
    out: *const c_char,
    history: bool,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let out = PathBuf::from(cstr_or(out, ""));
        wrap_result((*eng).with_ws(|ws| {
            ws.host
                .export_package(&ws.human, &ws.dir, &out, history, ovp_plan::ocio::collect)?;
            Ok(true)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_has_history_json(dir: *const c_char) -> *mut c_char {
    guard_json(|| {
        let dir = PathBuf::from(cstr_or(dir, ""));
        wrap_result(
            ovp_session::journal_path(&dir)
                .map(|db| dir.join("history.json").is_file() && !db.exists()),
        )
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_import_history_json(dir: *const c_char) -> *mut c_char {
    guard_json(|| {
        wrap_result(
            ovp_session::package::import_history(&PathBuf::from(cstr_or(dir, ""))).map(|_| true),
        )
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_save_project_json(eng: *mut OvpEngine) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        wrap_result((*eng).with_ws(|ws| ws.host.flush_portable(ws.dir.join("project.json"))))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_inspect_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let br = cstr_or(branch, "main");
        wrap_result(eng.with_ws(|ws| ws.host.editor_inspect(&ws.human, &br)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_history_list_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    limit: i32,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let br = cstr_or(branch, "main");
        wrap_result(eng.with_ws(|ws| {
            ws.host
                .history_list(&ws.human, &br, None, limit.clamp(1, 200) as usize)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_waveform_tiles_json(
    eng: *mut OvpEngine,
    asset_id: *const c_char,
    stream_id: *const c_char,
    bins: i32,
) -> *mut c_char {
    ovp_waveform_tiles_on_branch_json(eng, std::ptr::null(), asset_id, stream_id, bins)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_waveform_tiles_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    asset_id: *const c_char,
    stream_id: *const c_char,
    bins: i32,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let aid = cstr_or(asset_id, "");
        let sid = cstr_or(stream_id, "");
        let res = eng.with_ws(|ws| {
            let proj = ws
                .host
                .snapshot(&ws.human, None, &cstr_or(branch, "main"))?;
            let asset = proj
                .assets
                .get(&aid)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &aid))?;
            let (idx, duration) = match asset.streams.get(&sid) {
                Some(Stream::Audio {
                    index, duration, ..
                }) => (*index as i32, *duration),
                _ => {
                    return Err(OvpError::new(
                        ErrorCode::StreamType,
                        "expected audio stream",
                    ))
                }
            };
            let path = ovp_format::media_path::verified(&ws.dir, &asset.uri, &asset.sha256)?;
            ovp_media::waveform_file(&path, idx, duration, bins.clamp(16, 1024) as usize)
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_studio_request_json(
    eng: *mut OvpEngine,
    body: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let br = cstr_or(branch, "main");
        let res = (|| {
            let mut args: serde_json::Value = parse_dto(&cstr_or(body, ""))?;
            // A slip is calculated from the source position at pointer-down.
            // Keep the anchor outside the editor command schema.
            let gesture_revision = if args["action"] == "slip" {
                args.as_object_mut()
                    .and_then(|v| v.remove("gestureRevision"))
                    .map(|v| {
                        v.as_i64().ok_or_else(|| {
                            OvpError::new(ErrorCode::InvalidInput, "Invalid slip revision.")
                        })
                    })
                    .transpose()?
            } else {
                None
            };
            if args["action"] == "collaboration" {
                return (&*eng).with_ws(|ws| ws.host.collaboration_request(&ws.human, &br, &args));
            }
            if args["action"] == "previewRange" {
                return (&*eng).with_ws(|ws| {
                    let p = ws.host.preview_head(&ws.human, &br)?;
                    ws._agent_host
                        .playback
                        .request(p, &ws.dir, &br, &args, None)
                });
            }
            if args["action"] == "clipUsage" {
                return (&*eng).with_ws(|ws| {
                    ws.host
                        .clip_usage(&ws.human, &br, args["assetId"].as_str().unwrap_or_default())
                });
            }
            let (p, dir, copy) = (&*eng).with_ws(|ws| {
                let copy = args["copyRevision"]
                    .as_i64()
                    .map(|r| ws.host.snapshot(&ws.human, Some(r), &br))
                    .transpose()?;
                Ok((
                    ws.host.snapshot(&ws.human, gesture_revision, &br)?,
                    ws.dir.clone(),
                    copy,
                ))
            })?;
            ovp_plan::studio::request_with_clipboard(&p, &dir, &br, &args, copy.as_ref())
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_font_fingerprint(family: *const c_char) -> *mut c_char {
    std::panic::catch_unwind(|| to_cstring(ovp_plan::font_fingerprint(&cstr_or(family, ""))))
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn ovp_audio_summary_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    start_frame: i64,
    end_frame: i64,
    branch: *const c_char,
) -> *mut c_char {
    ovp_audio_summary_controlled_json(
        eng,
        seq_id,
        start_frame,
        end_frame,
        branch,
        None,
        std::ptr::null_mut(),
    )
}

#[no_mangle]
pub unsafe extern "C" fn ovp_audio_summary_controlled_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    start_frame: i64,
    end_frame: i64,
    branch: *const c_char,
    keep_running: Option<extern "C" fn(*mut std::ffi::c_void) -> bool>,
    context: *mut std::ffi::c_void,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let sid = cstr_or(seq_id, "main");
        let br = cstr_or(branch, "main");
        let res = (|| {
            let (proj, dir) =
                eng.with_ws(|ws| Ok((ws.host.snapshot(&ws.human, None, &br)?, ws.dir.clone())))?;
            // Audio analysis must not hold the video renderer during a full mix.
            let seq = proj
                .sequences
                .get(&sid)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &sid))?;
            let fps = Rational::from_wire_positive(seq.fps)?;
            ovp_media::analyze_sequence_controlled(
                &proj,
                &sid,
                frame_sample(start_frame, fps)?,
                frame_sample(end_frame, fps)?,
                &dir,
                || keep_running.is_none_or(|f| f(context)),
            )
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_commit_tx_json(
    eng: *mut OvpEngine,
    tx_json: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let raw = cstr_or(tx_json, "");
        let res = (|| {
            let mut tx: Transaction = parse_dto(&raw)?;
            ovp_domain::validate::prepare_inspector_tx(&mut tx);
            eng.with_ws(|ws| ws.host.commit_tx(&ws.human, &tx))
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_compile_edit_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    base_rev: i64,
    tx_id: *const c_char,
    intent_json: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let br = cstr_or(branch, "main");
        let tid = cstr_or(tx_id, "tx_compiled");
        let raw = cstr_or(intent_json, "");
        let res = (|| {
            let intent: EditorialIntent = parse_dto(&raw)?;
            eng.with_ws(|ws| {
                ws.host
                    .compile_edit(&ws.human, &br, base_rev, &tid, &intent)
            })
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_prepare_asset_placement_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    revision: i64,
    asset_id: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let br = cstr_or(branch, "main");
        let aid = cstr_or(asset_id, "");
        wrap_result((&*eng).with_ws(|ws| {
            ws.host
                .prepare_asset_placement(&ws.human, &br, revision, &aid)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_append_asset_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    revision: i64,
    asset_id: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let br = cstr_or(branch, "main");
        let aid = cstr_or(asset_id, "");
        wrap_result((&*eng).with_ws(|ws| ws.host.append_asset(&ws.human, &br, revision, &aid)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_history_step_json(
    eng: *mut OvpEngine,
    redo: bool,
    expected_rev: i64,
) -> *mut c_char {
    ovp_history_step_on_branch_json(eng, c"main".as_ptr(), redo, expected_rev)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_history_step_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    redo: bool,
    expected_rev: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        wrap_result((&*eng).with_ws(|ws| {
            ws.host
                .step_history(&ws.human, &cstr_or(branch, ""), redo, expected_rev)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_restore_revision_json(
    eng: *mut OvpEngine,
    target_rev: i64,
    expected_rev: i64,
) -> *mut c_char {
    ovp_restore_revision_on_branch_json(eng, c"main".as_ptr(), target_rev, expected_rev)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_restore_revision_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    target_rev: i64,
    expected_rev: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        wrap_result(eng.with_ws(|ws| {
            ws.host
                .restore_revision(&ws.human, &cstr_or(branch, ""), target_rev, expected_rev)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_portrait_alternate_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    revision: i64,
    follow: bool,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let source = cstr_or(branch, "main");
        let input = (&*eng).with_ws(|ws| Ok((ws.host.clone(), ws.human.clone(), ws.dir.clone())));
        wrap_result(input.and_then(|(host, human, dir)| {
            ovp_suite::portrait::create_alternate(&host, &human, &dir, &source, revision, follow)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_branch_create_json(
    eng: *mut OvpEngine,
    branch_id: *const c_char,
    from_branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let bid = cstr_or(branch_id, "");
        let from = cstr_or(from_branch, "main");
        wrap_result(eng.with_ws(|ws| ws.host.branch_create(&ws.human, &bid, &from, None)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_branch_compare_json(
    eng: *mut OvpEngine,
    branch_id: *const c_char,
    target_branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let bid = cstr_or(branch_id, "");
        let tgt = cstr_or(target_branch, "main");
        wrap_result(eng.with_ws(|ws| ws.host.editor_branch_compare(&ws.human, &bid, &tgt)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_proposal_stage_json(
    eng: *mut OvpEngine,
    actor: *const c_char,
    proposal_id: *const c_char,
    run_id: *const c_char,
    tx_json: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let act = cstr_or(actor, "assistant");
        let pid = cstr_or(proposal_id, "");
        let rid = cstr_or(run_id, "");
        let raw = cstr_or(tx_json, "");
        let res = (|| {
            let mut tx: Transaction = parse_dto(&raw)?;
            ovp_domain::validate::prepare_inspector_tx(&mut tx);
            eng.with_ws(|ws| {
                let mut agent = Grant::agent_default(&act, &tx.project_id, 60);
                agent.capabilities.insert(Capability::Stage);
                ws.host.stage_proposal(&agent, &pid, &rid, &tx)
            })
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_proposal_list_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let br = cstr_or(branch, "main");
        wrap_result(eng.with_ws(|ws| ws.host.list_proposals(&ws.human, &br)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_proposal_tx_json(
    eng: *mut OvpEngine,
    proposal_id: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let pid = cstr_or(proposal_id, "");
        let br = cstr_or(branch, "main");
        wrap_result(eng.with_ws(|ws| ws.host.get_proposal_transaction(&ws.human, &br, &pid)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_proposal_review_json(
    eng: *mut OvpEngine,
    proposal_id: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let pid = cstr_or(proposal_id, "");
        wrap_result(eng.with_ws(|ws| ws.host.review_proposal(&ws.human, &pid)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_proposal_preview_cut_json(
    eng: *mut OvpEngine,
    proposal_id: *const c_char,
    expected_rev: i64,
    review_digest: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        let Some(engine) = eng.as_ref() else {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        };
        wrap_result(engine.with_ws(|ws| {
            ws.host.preview_proposal_cut(
                &ws.human,
                &cstr_or(proposal_id, ""),
                expected_rev,
                &cstr_or(review_digest, ""),
            )
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_proposal_decide_json(
    eng: *mut OvpEngine,
    proposal_id: *const c_char,
    expected_rev: i64,
    review_digest: *const c_char,
    decision: *const c_char,
    reason: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let pid = cstr_or(proposal_id, "");
        let dig = cstr_or(review_digest, "");
        let dec = cstr_or(decision, "");
        let rsn = cstr_or(reason, "");
        wrap_result(eng.with_ws(|ws| {
            ws.host
                .decide_proposal(&ws.human, &pid, expected_rev, &dig, &dec, &rsn)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_run_revert_json(
    eng: *mut OvpEngine,
    run_id: *const c_char,
    expected_rev: i64,
    apply: bool,
) -> *mut c_char {
    ovp_run_revert_on_branch_json(eng, c"main".as_ptr(), run_id, expected_rev, apply)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_run_revert_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    run_id: *const c_char,
    expected_rev: i64,
    apply: bool,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let rid = cstr_or(run_id, "");
        wrap_result(eng.with_ws(|ws| {
            ws.host.revert_run(
                &ws.human,
                &cstr_or(branch, ""),
                &rid,
                expected_rev,
                apply,
                None,
            )
        }))
    })
}

/// Start discovery for the native editor. Tools and tests do not opt in.
///
/// # Safety
/// A non-null `eng` must point to a live engine for the duration of this call.
/// Call from the app's main thread. Free the result with `ovp_string_free`.
#[cfg(target_os = "macos")]
#[no_mangle]
pub unsafe extern "C" fn ovp_mcp_start_json(eng: *mut OvpEngine) -> *mut c_char {
    ovp_mcp_focus_json(eng, std::ptr::null_mut())
}

/// Called serially on the app's main thread after parking the outgoing tab.
/// Each tab owns a session, but only the focused one owns the discovery socket.
///
/// # Safety
/// Each non-null pointer must refer to a live engine for the duration of this
/// call. Pass a null `previous` for the first tab. Free the result with
/// `ovp_string_free`.
#[cfg(target_os = "macos")]
#[no_mangle]
pub unsafe extern "C" fn ovp_mcp_focus_json(
    eng: *mut OvpEngine,
    previous: *mut OvpEngine,
) -> *mut c_char {
    guard_json(|| {
        let Some(engine) = eng.as_ref() else {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        };
        let transferred = previous.as_ref().and_then(|old| {
            *old.audio_clock.lock().unwrap() = None;
            *old.renderer_guard() = None;
            old.bridge.lock().unwrap().take()
        });
        let workspace = engine.workspace.lock().unwrap();
        let mut slot = engine.bridge.lock().unwrap();
        let listener = match transferred.or_else(|| slot.take()) {
            Some(bridge) => Ok(bridge),
            None => ovp_mcp::studio::Bridge::start().map(Arc::new),
        };
        wrap_result(listener.map(|bridge| {
            if let Some(ws) = workspace.as_ref() {
                bridge.select(&ws._agent_host);
            } else {
                bridge.clear();
            }
            *slot = Some(bridge);
            true
        }))
    })
}

#[cfg(target_os = "macos")]
#[no_mangle]
pub unsafe extern "C" fn ovp_mcp_requests_json(eng: *mut OvpEngine) -> *mut c_char {
    guard_json(|| {
        let Some(engine) = eng.as_ref() else {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        };
        let bridge = engine.bridge.lock().unwrap();
        wrap_result(Ok(bridge
            .as_ref()
            .map(|b| b.requests())
            .unwrap_or_default()))
    })
}

#[cfg(target_os = "macos")]
#[no_mangle]
pub unsafe extern "C" fn ovp_mcp_inbox_json(eng: *mut OvpEngine) -> *mut c_char {
    guard_json(|| {
        let Some(engine) = eng.as_ref() else {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        };
        let bridge = engine.bridge.lock().unwrap();
        wrap_result(Ok(bridge
            .as_ref()
            .map(|b| b.inbox())
            .unwrap_or_else(|| json!({"requests":[]}))))
    })
}

#[cfg(target_os = "macos")]
#[no_mangle]
pub unsafe extern "C" fn ovp_mcp_allow_json(
    eng: *mut OvpEngine,
    request_id: *const c_char,
    minutes: i64,
    mode: *const c_char,
    media_folder: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        let bridge = eng
            .as_ref()
            .and_then(|engine| engine.bridge.lock().unwrap().clone());
        wrap_result(
            bridge
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "Studio connection unavailable"))
                .and_then(|b| {
                    b.allow(
                        &cstr_or(request_id, ""),
                        minutes,
                        &cstr_or(mode, ""),
                        Some(&cstr_or(media_folder, "")),
                    )
                }),
        )
    })
}

#[cfg(target_os = "macos")]
#[no_mangle]
pub unsafe extern "C" fn ovp_mcp_decide_json(
    eng: *mut OvpEngine,
    request_id: *const c_char,
    allow: bool,
    minutes: i64,
) -> *mut c_char {
    guard_json(|| {
        let Some(engine) = eng.as_ref() else {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        };
        // A human-approved import can take minutes. Polling and project changes
        // must not wait on file I/O while holding the engine's bridge lock.
        let bridge = engine.bridge.lock().unwrap().clone();
        wrap_result(
            bridge
                .as_ref()
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "Studio connection unavailable"))
                .and_then(|b| b.decide(&cstr_or(request_id, ""), allow, minutes)),
        )
    })
}

#[cfg(target_os = "macos")]
#[no_mangle]
pub unsafe extern "C" fn ovp_mcp_configure_json(
    client: *const c_char,
    install: bool,
) -> *mut c_char {
    guard_json(|| wrap_result(ovp_mcp::install::configure(&cstr_or(client, ""), install)))
}

#[no_mangle]
pub unsafe extern "C" fn ovp_pairing_list_json(eng: *mut OvpEngine) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        wrap_result(eng.with_ws(|ws| ws.host.pairing_list()))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_pairing_create_json(
    eng: *mut OvpEngine,
    actor: *const c_char,
    ttl_minutes: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let act = cstr_or(actor, "assistant");
        wrap_result(eng.with_ws(|ws| {
            let snap = ws.host.snapshot(&ws.human, None, "main")?;
            let grant = Grant::agent_default(&act, &snap.project_id, ttl_minutes.clamp(5, 1440));
            ws.host.begin_pairing(grant)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_pairing_revoke_json(
    eng: *mut OvpEngine,
    token: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let tok = cstr_or(token, "");
        wrap_result(eng.with_ws(|ws| ws.host.unpair_id(&tok)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_relink_clip_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    seq: *const c_char,
    clip: *const c_char,
    file: *const c_char,
    revision: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let br = cstr_or(branch, "main");
        let sid = cstr_or(seq, "main");
        let cid = cstr_or(clip, "");
        let path = cstr_or(file, "");
        wrap_result((&*eng).with_ws(|ws| {
            let p = ws.host.snapshot(&ws.human, None, &br)?;
            if p.revision != revision {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "Refresh before relinking",
                ));
            }
            let tx = ovp_io::relink_transaction(&p, &br, &sid, &cid, &ws.dir, Path::new(&path))?;
            ws.host.commit_tx(&ws.human, &tx)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_import_progress(eng: *mut OvpEngine) -> i32 {
    eng.as_ref().map_or(-1, |e| {
        e.import_progress.load(std::sync::atomic::Ordering::Relaxed)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_history_storage_json(
    eng: *mut OvpEngine,
    archive: bool,
) -> *mut c_char {
    guard_json(|| {
        let Some(eng) = eng.as_ref() else {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        };
        wrap_result(eng.with_ws(|ws| ws.host.choose_storage(&ws.human, archive)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_recover_folder_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    folder: *const c_char,
    revision: i64,
) -> *mut c_char {
    guard_json(|| {
        let Some(eng) = eng.as_ref() else {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        };
        let br = cstr_or(branch, "main");
        let path = cstr_or(folder, "");
        wrap_result(eng.with_ws(|ws| {
            let head = ws.host.preview_head(&ws.human, &br)?;
            if head.revision != revision || path.is_empty() {
                return Err(OvpError::new(
                    ErrorCode::RevisionConflict,
                    "Refresh before relinking",
                ));
            }
            let tx = ovp_io::recover_folder(&head, &br, &ws.dir, Path::new(&path))?;
            ws.host.commit_tx(&ws.human, &tx)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_media_import_json(
    eng: *mut OvpEngine,
    media_path: *const c_char,
    asset_id: *const c_char,
    copy_into_project: bool,
) -> *mut c_char {
    ovp_media_import_on_branch_json(
        eng,
        std::ptr::null(),
        media_path,
        asset_id,
        copy_into_project,
    )
}

#[no_mangle]
pub unsafe extern "C" fn ovp_media_import_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    media_path: *const c_char,
    asset_id: *const c_char,
    copy_into_project: bool,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        eng.import_progress
            .store(-1, std::sync::atomic::Ordering::Relaxed);
        let mp = cstr_or(media_path, "");
        let aid = cstr_or(asset_id, "");
        let res = eng.with_ws(|ws| {
            ovp_suite::media_import::import_media_on_branch(
                &ws.host,
                &ws.human,
                &cstr_or(branch, "main"),
                &ws.dir,
                Path::new(&mp),
                &aid,
                copy_into_project,
                |value| {
                    eng.import_progress
                        .store(value, std::sync::atomic::Ordering::Relaxed)
                },
            )
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_export_preflight_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let sid = cstr_or(seq_id, "main");
        let br = cstr_or(branch, "main");
        wrap_result(eng.with_ws(|ws| {
            let snap = ws.host.snapshot(&ws.human, None, &br)?;
            preflight_export(&snap, &sid, &ws.dir)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_export_progress(eng: *mut OvpEngine, cancel: bool) -> i32 {
    let Some(engine) = eng.as_ref() else {
        return -1;
    };
    use std::sync::atomic::Ordering::SeqCst;
    if cancel {
        let _ = engine
            .export_progress
            .fetch_update(SeqCst, SeqCst, |n| (n >= 0).then_some(-2));
    }
    engine.export_progress.load(SeqCst)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_render_export_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    preset: *const c_char,
    out_path: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    ovp_render_range_json(eng, seq_id, preset, out_path, branch, -1, -1, -1)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_render_range_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    preset: *const c_char,
    out_path: *const c_char,
    branch: *const c_char,
    revision: i64,
    start: i64,
    end: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        if let Err(e) = eng.with_ws(|ws| ws.host.flush_pending()) {
            return wrap_result::<()>(Err(e));
        }
        let sid = cstr_or(seq_id, "main");
        let p_str = cstr_or(preset, "master-sdr");
        let out = cstr_or(out_path, "");
        let br = cstr_or(branch, "main");
        let res = (|| {
            let ep = match p_str.as_str() {
                "lossless-png-mov" => ExportPreset::LosslessPngMov,
                "prores-mezzanine" => ExportPreset::ProresMezzanine,
                "master-hdr-pq10" => ExportPreset::MasterHdrPq10,
                "master-hdr-hlg10" => ExportPreset::MasterHdrHlg10,
                "master-sdr" => ExportPreset::MasterSdr,
                "review-720" => ExportPreset::Review720,
                "share-1080" => ExportPreset::Share1080,
                _ => {
                    return Err(OvpError::new(
                        ErrorCode::InvalidInput,
                        "Unknown export preset",
                    ))
                }
            };
            let (proj, dir, host) = eng.with_ws(|ws| {
                Ok((
                    ws.host
                        .snapshot(&ws.human, (revision >= 0).then_some(revision), &br)?,
                    ws.dir.clone(),
                    ws.host.clone(),
                ))
            })?;
            use std::sync::atomic::Ordering::SeqCst;
            eng.export_progress
                .compare_exchange(-1, 0, SeqCst, SeqCst)
                .map_err(|_| {
                    OvpError::new(ErrorCode::InvalidInput, "An export is already running")
                })?;
            let _reset = ExportReset(&eng.export_progress);
            SceneRenderer::new(true).and_then(|mut renderer| {
                renderer.export_range(
                    &proj,
                    &sid,
                    &dir,
                    Path::new(&out),
                    ep,
                    ((start, end) != (-1, -1)).then_some((start, end)),
                    |done, total| {
                        if done == total {
                            host.protect_retained_inputs(&dir, Path::new(&out))?;
                        }
                        let percent = if total == 0 {
                            0
                        } else {
                            (100 * done / total) as i32
                        };
                        eng.export_progress
                            .fetch_update(SeqCst, SeqCst, |n| (n >= 0).then_some(percent))
                            .map(|_| ())
                            .map_err(|_| OvpError::new(ErrorCode::Cancelled, "Export cancelled"))
                    },
                )
            })
        })();
        wrap_result(res)
    })
}

fn apply_live_override(proj: &mut Project, seq_id: &str, override_json: &str) {
    let Ok(v) = serde_json::from_str::<Value>(override_json) else {
        return;
    };
    let Some(clip_id) = v.get("clipId").and_then(Value::as_str) else {
        return;
    };
    let Some(effect_type) = v.get("effectType").and_then(Value::as_str) else {
        return;
    };
    let Some(params_obj) = v.get("params").and_then(Value::as_object) else {
        return;
    };
    let Some(seq) = proj.sequences.get_mut(seq_id) else {
        return;
    };
    let Some(clip) = seq.clips.get_mut(clip_id) else {
        return;
    };

    let existing_id = v
        .get("effectId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && clip.effects.contains_key(*s))
        .map(|s| s.to_string())
        .or_else(|| {
            clip.effect_order
                .iter()
                .find(|eid| {
                    clip.effects
                        .get(*eid)
                        .map(|fx| fx.effect_type == effect_type)
                        .unwrap_or(false)
                })
                .cloned()
        });

    if let Some(eid) = existing_id {
        if let Some(fx) = clip.effects.get_mut(&eid) {
            fx.enabled = true;
            for (k, val) in params_obj {
                fx.params.insert(k.clone(), val.clone());
            }
        }
    } else {
        let mut params = BTreeMap::new();
        for (k, val) in params_obj {
            params.insert(k.clone(), val.clone());
        }
        let eid = "__live_preview".to_string();
        clip.effects.insert(
            eid.clone(),
            ovp_format::Effect {
                effect_type: effect_type.to_string(),
                version: "1.0.0".to_string(),
                enabled: true,
                params,
                package_hash: None,
            },
        );
        clip.effect_order.push(eid);
    }
}

#[no_mangle]
pub unsafe extern "C" fn ovp_present_metal_frame_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    frame: i64,
    branch: *const c_char,
    compare_proposal_id: *const c_char,
    wipe_fraction: f32,
    ca_metal_layer: *mut c_void,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        ovp_present_metal_frame_preview_json(
            eng,
            seq_id,
            frame,
            branch,
            compare_proposal_id,
            wipe_fraction,
            std::ptr::null(),
            ca_metal_layer,
        )
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_present_metal_frame_preview_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    frame: i64,
    branch: *const c_char,
    compare_proposal_id: *const c_char,
    wipe_fraction: f32,
    live_override_json: *const c_char,
    ca_metal_layer: *mut c_void,
) -> *mut c_char {
    ovp_present_metal_viewer_json(
        eng,
        seq_id,
        frame,
        branch,
        compare_proposal_id,
        wipe_fraction,
        live_override_json,
        false,
        ca_metal_layer,
    )
}

// Older callers request individual frames. Only a running viewer opts in
// to the reduced-size monitor cache, including during reverse playback.
#[no_mangle]
pub unsafe extern "C" fn ovp_present_metal_viewer_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    frame: i64,
    branch: *const c_char,
    compare_proposal_id: *const c_char,
    wipe_fraction: f32,
    live_override_json: *const c_char,
    playing: bool,
    ca_metal_layer: *mut c_void,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let sid = cstr_or(seq_id, "main");
        let br = cstr_or(branch, "main");
        let cmp_pid = cstr_opt(compare_proposal_id).filter(|s| !s.is_empty());
        let live_ovr = cstr_opt(live_override_json).filter(|s| !s.is_empty());

        let res = (|| -> OvpResult<Value> {
            let (mut proj, dir, after_proj, playback) = eng.with_ws(|ws| {
                let snap = ws.host.preview_head(&ws.human, &br)?;
                let after = cmp_pid
                    .as_deref()
                    .map(|id| ws.host.preview_comparison(&ws.human, &br, id, &snap))
                    .transpose()?;
                Ok((snap, ws.dir.clone(), after, ws._agent_host.playback.clone()))
            })?;

            if let Some(ref ovr) = live_ovr {
                apply_live_override(Arc::make_mut(&mut proj), &sid, ovr);
            }

            let mut r_guard = eng.renderer_guard();
            let renderer = OvpEngine::ensure_renderer(&mut r_guard)?;

            renderer.prepare_timeline(&proj);
            let mut used_preview = false;
            let warnings = if let Some(ref after) = after_proj {
                renderer.present_compare_to_metal_layer(
                    &proj,
                    after,
                    &sid,
                    frame,
                    wipe_fraction,
                    &dir,
                    ca_metal_layer,
                )?
            } else if let Some(cached) = (playing && live_ovr.is_none())
                .then(|| playback.lookup(&proj, &dir, &br, &sid, frame))
                .flatten()
            {
                renderer.present_preview(&proj, &cached, ca_metal_layer)?;
                used_preview = true;
                cached.warnings
            } else {
                renderer.present_frame_to_metal_layer(&proj, &sid, frame, &dir, ca_metal_layer)?
            };
            let stats = renderer.gpu_stats();
            let seq = &proj.sequences[&sid];
            Ok(json!({
                "frame": frame,
                "revision": proj.revision,
                "width": seq.width,
                "height": seq.height,
                "gpuDevice": stats.device_name,
                "gpuMs": stats.last_gpu_ms,
                "zeroCopyFrames": stats.zero_copy_cv_frames,
                "comparing": after_proj.is_some(),
                "usedPreview": used_preview,
                "warnings": warnings
            }))
        })();
        wrap_result(res)
    })
}

fn thumbnail_png(dec: &VideoDecoder, rgba: Vec<u8>, width: u32, height: u32) -> OvpResult<String> {
    let thumb = ovp_plan::fit_rgba_to_canvas(
        rgba,
        dec.width() as usize,
        dec.height() as usize,
        width as usize,
        height as usize,
    )?;
    let mut bytes = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut bytes, width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .and_then(|mut writer| writer.write_image_data(&thumb))
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    }
    Ok(encode_base64(&bytes))
}

#[no_mangle]
pub unsafe extern "C" fn ovp_render_thumbnail_base64_json(
    eng: *mut OvpEngine,
    asset_id: *const c_char,
    stream_id: *const c_char,
) -> *mut c_char {
    ovp_render_thumbnail_base64_on_branch_json(eng, std::ptr::null(), asset_id, stream_id)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_render_thumbnail_base64_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    asset_id: *const c_char,
    stream_id: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let aid = cstr_or(asset_id, "");
        let sid = cstr_or(stream_id, "");
        let res = eng.with_ws(|ws| {
            let proj = ws
                .host
                .snapshot(&ws.human, None, &cstr_or(branch, "main"))?;
            let asset = proj
                .assets
                .get(&aid)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &aid))?;
            let idx = match asset.streams.get(&sid) {
                Some(Stream::Video { index, .. }) => *index as i32,
                Some(Stream::Still { .. }) => 0,
                _ => {
                    return Err(OvpError::new(
                        ErrorCode::StreamType,
                        "expected a video or still image",
                    ))
                }
            };
            let path = ovp_format::media_path::verified(&ws.dir, &asset.uri, &asset.sha256)?;
            let mut dec = VideoDecoder::open(&path, idx, false)?;
            let (rgba, _) = dec.decode_rgba_at_pts(dec.start_pts())?;
            let png = thumbnail_png(&dec, rgba, 160, 90)?;
            Ok(json!({ "width": 160, "height": 90, "pngBase64": png }))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_render_filmstrip_json(
    eng: *mut OvpEngine,
    asset_id: *const c_char,
    stream_id: *const c_char,
    count: i32,
) -> *mut c_char {
    ovp_render_filmstrip_on_branch_json(eng, std::ptr::null(), asset_id, stream_id, count)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_render_filmstrip_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    asset_id: *const c_char,
    stream_id: *const c_char,
    count: i32,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let aid = cstr_or(asset_id, "");
        let sid = cstr_or(stream_id, "");
        let n = count.clamp(1, 16) as usize;
        let res = eng.with_ws(|ws| {
            let proj = ws
                .host
                .snapshot(&ws.human, None, &cstr_or(branch, "main"))?;
            let asset = proj
                .assets
                .get(&aid)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &aid))?;
            let (idx, duration, n) = match asset.streams.get(&sid) {
                Some(Stream::Video {
                    index, duration, ..
                }) => (*index as i32, Rational::from_wire_positive(*duration)?, n),
                Some(Stream::Still { .. }) => (0, Rational::ZERO, 1),
                _ => {
                    return Err(OvpError::new(
                        ErrorCode::StreamType,
                        "expected a video or still image",
                    ))
                }
            };
            let path = ovp_format::media_path::verified(&ws.dir, &asset.uri, &asset.sha256)?;
            let mut dec = VideoDecoder::open(&path, idx, false)?;
            let mut frames = Vec::with_capacity(n);
            for i in 0..n {
                let at = duration.checked_mul(Rational::new(i as i128, n as i128)?)?;
                let (rgba, _) = dec.decode_rgba_at_seconds(at)?;
                frames.push(thumbnail_png(&dec, rgba, 96, 54)?);
            }
            Ok(json!({ "width": 96, "height": 54, "frames": frames }))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_transport_set_json(
    eng: *mut OvpEngine,
    playing: bool,
    frame: i64,
    seq_id: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let sid = cstr_or(seq_id, "main");
        let br = cstr_or(branch, "main");
        let res = (|| -> OvpResult<Value> {
            if !playing {
                eng.audio_clock.lock().unwrap().take();
                return Ok(
                    json!({"playing":false,"frame":frame,"positionSamples":0,"hardwareActive":false}),
                );
            }
            let (proj, dir) =
                eng.with_ws(|ws| Ok((ws.host.snapshot(&ws.human, None, &br)?, ws.dir.clone())))?;
            let seq = proj
                .sequences
                .get(&sid)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &sid))?;
            let fps = Rational::from_wire_positive(seq.fps)?;
            let start_sample = frame_sample(frame, fps)?;

            let mut clk_g = eng.audio_clock.lock().unwrap();
            *clk_g = None;
            if playing {
                *clk_g = Some(ovp_media::SequencePlayback::start(
                    proj,
                    sid,
                    start_sample,
                    dir,
                )?);
            }
            if let Some(ref clk) = *clk_g {
                return Ok(json!({
                    "playing": clk.is_playing(),
                    "positionSamples": clk.position_samples(),
                    "frame": frame,
                    "hardwareActive": clk.hardware_active()
                }));
            }
            Ok(
                json!({ "playing": playing, "positionSamples": start_sample, "frame": frame, "hardwareActive": false }),
            )
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_transport_poll_json(
    eng: *mut OvpEngine,
    _seq_id: *const c_char,
    _branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let res = (|| -> OvpResult<Value> {
            let clk_g = eng.audio_clock.lock().unwrap();
            let (playing, pos_samples, underruns, fps_wire) = match *clk_g {
                Some(ref c) => (c.is_playing(), c.position_samples(), c.underruns(), c.fps),
                None => (false, 0, 0, WireRational { n: 1, d: 1 }),
            };
            let frame = ((pos_samples as f64 * (fps_wire.n as f64))
                / (AUDIO_RATE as f64 * (fps_wire.d as f64)))
                .floor() as i64;

            // Compute live 30 ms stereo peak/RMS dBFS meters from active audio mix at pos_samples
            let (mut peak_l, mut peak_r, mut rms_l, mut rms_r) =
                (-96.0f32, -96.0f32, -96.0f32, -96.0f32);
            let mut clipped = false;
            if playing {
                if let Some((begin, buffer)) =
                    clk_g.as_ref().and_then(|c| c.meter_buffer(pos_samples))
                {
                    let rel = (pos_samples - begin) as usize;
                    let win = 1440usize; // 30 ms @ 48 kHz
                    if rel < buffer.len() {
                        let hi = (rel + win).min(buffer.len());
                        let n = (hi - rel).max(1) as f64;
                        let (mut pl, mut pr, mut sl, mut sr) = (0.0f32, 0.0f32, 0.0f64, 0.0f64);
                        for i in rel..hi {
                            let l = buffer.left[i].abs();
                            let r = buffer.right[i].abs();
                            if l > pl {
                                pl = l;
                            }
                            if r > pr {
                                pr = r;
                            }
                            sl += (l as f64) * (l as f64);
                            sr += (r as f64) * (r as f64);
                        }
                        clipped = pl >= 0.999 || pr >= 0.999;
                        let to_db = |v: f32| if v > 1e-5 { 20.0 * v.log10() } else { -96.0 };
                        peak_l = to_db(pl);
                        peak_r = to_db(pr);
                        rms_l = to_db((sl / n).sqrt() as f32);
                        rms_r = to_db((sr / n).sqrt() as f32);
                    }
                }
            }
            Ok(json!({
                "playing": playing,
                "positionSamples": pos_samples,
                "frame": frame.max(0),
                "underruns": underruns,
                "peakL": peak_l,
                "peakR": peak_r,
                "rmsL": rms_l,
                "rmsR": rms_r,
                "clipped": clipped
            }))
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_poll_external_changes_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let br = cstr_or(branch, "main");
        let res = eng.with_ws(|ws| {
            let insp = ws.host.inspect(&ws.human, &br)?;
            let props = ws.host.list_proposals(&ws.human, "main")?;
            let pending_ids: Vec<String> = props
                .iter()
                .filter(|p| p.status == ovp_format::ProposalStatus::Pending)
                .map(|p| p.proposal_id.clone())
                .collect();
            let accepted_count = props
                .iter()
                .filter(|p| p.status == ovp_format::ProposalStatus::Accepted)
                .count();
            let rejected_count = props
                .iter()
                .filter(|p| p.status == ovp_format::ProposalStatus::Rejected)
                .count();
            Ok(json!({
                "revision": insp.revision,
                "external": ws.host.external_review(&ws.human)?,
                "branchCount": insp.branches.len(),
                "proposalCount": props.len(),
                "pendingIds": pending_ids,
                "acceptedCount": accepted_count,
                "rejectedCount": rejected_count
            }))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_resolve_external_json(
    eng: *mut OvpEngine,
    action: *const c_char,
    digest: *const c_char,
    revision: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        wrap_result((&*eng).with_ws(|ws| {
            ws.host.resolve_external(
                &ws.human,
                &cstr_or(digest, ""),
                revision,
                &cstr_or(action, ""),
            )
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_print_output_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    revision: i64,
    output: *const c_char,
    kind: *const c_char,
    id: *const c_char,
    at: i64,
) -> *mut c_char {
    guard_json(|| {
        let Some(eng) = eng.as_ref() else {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        };
        wrap_result((|| -> OvpResult<Value> {
            let br = cstr_or(branch, "main");
            let file = PathBuf::from(cstr_or(output, ""));
            let (p, dir, host) = eng.with_ws(|ws| {
                Ok((
                    ws.host.snapshot(&ws.human, Some(revision), &br)?,
                    ws.dir.clone(),
                    ws.host.clone(),
                ))
            })?;
            use std::sync::atomic::Ordering::SeqCst;
            eng.export_progress
                .compare_exchange(-1, 0, SeqCst, SeqCst)
                .map_err(|_| {
                    OvpError::new(ErrorCode::InvalidInput, "An export is already running")
                })?;
            let _reset = ExportReset(&eng.export_progress);
            ovp_plan::print_output(
                &p,
                &dir,
                &file,
                &cstr_or(kind, ""),
                &cstr_or(id, ""),
                at,
                || {
                    if eng.export_progress.load(SeqCst) < 0 {
                        return Err(OvpError::new(ErrorCode::Cancelled, "Export cancelled"));
                    }
                    host.protect_retained_inputs(&dir, &file)
                },
            )
        })())
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_bounce_audio_wav_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    start_frame: i64,
    end_frame: i64,
    out_wav_path: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        if let Err(e) = eng.with_ws(|ws| ws.host.flush_pending()) {
            return wrap_result::<()>(Err(e));
        }
        let sid = cstr_or(seq_id, "main");
        let br = cstr_or(branch, "main");
        let out = cstr_or(out_wav_path, "");
        let res = (|| -> OvpResult<Value> {
            let (proj, dir, host) = eng.with_ws(|ws| {
                Ok((
                    ws.host.snapshot(&ws.human, None, &br)?,
                    ws.dir.clone(),
                    ws.host.clone(),
                ))
            })?;
            let seq = proj
                .sequences
                .get(&sid)
                .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &sid))?;
            let fps = Rational::from_wire_positive(seq.fps)?;
            let s0 = frame_sample(start_frame.max(0), fps)?;
            let s1 = frame_sample(end_frame.max(start_frame + 1), fps)?;
            let peak = ovp_media::bounce_guarded(
                &proj,
                &sid,
                s0,
                s1,
                &dir,
                Path::new(&out),
                || Ok(()),
                || host.protect_retained_inputs(&dir, Path::new(&out)),
            )?;
            Ok(json!({
                "wavPath": out,
                "startSample": s0,
                "endSample": s1,
                "sampleRate": AUDIO_RATE,
                "peakLinear": peak
            }))
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_compute_scopes_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    frame: i64,
    branch: *const c_char,
    live_override_json: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let sid = cstr_or(seq_id, "main");
        let br = cstr_or(branch, "main");
        let live_ovr = cstr_opt(live_override_json).filter(|s| !s.is_empty());
        let res = (|| -> OvpResult<Value> {
            let (mut proj, dir) =
                eng.with_ws(|ws| Ok((ws.host.snapshot(&ws.human, None, &br)?, ws.dir.clone())))?;
            if let Some(ref ovr) = live_ovr {
                apply_live_override(&mut proj, &sid, ovr);
            }
            let mut r_g = eng.renderer_guard();
            let renderer = OvpEngine::ensure_renderer(&mut r_g)?;
            let scopes = renderer.compute_frame_scopes(&proj, &sid, frame, &dir)?;
            Ok(json!({
                "waveWidth": scopes.wave_width,
                "waveHeight": scopes.wave_height,
                "paradeWidth": scopes.parade_width,
                "paradeHeight": scopes.parade_height,
                "vectorSize": scopes.vector_size,
                "lumaWaveBase64": encode_base64(&scopes.luma_wave),
                "rgbParadeBase64": encode_base64(&scopes.rgb_parade),
                "vectorscopeBase64": encode_base64(&scopes.vectorscope)
            }))
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_set_proxy_mode_json(
    eng: *mut OvpEngine,
    enabled: bool,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let res = (|| -> OvpResult<Value> {
            let mut r_g = eng.renderer_guard();
            let renderer = OvpEngine::ensure_renderer(&mut r_g)?;
            renderer.set_use_proxies(enabled);
            Ok(json!({ "useProxies": renderer.use_proxies() }))
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_generate_proxy_json(
    eng: *mut OvpEngine,
    asset_id: *const c_char,
) -> *mut c_char {
    ovp_generate_proxy_on_branch_json(eng, std::ptr::null(), asset_id)
}

#[no_mangle]
pub unsafe extern "C" fn ovp_generate_proxy_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
    asset_id: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let aid = cstr_or(asset_id, "");
        let res = (|| -> OvpResult<Value> {
            let (host, human, dir) =
                eng.with_ws(|ws| Ok((ws.host.clone(), ws.human.clone(), ws.dir.clone())))?;
            let info = ovp_suite::media_import::generate_asset_proxy(
                &host,
                &human,
                &dir,
                &cstr_or(branch, "main"),
                None,
                &aid,
            )?;
            Ok(serde_json::to_value(info).unwrap())
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_proxy_status_json(eng: *mut OvpEngine) -> *mut c_char {
    ovp_proxy_status_on_branch_json(eng, std::ptr::null())
}

#[no_mangle]
pub unsafe extern "C" fn ovp_proxy_status_on_branch_json(
    eng: *mut OvpEngine,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let res = eng.with_ws(|ws| {
            let proj = ws
                .host
                .snapshot(&ws.human, None, &cstr_or(branch, "main"))?;
            let mut map = BTreeMap::new();
            for (aid, asset) in &proj.assets {
                let has_video = asset
                    .streams
                    .values()
                    .any(|s| matches!(s, Stream::Video { .. }));
                if has_video {
                    map.insert(
                        aid.clone(),
                        proxy_path_for(&ws.dir, &asset.sha256).is_file(),
                    );
                }
            }
            let use_proxies = eng
                .renderer
                .lock()
                .unwrap()
                .as_ref()
                .map(|r| r.use_proxies())
                .unwrap_or(false);
            Ok(json!({ "useProxies": use_proxies, "ready": map }))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_branch_stage_merge_json(
    eng: *mut OvpEngine,
    branch_id: *const c_char,
    target_branch: *const c_char,
    proposal_id: *const c_char,
    run_id: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let bid = cstr_or(branch_id, "");
        let tgt = cstr_or(target_branch, "main");
        let pid = cstr_or(proposal_id, "p_branch_merge");
        let rid = cstr_or(run_id, "run_branch_merge");
        wrap_result(eng.with_ws(|ws| {
            ws.host
                .branch_stage_merge(&ws.human, &bid, &tgt, BranchMergeMode::Squash, &pid, &rid)
        }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_branch_set_status_json(
    eng: *mut OvpEngine,
    branch_id: *const c_char,
    status: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let bid = cstr_or(branch_id, "");
        let st = cstr_or(status, "merged");
        wrap_result(eng.with_ws(|ws| ws.host.branch_set_status(&ws.human, &bid, &st)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_handoff_export_audacity_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    clip_id: *const c_char,
    request_id: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        if let Err(e) = eng.with_ws(|ws| ws.host.flush_pending()) {
            return wrap_result::<()>(Err(e));
        }
        let sid = cstr_or(seq_id, "main");
        let cid = cstr_or(clip_id, "");
        let rid = cstr_or(request_id, "aud_req_1");
        let br = cstr_or(branch, "main");
        let res = (|| {
            let (proj, dir) =
                eng.with_ws(|ws| Ok((ws.host.snapshot(&ws.human, None, &br)?, ws.dir.clone())))?;
            let mut r_g = eng.renderer_guard();
            let renderer = OvpEngine::ensure_renderer(&mut r_g)?;
            export_audacity_stem_handoff(&proj, &dir, renderer, &br, &sid, &cid, &rid, 24000, 24000)
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_handoff_export_neuralchroma_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    clip_id: *const c_char,
    frame: i64,
    request_id: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        if let Err(e) = eng.with_ws(|ws| ws.host.flush_pending()) {
            return wrap_result::<()>(Err(e));
        }
        let sid = cstr_or(seq_id, "main");
        let cid = cstr_or(clip_id, "");
        let rid = cstr_or(request_id, "nc_req_1");
        let br = cstr_or(branch, "main");
        let res = (|| {
            let (proj, dir) =
                eng.with_ws(|ws| Ok((ws.host.snapshot(&ws.human, None, &br)?, ws.dir.clone())))?;
            let mut r_g = eng.renderer_guard();
            let renderer = OvpEngine::ensure_renderer(&mut r_g)?;
            export_neuralchroma_plate_handoff(&proj, &dir, renderer, &br, &sid, &cid, frame, &rid)
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_handoff_import_return_json(
    eng: *mut OvpEngine,
    manifest_path: *const c_char,
    returned_media_path: *const c_char,
    proposal_id: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let mp = cstr_or(manifest_path, "");
        let rp = cstr_or(returned_media_path, "");
        let pid = cstr_or(proposal_id, "p_handoff_ret");
        let res = eng.with_ws(|ws| {
            let proj = ws.host.snapshot(&ws.human, None, "main")?;
            let plan =
                build_handoff_return_transaction(&proj, &ws.dir, Path::new(&mp), Path::new(&rp))?;
            let agent = Grant::agent_default("suite-handoff", &proj.project_id, 60);
            let tok = ws.host.register_grant(agent);
            let g = ws.host.resolve_grant(&tok)?;
            let prop =
                ws.host
                    .stage_proposal(&g, &pid, &format!("run_{pid}"), &plan.transaction)?;
            Ok(json!({
                "proposal": prop,
                "newAssetId": plan.new_asset_id,
                "trimmedSamples": plan.trimmed_samples
            }))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_jobs_list_json(eng: *mut OvpEngine) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let res = eng.with_ws(|ws| {
            let ledger = JobLedger::open(&ws.dir, 5_000_000)?;
            Ok(json!({
                "totalSpentMicros": ledger.total_spent_micros(),
                "jobs": ledger.list()
            }))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_jobs_set_policy_json(
    eng: *mut OvpEngine,
    budget_cap_micros: i64,
    allow_remote_egress: bool,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let res = eng.with_ws(|ws| {
            let mut ledger = JobLedger::open(&ws.dir, budget_cap_micros)?;
            ledger.set_policy(budget_cap_micros, allow_remote_egress)?;
            Ok(json!({
                "budgetCapMicros": budget_cap_micros,
                "allowRemoteEgress": allow_remote_egress,
                "totalSpentMicros": ledger.total_spent_micros()
            }))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_jobs_submit_local_json(
    eng: *mut OvpEngine,
    provider_id: *const c_char,
    action: *const c_char,
    max_cost_micros: i64,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let prov = cstr_or(provider_id, "ovp_local");
        let act = cstr_or(action, "audio.analyze");
        let res = eng.with_ws(|ws| {
            if prov!="ovp_local" || !matches!(act.as_str(),"audio.bs1770_audit"|"audio.analyze") || max_cost_micros!=0 {
                return Err(OvpError::new(ErrorCode::InvalidInput,"Unknown local job or nonzero cost"));
            }
            Ok((ws.host.snapshot(&ws.human,None,"main")?,ws.dir.clone()))
        }).and_then(|(snap,dir)| {
            let mut ledger=JobLedger::open(&dir,5_000_000)?;
            let mut inputs=Vec::new();
            for (asset_id,a) in &snap.assets {
                for (sid,stream) in &a.streams {
                    if matches!(stream,Stream::Audio{..}) {
                        inputs.push(ovp_suite::JobInputRef{asset_id:asset_id.clone(),hash:a.sha256.clone(),stream_id:sid.clone()});
                    }
                }
            }
            let intent = JobIntent {
                provider_id: prov, action: act, inputs,
                settings: BTreeMap::from([("snapshot".into(),json!(ovp_format::digest_serialize(&snap)?))]),
                revision:snap.revision,max_cost_micros:0,currency:JobCurrency::USD,egress:JobEgress::Local,
            };
            let (rec,hit)=ledger.submit(intent,0)?;
            if hit {
                if rec.state!=ovp_suite::JobState::Completed {
                    return Err(OvpError::new(ErrorCode::RevisionConflict,format!("Existing analysis job is {:?}",rec.state)));
                }
                return Ok(json!({"record":rec,"idempotentHit":true}));
            }
            let render=(||->OvpResult<String>{
                let sid=&snap.main_sequence_id;
                let seq=&snap.sequences[sid];
                let fps=Rational::from_wire_positive(seq.fps)?;
                let end=ovp_domain::sequence_duration(seq)?.checked_mul(fps)?.ceil_i64()?;
                let metrics=ovp_media::analyze_sequence(&snap,sid,0,frame_sample(end,fps)?,&dir)?;
                let base=ovp_session::journal_path(&dir)?.with_file_name("artifacts");
                let io=|e:std::io::Error|OvpError::new(ErrorCode::IoFailure,e.to_string());
                fs::create_dir_all(&base).map_err(io)?;
                let path=base.join(format!("out_{}.json",rec.idempotency_key));
                let mut temp=tempfile::NamedTempFile::new_in(&base).map_err(io)?;
                serde_json::to_writer_pretty(temp.as_file_mut(),&json!({"revision":snap.revision,"sequenceId":sid,"analysis":metrics}))
                    .map_err(|e|OvpError::new(ErrorCode::IoFailure,e.to_string()))?;
                temp.as_file().sync_all().map_err(io)?;
                temp.persist(&path).map_err(|e|io(e.error))?;
                Ok(path.to_string_lossy().to_string())
            })();
            match render {
                Ok(path)=>Ok(json!({"record":ledger.complete(&rec.job_id,0,Some(path))?,"idempotentHit":false})),
                Err(err)=>{ledger.fail(&rec.job_id,&err.message)?;Err(err)}
            }
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_ocio_load_json(
    eng: *mut OvpEngine,
    ocio_path: *const c_char,
    display: *const c_char,
    view: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let path_s = cstr_or(ocio_path, "");
        let disp_s = cstr_or(display, "");
        let view_s = cstr_or(view, "");
        let res = (|| -> OvpResult<Value> {
            let color = eng.with_ws(|ws| Ok(ws.host.snapshot(&ws.human, None, "main")?.color))?;
            let (working, display, view, expected) = match &color {
                ColorConfig::Ocio {
                    working,
                    display,
                    view,
                    ..
                } => (
                    working.as_str(),
                    display.as_str(),
                    view.as_str(),
                    Some(&color),
                ),
                ColorConfig::Sdr { .. } => ("", disp_s.as_str(), view_s.as_str(), None),
            };
            let processor = ovp_plan::ocio::DisplayProcessor::install(
                Path::new(&path_s),
                working,
                display,
                view,
                expected,
            )?;
            let mut info = processor.info();
            info["active"] = json!(expected.is_some());
            if expected.is_some() {
                let mut renderer = eng.renderer_guard();
                OvpEngine::ensure_renderer(&mut renderer)?.set_display_processor(processor);
            }
            Ok(info)
        })();
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_plugins_scan_json(eng: *mut OvpEngine) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let res = eng.with_ws(|_| {
            let list = ovp_plan::plugins::refresh()?;
            Ok(json!({"pluginsDir": ovp_plan::plugins::root()?, "plugins": list}))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_interchange_export_json(
    eng: *mut OvpEngine,
    seq_id: *const c_char,
    format: *const c_char,
    out_path: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        if let Err(e) = eng.with_ws(|ws| ws.host.flush_pending()) {
            return wrap_result::<()>(Err(e));
        }
        let sid = cstr_or(seq_id, "main");
        let fmt = cstr_or(format, "otio");
        let out = cstr_or(out_path, "");
        let br = cstr_or(branch, "main");
        let res = eng.with_ws(|ws| {
            let proj = ws.host.snapshot(&ws.human, None, &br)?;
            ws.host.protect_retained_inputs(&ws.dir, Path::new(&out))?;
            ovp_format::media_path::check_output(&ws.dir, &proj, Path::new(&out))?;
            let (text, report) = match fmt.as_str() {
                "fcpxml" => export_fcpxml(&proj, &sid)?,
                "edl" => export_cmx3600_edl(&proj, &sid)?,
                "aaf" => return Ok(json!({"outputPath":out, "lossReport":ovp_io::export_aaf(&proj,&sid,Path::new(&out))?})),
                "aaf-json" => export_aaf_manifest(&proj, &sid)?,
                "otio" => export_otio(&proj, &sid)?,
                _ => return Err(OvpError::new(ErrorCode::InvalidInput, "Unknown interchange format")),
            };
            ovp_io::write_interchange(Path::new(&out), &text)?;
            Ok(json!({ "outputPath": out, "lossReport": report }))
        });
        wrap_result(res)
    })
}

#[no_mangle]
pub unsafe extern "C" fn ovp_interchange_import_json(
    eng: *mut OvpEngine,
    format: *const c_char,
    in_path: *const c_char,
    out_project_dir: *const c_char,
) -> *mut c_char {
    guard_json(|| {
        if eng.is_null() {
            return wrap_result::<()>(Err(OvpError::new(ErrorCode::InvalidInput, "null engine")));
        }
        let eng = &*eng;
        let fmt = cstr_or(format, "otio");
        let inp = cstr_or(in_path, "");
        let out_dir = PathBuf::from(cstr_or(out_project_dir, ""));
        let res = (|| -> OvpResult<Value> {
            let (proj, report) = if fmt == "aaf" {
                ovp_io::import_aaf(Path::new(&inp))?
            } else if fmt == "prproj" {
                ovp_io::import_prproj(Path::new(&inp))?
            } else {
                let raw = fs::read_to_string(&inp)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                match fmt.as_str() {
                    "fcpxml" => import_fcpxml(&raw)?,
                    "otio" => import_otio(&raw, None)?,
                    _ => {
                        return Err(OvpError::new(
                            ErrorCode::InvalidInput,
                            "unsupported interchange format",
                        ))
                    }
                }
            };
            ovp_domain::validate::validate_snapshot(&proj)?;
            ovp_session::create_project_directory(&out_dir)?;
            let (next, loaded) = OvpEngine::prepare_workspace(out_dir.clone(), Some(&proj))?;
            next.host.flush_portable(next.dir.join("project.json"))?;
            let inspect = next.host.inspect(&next.human, "main")?;
            eng.activate_workspace(next);
            Ok(json!({
                "projectDir": out_dir.to_string_lossy(),
                "project": loaded,
                "inspect": inspect,
                "lossReport": report
            }))
        })();
        wrap_result(res)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    unsafe fn take(p: *mut c_char) -> Value {
        let s = CStr::from_ptr(p).to_str().unwrap().to_string();
        ovp_string_free(p);
        serde_json::from_str(&s).unwrap()
    }

    #[test]
    fn help_is_standalone() {
        let body = c"{\"action\":\"ask\",\"question\":{\"text\":\"How do I split a clip?\"}}";
        let answer = unsafe { take(ovp_help_request_json(body.as_ptr())) };
        assert_eq!(answer["data"]["source"]["id"], "keys");
        let edit = unsafe { take(ovp_help_request_json(c"{\"action\":\"commit\"}".as_ptr())) };
        assert_eq!(edit["ok"], false);
        assert_eq!(
            unsafe { take(ovp_help_request_json(std::ptr::null())) }["ok"],
            false
        );
    }

    #[test]
    fn panics_become_freeable_error_envelopes() {
        let response = unsafe { take(guard_json(|| panic!("test only"))) };
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"]["code"], "WORKER_CRASH");
    }

    #[test]
    fn interchange_requires_a_fresh_destination_and_reopens() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("input.fcpxml");
        fs::write(&file, r#"<fcpxml version="1.11"><resources><format id="r1" frameDuration="1/24s" width="1280" height="720"/></resources><library><event><project name="Imported"><sequence format="r1"><spine><asset-clip name="Clip" offset="0s" start="0s" duration="1s"/></spine></sequence></project></event></library></fcpxml>"#).unwrap();
        let premiere =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../ovp-io/tests/fixtures/linked.prproj");
        for (format, path) in [(c"fcpxml", file), (c"prproj", premiere)] {
            let input = CString::new(path.to_str().unwrap()).unwrap();
            let tmp = TempDir::new().unwrap();
            let folder = tmp.path().join("Chosen.ovp");
            let destination = CString::new(folder.to_str().unwrap()).unwrap();
            unsafe {
                let engine = ovp_engine_create();
                let import = || {
                    take(ovp_interchange_import_json(
                        engine,
                        format.as_ptr(),
                        input.as_ptr(),
                        destination.as_ptr(),
                    ))
                };
                let result = import();
                assert_eq!(result["ok"], true, "{result}");
                let bytes = fs::read(folder.join("project.json")).unwrap();
                assert_eq!(import()["ok"], false);
                assert_eq!(fs::read(folder.join("project.json")).unwrap(), bytes);
                assert_eq!(
                    take(ovp_snapshot_json(engine, c"main".as_ptr()))["data"],
                    result["data"]["project"]
                );
                ovp_engine_destroy(engine);
                let next = ovp_engine_create();
                let opened = take(ovp_open_project_json(next, destination.as_ptr()));
                assert_eq!(opened["data"]["project"], result["data"]["project"]);
                ovp_engine_destroy(next);
            }
        }
    }

    #[test]
    fn demo_reopens_from_either_snapshot_or_journal_without_losing_media() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("demo");
        unsafe {
            let eng = ovp_engine_create();
            open_demo_at(&*eng, dir.clone(), false).unwrap();
            let tx = serde_json::json!({
                "apiVersion":ovp_format::V5_SCHEMA_VERSION,"projectId":"film","branchId":"main",
                "baseRevision":0,"transactionId":"qa_rename","description":"Keep my demo",
                "operations":[{"op":"project.rename","name":"A cut in progress"}]
            });
            let tx = CString::new(tx.to_string()).unwrap();
            let changed = take(ovp_commit_tx_json(eng, tx.as_ptr()));
            assert_eq!(changed["ok"], true, "{changed}");
            ovp_engine_destroy(eng);

            let document = dir.join("project.json");
            let portable = tmp.path().join("copy");
            fs::create_dir(&portable).unwrap();
            fs::copy(&document, portable.join("project.json")).unwrap();
            fs::create_dir(portable.join("media")).unwrap();
            fs::rename(&document, tmp.path().join("saved.json")).unwrap();
            // No JSON in the original directory. No journal for the new copy.
            for folder in [&dir, &portable] {
                let media = folder.join("media/imported.mov");
                fs::write(&media, b"do not discard").unwrap();
                let next = ovp_engine_create();
                let opened = open_demo_at(&*next, folder.to_owned(), false).unwrap();
                ovp_engine_destroy(next);
                assert_eq!(opened["project"]["revision"], 1, "{}", folder.display());
                assert_eq!(opened["project"]["name"], "A cut in progress");
                assert_eq!(fs::read(&media).unwrap(), b"do not discard");
                let disk: Value =
                    serde_json::from_slice(&fs::read(folder.join("project.json")).unwrap())
                        .unwrap();
                assert_eq!(disk["name"], "A cut in progress");
            }
        }
    }

    #[test]
    fn c_abi_demo_open_registry_and_thumbnail_work_cleanly() {
        unsafe {
            let eng = ovp_engine_create();
            let reg = take(ovp_inspector_registry_json());
            assert_eq!(reg["ok"], true);
            assert!(reg["data"]["color.exposure"].is_object());
            assert!(reg["data"]["color.grade"]["controls"]["liftR"].is_object());
            assert!(reg["data"]["color.lut"]["controls"]["intensity"].is_object());

            // Never reset the live Studio demo in the user's temporary directory.
            let tmp = TempDir::new().unwrap();
            open_demo_at(&*eng, tmp.path().join("demo"), true).unwrap();
            let run = || {
                take(ovp_jobs_submit_local_json(
                    eng,
                    c"ovp_local".as_ptr(),
                    c"audio.bs1770_audit".as_ptr(),
                    0,
                ))
            };
            let first = run();
            assert_eq!(first["ok"], true, "{first}");
            let path = first["data"]["record"]["outputUri"].as_str().unwrap();
            let metrics: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert!(metrics["analysis"]["integratedLufs"].is_number());
            assert!(metrics["analysis"]["endSample"].as_i64().unwrap() > 48000);
            let replay = run();
            assert_eq!(replay["data"]["idempotentHit"], true);
            assert_eq!(replay["data"]["record"], first["data"]["record"]);

            let aid = CString::new("a_src").unwrap();
            let sid = CString::new("picture").unwrap();
            let tv = take(ovp_render_thumbnail_base64_json(
                eng,
                aid.as_ptr(),
                sid.as_ptr(),
            ));
            assert_eq!(tv["ok"], true);
            assert!(tv["data"]["pngBase64"].as_str().unwrap().len() > 200);

            ovp_engine_destroy(eng);
        }
    }

    #[test]
    fn c_abi_track2_and_track3_wal_grants_bounce_grade_titles_scopes_and_proxies() {
        unsafe {
            let tmp = TempDir::new().unwrap();
            let dir_c = CString::new(tmp.path().to_str().unwrap()).unwrap();
            let name_c = CString::new("Track23 Integration").unwrap();
            let main_c = CString::new("main").unwrap();

            let eng = ovp_engine_create();
            let created = take(ovp_create_project_json(
                eng,
                dir_c.as_ptr(),
                name_c.as_ptr(),
                24000,
                1001,
                640,
                360,
            ));
            assert_eq!(created["ok"], true, "create project failed: {created}");

            // Import kit fixture video into this isolated workspace
            let kit_mov = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../OVP-Developer-Kit-v4/fixture/media/numbered.mov");
            let mov_c = CString::new(kit_mov.to_str().unwrap()).unwrap();
            let aid_c = CString::new("a_num").unwrap();
            let imp = take(ovp_media_import_json(
                eng,
                mov_c.as_ptr(),
                aid_c.as_ptr(),
                true,
            ));
            assert_eq!(imp["ok"], true, "import failed: {imp}");

            // 1. Track #2: Issue grant -> verify OS keyring persistence
            let actor_c = CString::new("external-claude").unwrap();
            let g_resp = take(ovp_pairing_create_json(eng, actor_c.as_ptr(), 60));
            assert_eq!(g_resp["ok"], true);
            assert!(g_resp["data"].get("token").is_none());
            let id = g_resp["data"]["pairingId"].as_str().unwrap();
            let challenge = g_resp["data"]["challenge"].as_str().unwrap();
            assert!((*eng).with_ws(|ws| ws.host.paired_agent(id)).is_err());
            assert!((*eng)
                .with_ws(|ws| ws.host.confirm_pairing(id, "wronganswer!"))
                .is_err());
            (*eng)
                .with_ws(|ws| ws.host.confirm_pairing(id, challenge))
                .unwrap();
            assert!((*eng)
                .with_ws(|ws| ws.host.confirm_pairing(id, challenge))
                .is_err());
            let tok = (*eng).with_ws(|ws| ws.host.paired_agent(id)).unwrap().token;
            assert!(!tmp.path().join(".ovp-local/grants.json").exists());
            let loaded_grant = (*eng)
                .with_ws(|ws| ws.host.agent_for_request(&tok))
                .unwrap();
            assert!(!loaded_grant.revoked);
            let listed = (*eng).with_ws(|ws| ws.host.pairing_list()).unwrap();
            assert!(listed.iter().any(|grant| grant["pairingId"] == id
                && grant.get("token").is_none()
                && grant.get("challenge").is_none()));

            // Baseline WAL poll before external write
            let poll0 = take(ovp_poll_external_changes_json(eng, main_c.as_ptr()));
            assert_eq!(poll0["ok"], true);
            assert_eq!(poll0["data"]["pendingIds"].as_array().unwrap().len(), 0);

            // 2. Simulate an EXTERNAL ovp-mcp process opening the SAME SQLite WAL journal,
            //    checking the supplied grant against the registered scope and staging a proposal.
            let ext_host = SessionHost::open(
                ovp_session::journal_path(tmp.path()).unwrap(),
                None,
                Some(tmp.path().join("project.json")),
            )
            .unwrap();
            assert_eq!(ext_host.agent_for_request(&tok).unwrap(), loaded_grant);
            let ext_snap = ext_host.snapshot(&loaded_grant, None, "main").unwrap();
            let ext_tx: Transaction = serde_json::from_value(json!({
                "apiVersion": ext_snap.schema_version,
                "projectId": ext_snap.project_id,
                "branchId": "main",
                "baseRevision": ext_snap.revision,
                "transactionId": "tx_ext_wal_1",
                "description": "External MCP agent rename test",
                "operations": [{ "op": "project.rename", "name": "Renamed By External MCP" }]
            }))
            .unwrap();
            ext_host
                .stage_proposal(&loaded_grant, "p_ext_wal_1", "run_ext_1", &ext_tx)
                .unwrap();

            // Immediately poll from the original OvpEngine -> MUST detect external WAL proposal!
            let poll1 = take(ovp_poll_external_changes_json(eng, main_c.as_ptr()));
            assert_eq!(poll1["ok"], true);
            let pending: Vec<&str> = poll1["data"]["pendingIds"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            assert!(
                pending.contains(&"p_ext_wal_1"),
                "live SQLite WAL poller must detect external MCP proposal immediately! got {poll1}"
            );

            // Revoke grant -> verify persisted revocation on disk immediately
            let tok_c = CString::new(id).unwrap();
            let rev = take(ovp_pairing_revoke_json(eng, tok_c.as_ptr()));
            assert_eq!(rev["ok"], true);
            assert!(ext_host.agent_for_request(&tok).is_err());

            // 3. Track #3: Insert video clip + color.grade + CoreText Title clip via atomic transaction
            let snap = take(ovp_snapshot_json(eng, main_c.as_ptr()));
            let cur_rev = snap["data"]["revision"].as_i64().unwrap();
            let op_vid = json!({
                "op": "clip.insert",
                "sequenceId": "main",
                "clipId": "c_vid",
                "mode": "place",
                "clip": {
                    "name": "Numbered",
                    "trackId": "v1",
                    "source": { "kind": "asset", "assetId": "a_num", "streamId": "picture" },
                    "start": 0,
                    "length": 48,
                    "sourceIn": { "n": 0, "d": 1 },
                    "speed": { "n": 1, "d": 1 },
                    "enabled": true,
                    "effects": {
                        "fx_grade": {
                            "type": "color.grade",
                            "version": "1.0.0",
                            "enabled": true,
                            "params": {
                                "liftR": 0.05, "liftG": 0.0, "liftB": -0.02,
                                "gammaR": 1.0, "gammaG": 1.05, "gammaB": 1.0,
                                "gainR": 1.1, "gainG": 1.0, "gainB": 0.95,
                                "temp": 0.15, "tint": 0.0, "saturation": 1.2, "contrast": 1.1
                            }
                        }
                    },
                    "effectOrder": ["fx_grade"]
                }
            });
            let op_st = json!({
                "op": "style.put",
                "styleId": "st_hero",
                "style": {
                    "family": "HelveticaNeue-Bold",
                    "fontHash": "a".repeat(64),
                    "sizePx": 56.0,
                    "rgba": "#FFFFFFFF",
                    "align": "center"
                }
            });
            let op_txt = json!({
                "op": "clip.insert",
                "sequenceId": "main",
                "clipId": "c_title",
                "mode": "place",
                "clip": {
                    "name": "Title: Hello",
                    "trackId": "v2",
                    "source": { "kind": "text", "text": "OVP STUDIO", "styleId": "st_hero" },
                    "start": 0,
                    "length": 48,
                    "sourceIn": { "n": 0, "d": 1 },
                    "speed": { "n": 1, "d": 1 },
                    "enabled": true,
                    "effects": {},
                    "effectOrder": []
                }
            });
            let tx_json = serde_json::to_string(&json!({
                "apiVersion": ovp_format::SCHEMA_VERSION,
                "projectId": snap["data"]["projectId"],
                "branchId": "main",
                "baseRevision": cur_rev,
                "transactionId": "tx_track3_scene",
                "description": "Insert graded video + CoreText title",
                "operations": [op_vid, op_st, op_txt]
            }))
            .unwrap();
            let tx_c = CString::new(tx_json).unwrap();
            let cm = take(ovp_commit_tx_json(eng, tx_c.as_ptr()));
            assert_eq!(cm["ok"], true, "commit Track #3 scene failed: {cm}");
            let update = take(ovp_clip_updates_json(
                eng,
                main_c.as_ptr(),
                cur_rev,
                cm["data"]["revision"].as_i64().unwrap(),
            ));
            assert_eq!(update["ok"], true);
            assert!(
                update["data"].is_null(),
                "style changes require the full snapshot"
            );

            // 4. Bounce 48 kHz WAV for transcription pipeline
            let wav_path = tmp.path().join("bounce.wav");
            let wav_c = CString::new(wav_path.to_str().unwrap()).unwrap();
            let b_resp = take(ovp_bounce_audio_wav_json(
                eng,
                main_c.as_ptr(),
                0,
                24,
                wav_c.as_ptr(),
                main_c.as_ptr(),
            ));
            assert_eq!(b_resp["ok"], true, "bounce wav failed: {b_resp}");
            let wav_bytes = fs::read(&wav_path).unwrap();
            assert!(wav_bytes.len() > 44 && &wav_bytes[0..4] == b"RIFF");

            // 5. Compute GPU Video Scopes (with live override!)
            let live_ovr = CString::new(
                r#"{"clipId":"c_vid","effectType":"color.grade","params":{"saturation":1.5}}"#,
            )
            .unwrap();
            let sc_resp = take(ovp_compute_scopes_json(
                eng,
                main_c.as_ptr(),
                0,
                main_c.as_ptr(),
                live_ovr.as_ptr(),
            ));
            assert_eq!(sc_resp["ok"], true, "compute scopes failed: {sc_resp}");
            assert_eq!(sc_resp["data"]["waveWidth"], 128);
            assert_eq!(sc_resp["data"]["waveHeight"], 64);
            assert!(sc_resp["data"]["lumaWaveBase64"].as_str().unwrap().len() > 1000);

            // 6. Generate VideoToolbox Apple ProRes 422 Proxy + verify status & toggle
            let px_gen = take(ovp_generate_proxy_json(eng, aid_c.as_ptr()));
            assert_eq!(px_gen["ok"], true, "proxy gen failed: {px_gen}");
            let px_st = take(ovp_proxy_status_json(eng));
            assert_eq!(px_st["ok"], true);
            assert_eq!(px_st["data"]["ready"]["a_num"], true);
            let px_on = take(ovp_set_proxy_mode_json(eng, true));
            assert_eq!(px_on["ok"], true);
            assert_eq!(px_on["data"]["useProxies"], true);

            ovp_engine_destroy(eng);
        }
    }

    #[test]
    fn preview_range_viewer_bypasses_cached_playback_when_paused() {
        let kit =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        let mut p: Project =
            parse_dto(&fs::read_to_string(kit.join("project.json")).unwrap()).unwrap();
        let seq = p.sequences.get_mut("main").unwrap();
        seq.width = 1920;
        seq.height = 1080;
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("media")).unwrap();
        fs::copy(
            kit.join("media/numbered.mov"),
            tmp.path().join("media/numbered.mov"),
        )
        .unwrap();
        unsafe {
            let eng = ovp_engine_create();
            (*eng)
                .attach_workspace(tmp.path().to_owned(), Some(&p))
                .unwrap();
            let command = |cmd| {
                let body = CString::new(
                    json!({"action":"previewRange","command":cmd,"start":0,"end":1}).to_string(),
                )
                .unwrap();
                let result = take(ovp_studio_request_json(
                    eng,
                    body.as_ptr(),
                    c"main".as_ptr(),
                ));
                assert_eq!(result["ok"], true, "{result}");
                result["data"]["report"].clone()
            };
            let mut status = command("render");
            let start = std::time::Instant::now();
            while status["state"] == "rendering" && start.elapsed().as_secs() < 30 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                status = command("status");
            }
            assert_eq!(status["state"], "ready", "{status}");
            assert_eq!(status["bytes"], 1280 * 720 * 4);
            // A null drawable exercises frame selection without opening a window.
            for playing in [true, false] {
                let result = take(ovp_present_metal_viewer_json(
                    eng,
                    c"main".as_ptr(),
                    0,
                    c"main".as_ptr(),
                    std::ptr::null(),
                    0.5,
                    std::ptr::null(),
                    playing,
                    std::ptr::null_mut(),
                ));
                assert_eq!(result["data"]["usedPreview"], playing, "{result}");
            }
            ovp_engine_destroy(eng);
        }
    }

    #[test]
    fn ffi_edit_equivalence_matches_domain_reducer_digest_and_paths() {
        let kit =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture");
        let p0_raw = fs::read_to_string(kit.join("project.json")).unwrap();
        let trim_raw = fs::read_to_string(kit.join("trim.json")).unwrap();

        let p0: Project = parse_dto(&p0_raw).unwrap();
        let trim_tx: Transaction = parse_dto(&trim_raw).unwrap();
        let mut reducer = ProjectReducer::new(p0, "main").unwrap();
        let domain_rc = reducer.submit(&trim_tx, "human", false, None).unwrap();

        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("project.json"), &p0_raw).unwrap();
        unsafe {
            let eng = ovp_engine_create();
            let dir_c = CString::new(tmp.path().to_str().unwrap()).unwrap();
            let open_resp = take(ovp_open_project_json(eng, dir_c.as_ptr()));
            assert_eq!(open_resp["ok"], true, "open project failed: {open_resp}");

            let tx_c = CString::new(trim_raw).unwrap();
            let ffi_resp = take(ovp_commit_tx_json(eng, tx_c.as_ptr()));
            assert_eq!(ffi_resp["ok"], true, "ffi commit failed: {ffi_resp}");
            let delta = take(ovp_clip_updates_json(eng, c"main".as_ptr(), 0, 1));
            assert_eq!(delta["data"]["changes"]["opening"]["length"], 96);
            for (old, new) in [(1, 1), (0, 2)] {
                let mismatch = take(ovp_clip_updates_json(eng, c"main".as_ptr(), old, new));
                assert_eq!(mismatch["ok"], true);
                assert!(mismatch["data"].is_null());
            }
            assert_eq!(
                ffi_resp["data"]["resultDigest"].as_str().unwrap(),
                domain_rc.result_digest,
                "FFI and DomainReducer must produce identical canonical resultDigest"
            );
            let ffi_paths: Vec<String> = ffi_resp["data"]["paths"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            assert_eq!(
                ffi_paths, domain_rc.paths,
                "FFI and DomainReducer paths must match identically"
            );
            ovp_engine_destroy(eng);
        }
    }
}
