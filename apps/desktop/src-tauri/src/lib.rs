//! OVP Studio Desktop Backend (`Tauri 2`) — implements the V4 §2.4 desktop command surface,
//! native `CAMetalLayer` underlay/front/detached viewer hosting (`VIEW-001`),
//! CoreAudio CPAL master clock, Metal linear RGBA16F preview + before/after proposal compare,
//! and human-in-the-loop agent review/rebase/revert/branch/pairing flows.

// Compile the portable surface on Mac too, to keep the shared path checked.
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod monitor;

use ovp_audio::{write_wav_f32, AudioAnalysis, AudioBuffer48k, WaveformTile};
use ovp_format::{
    to_pretty_json, BlendSpace, Clip, ClipFades, ClipSource, ColorConfig, EditorialIntent,
    ErrorCode, Operation, OvpError, OvpResult, Project, Proposal, Receipt, ReviewResult, SdrView,
    Sequence, Track, TrackKind, TrackMix, Transaction, SCHEMA_VERSION,
};
use ovp_io::{export_aaf_manifest, export_cmx3600_edl, export_fcpxml, export_otio};
use ovp_media::probe_media_asset;
use ovp_plan::{preflight_export, ExportPreset, ExportReport, PreflightResult, SceneRenderer};
use ovp_session::{
    Capability, Grant, InspectResponse, SessionEvent, SessionHost, TimelineQueryResponse,
};
use ovp_store::{BranchCompare, BranchMergeMode, DiffEntry};
use ovp_suite::{export_audacity_stem_handoff, export_neuralchroma_plate_handoff};
use ovp_time::{frame_sample, Rational, WireRational, AUDIO_RATE};
use ovp_viewer::{HostMode, NativeViewer, ViewerRect, ViewerTelemetry};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

const INSPECTOR_REGISTRY_JSON: &str =
    include_str!("../../../../OVP-Developer-Kit-v5/schemas/inspector.json");

struct ActiveWorkspace {
    _agent_host: Arc<ovp_mcp::ipc::DesktopHost>,
    dir: PathBuf,
    host: Arc<SessionHost>,
    human: Grant,
}

struct AppState {
    bridge: Result<Arc<ovp_mcp::studio::Bridge>, String>,
    monitor: Mutex<std::collections::VecDeque<(String, Vec<u8>)>>,
    workspace: Mutex<Option<ActiveWorkspace>>,
    export: Arc<std::sync::atomic::AtomicI32>,
    summary_generation: Arc<std::sync::atomic::AtomicU64>,
    renderer: Mutex<Option<SceneRenderer>>,
    viewer: Mutex<Option<NativeViewer>>,
    audio_clock: Mutex<Option<ovp_media::SequencePlayback>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            bridge: ovp_mcp::studio::Bridge::start()
                .map(Arc::new)
                .map_err(err_str),
            monitor: Mutex::new(Default::default()),
            workspace: Mutex::new(None),
            export: Arc::new(std::sync::atomic::AtomicI32::new(-1)),
            summary_generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            renderer: Mutex::new(None),
            viewer: Mutex::new(None),
            audio_clock: Mutex::new(None),
        }
    }
}

fn err_str<E: Into<OvpError>>(e: E) -> String {
    let err: OvpError = e.into();
    serde_json::to_string(&err).unwrap_or_else(|_| err.to_string())
}

// The control channel carries an opaque handle, never pixel data. On hosts
// without a native viewer, keep only three bounded before/after preview pairs.
fn software_preview(
    state: &AppState,
    renderer: &mut SceneRenderer,
    project: &Project,
    sid: &str,
    frame: i64,
    dir: &Path,
) -> Result<(String, Vec<String>), String> {
    let (pixels, dw, dh, warnings) = renderer
        .render_monitor_rgba(project, sid, frame, dir)
        .map_err(err_str)?;
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, dw, dh);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(&pixels)
            .map_err(|e| e.to_string())?;
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let mut frames = state.monitor.lock().unwrap();
    if frames.len() >= 6 {
        frames.pop_front();
    }
    frames.push_back((id.clone(), png));
    Ok((id, warnings))
}

fn with_ws<T>(
    state: &State<'_, AppState>,
    f: impl FnOnce(&ActiveWorkspace) -> OvpResult<T>,
) -> Result<T, String> {
    let guard = state.workspace.lock().unwrap();
    let ws = guard
        .as_ref()
        .ok_or_else(|| err_str(OvpError::new(ErrorCode::NotFound, "no project open")))?;
    f(ws).map_err(err_str)
}

fn ensure_renderer<'a>(guard: &'a mut Option<SceneRenderer>) -> OvpResult<&'a mut SceneRenderer> {
    if guard.is_none() {
        *guard = Some(SceneRenderer::new(true)?);
    }
    Ok(guard.as_mut().unwrap())
}

fn wire_events(host: &SessionHost, app: AppHandle) {
    host.subscribe(Arc::new(move |ev: &SessionEvent| match ev {
        SessionEvent::ProjectChanged { .. } => {
            if let Ok(mut payload) = serde_json::to_value(ev) {
                // Conservative full invalidation also covers changes in nested sequences.
                payload["invalidatedRanges"] = json!([{"start":0, "end":ovp_time::MAX_SAFE_INT}]);
                let _ = app.emit("project.changed", payload);
            }
        }
        SessionEvent::ProposalUpdated { .. } => {
            let _ = app.emit("proposal.updated", ev);
        }
    }));
}

fn attach_workspace(
    state: &State<'_, AppState>,
    app: &AppHandle,
    dir: PathBuf,
    initial: Option<&Project>,
) -> OvpResult<Project> {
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
    wire_events(&host, app.clone());
    let human = host.local_reviewer();
    let snap = host.snapshot(&human, None, "main")?;
    state.monitor.lock().unwrap().clear();
    // Reset decoder cache when switching projects
    *state.renderer.lock().unwrap() = None;
    let agent_host = ovp_mcp::ipc::DesktopHost::start(&dir, &db, &host)?;
    let mut workspace = state.workspace.lock().unwrap();
    if let Ok(bridge) = &state.bridge {
        bridge.select(&agent_host);
    }
    *workspace = Some(ActiveWorkspace {
        _agent_host: agent_host,
        dir,
        host,
        human,
    });
    Ok(snap)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenProjectResponse {
    project_dir: String,
    project: Project,
    inspect: InspectResponse,
}

#[tauri::command]
fn inspector_registry() -> Result<Value, String> {
    let mut reg: Value = serde_json::from_str(INSPECTOR_REGISTRY_JSON)
        .map_err(|e| err_str(OvpError::new(ErrorCode::IoFailure, e.to_string())))?;
    if let Some(obj) = reg.as_object_mut() {
        obj.entry("color.grade").or_insert_with(|| {
            json!({
                "version": "1.0.0",
                "target": "video",
                "controls": {
                    "lift": { "min": -0.5, "max": 0.5, "default": 0.0, "step": 0.01, "unit": "offset" },
                    "gamma": { "min": 0.25, "max": 4.0, "default": 1.0, "step": 0.01, "unit": "gamma" },
                    "gain": { "min": 0.0, "max": 4.0, "default": 1.0, "step": 0.02, "unit": "gain" },
                    "saturation": { "min": 0.0, "max": 3.0, "default": 1.0, "step": 0.02, "unit": "ratio" },
                    "temperature": { "min": -1.0, "max": 1.0, "default": 0.0, "step": 0.02, "unit": "warmth" },
                    "tint": { "min": -1.0, "max": 1.0, "default": 0.0, "step": 0.02, "unit": "magenta" },
                    "contrast": { "min": 0.25, "max": 2.5, "default": 1.0, "step": 0.02, "unit": "ratio" }
                }
            })
        });
        obj.entry("color.lut").or_insert_with(|| {
            json!({
                "version": "1.0.0",
                "target": "video",
                "controls": {
                    "intensity": { "min": 0.0, "max": 1.0, "default": 1.0, "step": 0.02, "unit": "ratio" }
                }
            })
        });
    }
    Ok(reg)
}

#[tauri::command]
fn project_open(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
) -> Result<OpenProjectResponse, String> {
    let path = PathBuf::from(&dir);
    let project = attach_workspace(&state, &app, path.clone(), None).map_err(err_str)?;
    let inspect = with_ws(&state, |ws| ws.host.inspect(&ws.human, "main"))?;
    Ok(OpenProjectResponse {
        project_dir: path.to_string_lossy().into_owned(),
        project,
        inspect,
    })
}

#[tauri::command]
fn project_create(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
    name: String,
    fps_num: i64,
    fps_den: i64,
    width: i64,
    height: i64,
) -> Result<OpenProjectResponse, String> {
    let path = PathBuf::from(&dir);
    let fps = Rational::new(fps_num as i128, fps_den as i128)
        .and_then(|r| r.to_wire_nonneg())
        .map_err(err_str)?;
    ovp_session::create_project_directory(&path).map_err(err_str)?;
    let proj = Project {
        format: "ovp".into(),
        schema_version: ovp_format::V5_SCHEMA_VERSION.into(),
        project_id: format!("p_{}", uuid::Uuid::new_v4().simple()),
        revision: 0,
        name,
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
                name: "Main cut".into(),
                fps,
                width,
                height,
                track_order: vec!["v1".into(), "a1".into(), "a2".into()],
                tracks: BTreeMap::from([
                    (
                        "v1".into(),
                        Track {
                            name: "Picture".into(),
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
                            name: "FX".into(),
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
    let project = attach_workspace(&state, &app, path.clone(), Some(&proj)).map_err(err_str)?;
    with_ws(&state, |ws| {
        ws.host.flush_portable(ws.dir.join("project.json"))
    })?;
    let inspect = with_ws(&state, |ws| ws.host.inspect(&ws.human, "main"))?;
    Ok(OpenProjectResponse {
        project_dir: path.to_string_lossy().into_owned(),
        project,
        inspect,
    })
}

fn create_demo_workspace(demo_dir: &Path) -> OvpResult<Project> {
    if demo_dir.exists() {
        fs::remove_dir_all(demo_dir)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    }
    fs::create_dir_all(demo_dir.join("media"))
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;

    // Synthesize a crisp 16-second 1280x720 HD H.264 clip via VideoToolbox (takes ~0.4s on Apple Silicon)
    // so the studio opens directly into real HD zero-copy VideoToolbox -> Metal playback!
    let hd_mov = demo_dir.join("media/demo_hd.mov");
    let ffmpeg_ok = cfg!(target_os = "macos")
        && std::process::Command::new("ffmpeg")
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
                hd_mov.to_str().unwrap(),
            ])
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
        let kit_fixture =
            include_bytes!("../../../../OVP-Developer-Kit-v4/fixture/media/numbered.mov");
        let dst_mov = demo_dir.join("media/numbered.mov");
        fs::write(&dst_mov, kit_fixture)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        // numbered.mov is 10.01s (240 frames) -> all clips fit strictly inside [0, 10.01s]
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
            let env = (0.5 + 0.5 * (2.0 * std::f64::consts::PI * 1.8 * t).sin()) * 0.22;
            let sig = (2.0 * std::f64::consts::PI * 220.0 * t).sin() * 0.55
                + (2.0 * std::f64::consts::PI * 440.0 * t).sin() * 0.28
                + (2.0 * std::f64::consts::PI * 660.0 * t).sin() * 0.17;
            let v = (env * sig) as f32;
            wav_buf.left[i] = v;
            wav_buf.right[i] = v;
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
                name: "Main cut".into(),
                fps,
                width: seq_w,
                height: seq_h,
                track_order: vec!["v1".into(), "a1".into(), "a2".into()],
                tracks: BTreeMap::from([
                    (
                        "v1".into(),
                        Track {
                            name: "Picture".into(),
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
                            name: "Opening shot".into(),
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
                            name: "Mid beat".into(),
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
                            name: "Closing shot".into(),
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

/// Open a real working demo workspace with 1280x720 VideoToolbox H.264 + 48 kHz studio WAV
/// so the studio opens immediately with real playable Metal frames, waveforms, and SQLite WAL journal!
#[tauri::command]
fn project_open_demo(
    app: AppHandle,
    state: State<'_, AppState>,
    reset: Option<bool>,
) -> Result<OpenProjectResponse, String> {
    let demo_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("ovp-studio-demo-5");
    if demo_dir.is_symlink() {
        return Err("The demo folder cannot be a symbolic link.".into());
    }
    let db_exists = demo_dir.is_dir()
        && ovp_session::journal_path(&demo_dir)
            .map_err(err_str)?
            .exists();
    let proj_json = demo_dir.join("project.json");
    let needs_init = reset.unwrap_or(false) || !db_exists || !proj_json.exists();

    if needs_init {
        let proj = create_demo_workspace(&demo_dir).map_err(err_str)?;
        let project =
            attach_workspace(&state, &app, demo_dir.clone(), Some(&proj)).map_err(err_str)?;
        with_ws(&state, |ws| {
            ws.host.flush_portable(ws.dir.join("project.json"))?;
            ws.host
                .register_grant(Grant::agent_default("assistant", &project.project_id, 120));
            Ok(())
        })?;
        let inspect = with_ws(&state, |ws| ws.host.inspect(&ws.human, "main"))?;
        return Ok(OpenProjectResponse {
            project_dir: demo_dir.to_string_lossy().into_owned(),
            project,
            inspect,
        });
    }

    let project = attach_workspace(&state, &app, demo_dir.clone(), None).map_err(err_str)?;
    with_ws(&state, |ws| {
        ws.host
            .register_grant(Grant::agent_default("assistant", &project.project_id, 120));
        Ok(())
    })?;
    let inspect = with_ws(&state, |ws| ws.host.inspect(&ws.human, "main"))?;
    Ok(OpenProjectResponse {
        project_dir: demo_dir.to_string_lossy().into_owned(),
        project,
        inspect,
    })
}

#[tauri::command]
fn project_snapshot(
    state: State<'_, AppState>,
    branch: Option<String>,
    revision: Option<i64>,
) -> Result<Project, String> {
    with_ws(&state, |ws| {
        ws.host
            .snapshot(&ws.human, revision, branch.as_deref().unwrap_or("main"))
    })
}

#[tauri::command]
fn clip_source_time(
    state: State<'_, AppState>,
    branch: String,
    revision: i64,
    id: String,
    offset: i64,
) -> Result<ovp_time::WireRational, String> {
    with_ws(&state, |ws| {
        let p = ws.host.preview_head(&ws.human, &branch)?;
        if p.revision != revision {
            return Err(OvpError::new(
                ErrorCode::RevisionConflict,
                "Refresh the selected clip",
            ));
        }
        let seq = &p.sequences[&p.main_sequence_id];
        let c = seq
            .clips
            .get(&id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "Unknown clip"))?;
        if !(0..c.length).contains(&offset) {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "Move the playhead inside the clip",
            ));
        }
        Ok(ovp_domain::clip_handle(seq, c, offset)?.to_wire_nonneg()?)
    })
}

#[tauri::command]
fn project_collect(
    state: State<'_, AppState>,
    out: String,
    history: bool,
) -> Result<Value, String> {
    with_ws(&state, |ws| {
        ws.host.export_package(
            &ws.human,
            &ws.dir,
            Path::new(&out),
            history,
            ovp_plan::ocio::collect,
        )
    })
}

#[tauri::command]
fn project_package_history(dir: String, restore: bool) -> Result<bool, String> {
    let dir = PathBuf::from(dir);
    let available = dir.join("history.json").is_file()
        && !ovp_session::journal_path(&dir).map_err(err_str)?.exists();
    if restore && available {
        ovp_session::package::import_history(&dir).map_err(err_str)?;
    }
    Ok(available)
}

#[tauri::command]
fn project_save(state: State<'_, AppState>) -> Result<String, String> {
    with_ws(&state, |ws| {
        ws.host.flush_portable(ws.dir.join("project.json"))
    })
}

#[tauri::command]
fn project_inspect(
    app: AppHandle,
    state: State<'_, AppState>,
    branch: Option<String>,
) -> Result<Value, String> {
    let info = with_ws(&state, |ws| {
        ws.host
            .editor_inspect(&ws.human, branch.as_deref().unwrap_or("main"))
    })?;
    if let Some(message) = info.get("warning") {
        let _ = app.emit("session.warning", message);
    }
    Ok(info)
}

#[tauri::command]
fn project_validate(
    state: State<'_, AppState>,
    transaction: Transaction,
) -> Result<Receipt, String> {
    let mut transaction = transaction;
    ovp_domain::validate::prepare_inspector_tx(&mut transaction);
    with_ws(&state, |ws| ws.host.validate_tx(&ws.human, &transaction))
}

#[tauri::command]
fn project_commit(state: State<'_, AppState>, transaction: Transaction) -> Result<Receipt, String> {
    let mut transaction = transaction;
    ovp_domain::validate::prepare_inspector_tx(&mut transaction);
    with_ws(&state, |ws| ws.host.commit_tx(&ws.human, &transaction))
}

#[tauri::command]
fn edit_compile(
    state: State<'_, AppState>,
    branch: Option<String>,
    base_revision: i64,
    transaction_id: String,
    intent: EditorialIntent,
) -> Result<Value, String> {
    with_ws(&state, |ws| {
        let compiled = ws.host.compile_edit(
            &ws.human,
            branch.as_deref().unwrap_or("main"),
            base_revision,
            &transaction_id,
            &intent,
        )?;
        Ok(serde_json::to_value(compiled).unwrap())
    })
}

#[tauri::command]
fn timeline_query(
    state: State<'_, AppState>,
    branch: Option<String>,
    revision: i64,
    sequence_id: String,
    start_frame: i64,
    end_frame: i64,
    limit: Option<usize>,
) -> Result<TimelineQueryResponse, String> {
    with_ws(&state, |ws| {
        ws.host.timeline_query(
            &ws.human,
            branch.as_deref().unwrap_or("main"),
            revision,
            &sequence_id,
            start_frame,
            end_frame,
            limit,
        )
    })
}

#[tauri::command]
fn history_list(
    state: State<'_, AppState>,
    branch: Option<String>,
    before_revision: Option<i64>,
    limit: Option<usize>,
) -> Result<Vec<Receipt>, String> {
    with_ws(&state, |ws| {
        ws.host.history_list(
            &ws.human,
            branch.as_deref().unwrap_or("main"),
            before_revision,
            limit.unwrap_or(50),
        )
    })
}

#[tauri::command]
fn project_diff(
    state: State<'_, AppState>,
    branch: Option<String>,
    from_revision: i64,
    to_revision: i64,
) -> Result<Vec<DiffEntry>, String> {
    with_ws(&state, |ws| {
        ws.host.project_diff(
            &ws.human,
            branch.as_deref().unwrap_or("main"),
            from_revision,
            to_revision,
        )
    })
}

#[tauri::command]
fn media_append(
    state: State<'_, AppState>,
    branch: String,
    revision: i64,
    asset_id: String,
) -> Result<Receipt, String> {
    with_ws(&state, |ws| {
        ws.host
            .append_asset(&ws.human, &branch, revision, &asset_id)
    })
}

#[tauri::command]
fn history_step(
    state: State<'_, AppState>,
    branch: String,
    redo: bool,
    expected_revision: i64,
) -> Result<Receipt, String> {
    with_ws(&state, |ws| {
        ws.host
            .step_history(&ws.human, &branch, redo, expected_revision)
    })
}

#[tauri::command]
fn history_restore(
    state: State<'_, AppState>,
    branch: String,
    target_revision: i64,
    expected_revision: i64,
) -> Result<Receipt, String> {
    with_ws(&state, |ws| {
        ws.host
            .restore_revision(&ws.human, &branch, target_revision, expected_revision)
    })
}

#[tauri::command]
fn branch_create(
    state: State<'_, AppState>,
    branch_id: String,
    from_branch: Option<String>,
    run_id: Option<String>,
) -> Result<ovp_format::BranchInfo, String> {
    with_ws(&state, |ws| {
        ws.host.branch_create(
            &ws.human,
            &branch_id,
            from_branch.as_deref().unwrap_or("main"),
            run_id.as_deref(),
        )
    })
}

#[tauri::command]
fn branch_compare(
    state: State<'_, AppState>,
    branch_id: String,
    target_branch: Option<String>,
) -> Result<BranchCompare, String> {
    with_ws(&state, |ws| {
        ws.host.branch_compare(
            &ws.human,
            &branch_id,
            target_branch.as_deref().unwrap_or("main"),
        )
    })
}

#[tauri::command]
fn proposal_stage_simulated(
    state: State<'_, AppState>,
    actor: String,
    proposal_id: String,
    run_id: String,
    transaction: Transaction,
) -> Result<Proposal, String> {
    with_ws(&state, |ws| {
        let mut agent = Grant::agent_default(&actor, &transaction.project_id, 60);
        agent.capabilities.insert(Capability::Stage);
        ws.host
            .stage_proposal(&agent, &proposal_id, &run_id, &transaction)
    })
}

#[tauri::command]
fn proposal_list(
    state: State<'_, AppState>,
    branch: Option<String>,
) -> Result<Vec<Proposal>, String> {
    with_ws(&state, |ws| {
        ws.host
            .list_proposals(&ws.human, branch.as_deref().unwrap_or("main"))
    })
}

#[tauri::command]
fn proposal_transaction(
    state: State<'_, AppState>,
    proposal_id: String,
    branch: Option<String>,
) -> Result<Transaction, String> {
    with_ws(&state, |ws| {
        ws.host.get_proposal_transaction(
            &ws.human,
            branch.as_deref().unwrap_or("main"),
            &proposal_id,
        )
    })
}

#[tauri::command]
fn proposal_review(
    state: State<'_, AppState>,
    proposal_id: String,
) -> Result<ReviewResult, String> {
    with_ws(&state, |ws| {
        ws.host.review_proposal(&ws.human, &proposal_id)
    })
}

#[tauri::command]
fn proposal_decide(
    state: State<'_, AppState>,
    proposal_id: String,
    expected_revision: i64,
    review_digest: String,
    decision: String,
    reason: String,
) -> Result<Proposal, String> {
    with_ws(&state, |ws| {
        ws.host.decide_proposal(
            &ws.human,
            &proposal_id,
            expected_revision,
            &review_digest,
            &decision,
            &reason,
        )
    })
}

#[tauri::command]
fn run_revert(
    state: State<'_, AppState>,
    branch: String,
    run_id: String,
    expected_revision: i64,
    apply: bool,
    transaction_id: Option<String>,
) -> Result<Receipt, String> {
    with_ws(&state, |ws| {
        ws.host.revert_run(
            &ws.human,
            &branch,
            &run_id,
            expected_revision,
            apply,
            transaction_id.as_deref(),
        )
    })
}

#[tauri::command]
async fn history_storage(
    state: State<'_, AppState>,
    archive: bool,
) -> Result<Option<String>, String> {
    let host = with_ws(&state, |ws| Ok((ws.host.clone(), ws.human.clone())))?;
    tauri::async_runtime::spawn_blocking(move || {
        host.0.choose_storage(&host.1, archive).map_err(err_str)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn recover_folder(
    state: State<'_, AppState>,
    folder: String,
    branch: String,
    revision: i64,
) -> Result<Receipt, String> {
    let (host, human, root) = with_ws(&state, |ws| {
        Ok((ws.host.clone(), ws.human.clone(), ws.dir.clone()))
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        let head = host.preview_head(&human, &branch).map_err(err_str)?;
        if head.revision != revision || folder.is_empty() {
            return Err("Refresh before relinking".to_string());
        }
        let tx =
            ovp_io::recover_folder(&head, &branch, &root, Path::new(&folder)).map_err(err_str)?;
        host.commit_tx(&human, &tx).map_err(err_str)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn media_import(
    app: AppHandle,
    state: State<'_, AppState>,
    media_path: String,
    asset_id: String,
    copy_into_project: bool,
) -> Result<Value, String> {
    with_ws(&state, |ws| {
        let src = PathBuf::from(&media_path);
        let (actual_path, uri) =
            ovp_format::media_path::prepare_import(&ws.dir, &src, copy_into_project)?;
        let probed =
            ovp_media::probe_media_asset_with_progress(&actual_path, &uri, None, |percent| {
                let _ = app.emit("media.progress", percent);
            })?;
        ovp_format::media_path::approve_import(&ws.dir, &actual_path, &probed.asset.sha256)?;
        for (_, (hash, idx_doc)) in &probed.vfr_indices {
            fs::create_dir_all(ws.dir.join("timing"))
                .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
            fs::write(
                ws.dir.join("timing").join(format!("{hash}.json")),
                to_pretty_json(idx_doc)?,
            )
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        }
        let head = ws.host.snapshot(&ws.human, None, "main")?;
        let tx = Transaction {
            api_version: SCHEMA_VERSION.into(),
            project_id: head.project_id,
            branch_id: "main".into(),
            base_revision: head.revision,
            transaction_id: format!("import_{}_{}", asset_id, head.revision),
            description: format!("Import {}", probed.asset.name),
            operations: vec![Operation::AssetAdd {
                asset_id: asset_id.clone(),
                asset: probed.asset.clone(),
            }],
        };
        let rc = ws.host.commit_tx(&ws.human, &tx)?;
        Ok(json!({ "assetId": asset_id, "asset": probed.asset, "receipt": rc }))
    })
}

#[tauri::command]
async fn waveform_tiles(
    state: State<'_, AppState>,
    asset_id: String,
    stream_id: String,
    bins: Option<usize>,
) -> Result<WaveformTile, String> {
    let (proj, dir) = with_ws(&state, |ws| {
        Ok((ws.host.snapshot(&ws.human, None, "main")?, ws.dir.clone()))
    })?;
    tauri::async_runtime::spawn_blocking(move || -> OvpResult<_> {
        let asset = proj
            .assets
            .get(&asset_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("asset {asset_id}")))?;
        let Some(ovp_format::Stream::Audio {
            index, duration, ..
        }) = asset.streams.get(&stream_id)
        else {
            return Err(OvpError::new(
                ErrorCode::StreamType,
                "expected audio stream",
            ));
        };
        let path = ovp_format::media_path::verified(&dir, &asset.uri, &asset.sha256)?;
        ovp_media::waveform_file(&path, *index as i32, *duration, bins.unwrap_or(160))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err_str)
}

#[tauri::command]
async fn studio_request(
    state: State<'_, AppState>,
    body: Value,
    branch: String,
) -> Result<Value, String> {
    let (proj, dir) = with_ws(&state, |ws| {
        Ok((ws.host.snapshot(&ws.human, None, &branch)?, ws.dir.clone()))
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        ovp_plan::studio::request(&proj, &dir, &branch, &body).map_err(err_str)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn audio_summary(
    state: State<'_, AppState>,
    sequence_id: String,
    start_frame: i64,
    end_frame: i64,
    branch: Option<String>,
    revision: Option<i64>,
) -> Result<AudioAnalysis, String> {
    let (proj, dir) = with_ws(&state, |ws| {
        let snap = ws
            .host
            .snapshot(&ws.human, revision, branch.as_deref().unwrap_or("main"))?;
        Ok((snap, ws.dir.clone()))
    })?;
    use std::sync::atomic::Ordering;
    let generation = state.summary_generation.clone();
    let ticket = generation.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    tauri::async_runtime::spawn_blocking(move || -> OvpResult<_> {
        let seq = proj
            .sequences
            .get(&sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, &sequence_id))?;
        let fps = Rational::from_wire_positive(seq.fps)?;
        ovp_media::analyze_sequence_controlled(
            &proj,
            &sequence_id,
            frame_sample(start_frame, fps)?,
            frame_sample(end_frame, fps)?,
            &dir,
            || generation.load(Ordering::Relaxed) == ticket,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err_str)
}

// Open only the packaged manual. No client-controlled path or command.
#[tauri::command]
fn open_editor_help() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let (opener, manual) = (
        "explorer.exe",
        std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("Studio-Help.html"),
    );
    #[cfg(target_os = "linux")]
    let (opener, manual) = (
        "xdg-open",
        PathBuf::from("/usr/share/doc/ovp-studio/Studio-Help.html"),
    );
    #[cfg(target_os = "macos")]
    let (opener, manual) = (
        "open",
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../OVP-Developer-Kit-v5/Studio-Help.html"),
    );
    let path = if manual.is_file() {
        manual
    } else {
        PathBuf::from("https://themarco.github.io/OVP-Studio/manual/")
    };
    std::process::Command::new(opener)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preview_configure(
    window: WebviewWindow,
    state: State<'_, AppState>,
    mode: HostMode,
    rect: ViewerRect,
) -> Result<ViewerTelemetry, String> {
    #[cfg(not(target_os = "macos"))]
    {
        if mode != HostMode::Detached {
            return Err("Select the detached native monitor".into());
        }
        monitor::attach(window.app_handle())?;
    }
    let mut v_guard = state.viewer.lock().unwrap();
    if let Some(ref existing) = *v_guard {
        if existing.telemetry().host_mode == mode {
            existing.set_rect(rect);
            return Ok(existing.telemetry());
        }
    }
    #[cfg(target_os = "macos")]
    let ns_win = window.ns_window().unwrap_or(std::ptr::null_mut());
    #[cfg(not(target_os = "macos"))]
    let ns_win = {
        let _ = window;
        std::ptr::null_mut()
    };

    let viewer = unsafe { NativeViewer::attach(ns_win, mode, rect) };
    let tel = viewer.telemetry();
    *v_guard = Some(viewer);
    Ok(tel)
}

#[tauri::command]
fn preview_detach(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    monitor::detach(&app);
    *state.viewer.lock().unwrap() = None;
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RenderedFramePayload {
    width: u32,
    height: u32,
    frame: i64,
    revision: i64,
    frame_handle: Option<String>,
    after_handle: Option<String>,
    gpu_device: String,
    gpu_ms: f64,
    render_ms: f64,
    decoders: Vec<String>,
    zero_copy_frames: u64,
    presented_native: bool,
    generation: u64,
    warnings: Vec<String>,
}

#[tauri::command]
async fn preview_render_frame(
    app: AppHandle,
    sequence_id: String,
    frame: i64,
    branch: Option<String>,
    revision: Option<i64>,
    compare_proposal_id: Option<String>,
    present_native: Option<bool>,
    wipe_fraction: Option<f32>,
) -> Result<RenderedFramePayload, String> {
    // Decoding, GPU readback and image compression can take longer than a
    // display interval. Keep audio-clock queries and other commands responsive.
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        render_preview(
            &app,
            state,
            sequence_id,
            frame,
            branch,
            revision,
            compare_proposal_id,
            present_native,
            wipe_fraction,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

fn render_preview(
    app: &AppHandle,
    state: State<'_, AppState>,
    sequence_id: String,
    frame: i64,
    branch: Option<String>,
    revision: Option<i64>,
    compare_proposal_id: Option<String>,
    present_native: Option<bool>,
    wipe_fraction: Option<f32>,
) -> Result<RenderedFramePayload, String> {
    let started = std::time::Instant::now();
    let br = branch.as_deref().unwrap_or("main");
    let (proj, dir, proposal_after): (Arc<Project>, PathBuf, Option<Arc<Project>>) =
        with_ws(&state, |ws| {
            let snap = match revision {
                Some(r) => Arc::new(ws.host.snapshot(&ws.human, Some(r), br)?),
                None => ws.host.preview_head(&ws.human, br)?,
            };
            let after_proj = compare_proposal_id
                .as_deref()
                .map(|id| ws.host.preview_comparison(&ws.human, br, id, &snap))
                .transpose()?;
            Ok((snap, ws.dir.clone(), after_proj))
        })?;

    let mut r_guard = state.renderer.lock().unwrap();
    let renderer = ensure_renderer(&mut r_guard).map_err(err_str)?;

    renderer.prepare_timeline(&proj);
    let mut presented_native = false;
    let mut generation = 0u64;
    let mut native_warnings = Vec::new();
    if present_native.unwrap_or(false) {
        if let Some(ref viewer) = *state.viewer.lock().unwrap() {
            generation = viewer.bump_generation();
            #[cfg(not(target_os = "macos"))]
            {
                let seq = proj.sequences.get(&sequence_id).ok_or("Unknown sequence")?;
                let (w, h) = (seq.width as u32, seq.height as u32);
                let (mut rgba, extra) = renderer
                    .render_frame_rgba(&proj, &sequence_id, frame, &dir, true, None)
                    .map_err(err_str)?;
                native_warnings.extend(extra);
                if let Some(after) = &proposal_after {
                    let (other, extra) = renderer
                        .render_frame_rgba(after, &sequence_id, frame, &dir, true, None)
                        .map_err(err_str)?;
                    native_warnings.extend(extra);
                    let edge = (wipe_fraction.unwrap_or(0.5).clamp(0.0, 1.0) * w as f32).round()
                        as usize
                        * 4;
                    for (left, right) in rgba
                        .chunks_exact_mut(w as usize * 4)
                        .zip(other.chunks_exact(w as usize * 4))
                    {
                        left[edge..].copy_from_slice(&right[edge..]);
                    }
                }
                match monitor::present(app, w, h, rgba) {
                    Ok(()) => {
                        viewer.record_presented();
                        presented_native = true;
                    }
                    Err(e) => native_warnings.push(e),
                }
            }
            let ml = viewer.metal_layer_ptr();
            if !ml.is_null() {
                unsafe {
                    native_warnings = if let Some(after) = &proposal_after {
                        renderer.present_compare_to_metal_layer(
                            &proj,
                            after,
                            &sequence_id,
                            frame,
                            wipe_fraction.unwrap_or(0.5),
                            &dir,
                            ml,
                        )
                    } else {
                        renderer.present_frame_to_metal_layer(&proj, &sequence_id, frame, &dir, ml)
                    }
                    .map_err(err_str)?;
                }
                viewer.record_presented();
                presented_native = true;
            }
        }
    }

    let seq = proj.sequences.get(&sequence_id).ok_or("Unknown sequence")?;
    let (width, height) = (seq.width as u32, seq.height as u32);
    let mut warnings = native_warnings;
    let mut frame_handle = None;
    let mut after_handle = None;
    if !presented_native {
        let (handle, extra) = software_preview(&state, renderer, &proj, &sequence_id, frame, &dir)?;
        frame_handle = Some(handle);
        warnings.extend(extra);
        if let Some(after) = &proposal_after {
            let (handle, extra) =
                software_preview(&state, renderer, after, &sequence_id, frame, &dir)?;
            after_handle = Some(handle);
            warnings.extend(extra);
        }
    }

    let stats = renderer.gpu_stats();
    let _ = app.emit(
        "preview.presented",
        json!({ "frame": frame, "revision": proj.revision, "generation": generation, "gpuMs": stats.last_gpu_ms }),
    );

    Ok(RenderedFramePayload {
        width,
        height,
        frame,
        revision: proj.revision,
        frame_handle,
        after_handle,
        gpu_device: stats.device_name,
        gpu_ms: stats.last_gpu_ms,
        render_ms: started.elapsed().as_secs_f64() * 1000.0,
        decoders: renderer.frame_decoders().iter().cloned().collect(),
        zero_copy_frames: stats.zero_copy_cv_frames,
        presented_native,
        generation,
        warnings,
    })
}

#[tauri::command]
fn transport_poll(state: State<'_, AppState>) -> Value {
    match state.audio_clock.lock().unwrap().as_ref() {
        Some(clock) => {
            json!({"playing":clock.is_playing(),"positionSamples":clock.position_samples()})
        }
        None => json!({"playing":false,"positionSamples":0}),
    }
}

#[tauri::command]
fn transport_set(
    state: State<'_, AppState>,
    playing: bool,
    frame: i64,
    sequence_id: String,
    branch: Option<String>,
) -> Result<Value, String> {
    if !playing {
        state.audio_clock.lock().unwrap().take();
        return Ok(json!({"playing":false,"positionSamples":0}));
    }
    let (proj, dir) = with_ws(&state, |ws| {
        let snap = ws
            .host
            .snapshot(&ws.human, None, branch.as_deref().unwrap_or("main"))?;
        Ok((snap, ws.dir.clone()))
    })?;
    let seq = proj
        .sequences
        .get(&sequence_id)
        .ok_or_else(|| err_str(OvpError::new(ErrorCode::NotFound, &sequence_id)))?;
    let fps = Rational::from_wire_positive(seq.fps).map_err(err_str)?;
    let start_sample = frame_sample(frame, fps).map_err(err_str)?;

    let mut clk_guard = state.audio_clock.lock().unwrap();
    *clk_guard = None;
    if playing {
        *clk_guard = Some(
            ovp_media::SequencePlayback::start(proj, sequence_id, start_sample, dir)
                .map_err(err_str)?,
        );
    }
    if let Some(ref clk) = *clk_guard {
        return Ok(json!({
            "playing": clk.is_playing(),
            "positionSamples": clk.position_samples(),
            "sampleRate": clk.sample_rate(),
            "hardwareActive": clk.hardware_active(),
            "underruns": clk.underruns()
        }));
    }
    Ok(json!({ "playing": playing, "positionSamples": start_sample, "hardwareActive": false }))
}

#[tauri::command]
fn export_preflight(
    state: State<'_, AppState>,
    sequence_id: String,
    branch: Option<String>,
    revision: Option<i64>,
) -> Result<PreflightResult, String> {
    with_ws(&state, |ws| {
        let snap = ws
            .host
            .snapshot(&ws.human, revision, branch.as_deref().unwrap_or("main"))?;
        preflight_export(&snap, &sequence_id, &ws.dir)
    })
}

#[tauri::command]
fn job_cancel(state: State<'_, AppState>) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    state
        .export
        .fetch_update(SeqCst, SeqCst, |n| (n >= 0).then_some(-2))
        .is_ok()
}

#[tauri::command]
async fn job_submit(
    app: AppHandle,
    state: State<'_, AppState>,
    sequence_id: String,
    preset: ExportPreset,
    out_path: String,
    branch: Option<String>,
    revision: Option<i64>,
) -> Result<ExportReport, String> {
    let (proj, dir) = with_ws(&state, |ws| {
        ws.host.flush_pending()?;
        let snap = ws
            .host
            .snapshot(&ws.human, revision, branch.as_deref().unwrap_or("main"))?;
        Ok((snap, ws.dir.clone()))
    })?;
    use std::sync::atomic::Ordering::SeqCst;
    let progress = state.export.clone();
    progress
        .compare_exchange(-1, 0, SeqCst, SeqCst)
        .map_err(|_| "An export is already running".to_owned())?;
    let control = progress.clone();
    let events = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut renderer = SceneRenderer::new(true).map_err(err_str)?;
        renderer
            .export_controlled(
                &proj,
                &sequence_id,
                &dir,
                Path::new(&out_path),
                preset,
                |done, total| {
                    let percent = if total == 0 {
                        0
                    } else {
                        (100 * done / total) as i32
                    };
                    let last = control
                        .fetch_update(SeqCst, SeqCst, |n| (n >= 0).then_some(percent))
                        .map_err(|_| OvpError::new(ErrorCode::Cancelled, "Export cancelled"))?;
                    if last != percent {
                        let _ = events.emit("job.progress", json!({"percent":percent}));
                    }
                    Ok(())
                },
            )
            .map_err(err_str)
    })
    .await;
    progress.store(-1, SeqCst);
    let _ = app.emit(
        "job.completed",
        json!({"success": matches!(&result, Ok(Ok(_)))}),
    );
    result.map_err(|err| err.to_string())?
}

#[tauri::command]
async fn agent_requests(state: State<'_, AppState>) -> Result<Vec<Value>, String> {
    let bridge = state.bridge.clone()?;
    tauri::async_runtime::spawn_blocking(move || bridge.requests())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn agent_decide(
    state: State<'_, AppState>,
    id: String,
    allow: bool,
    minutes: i64,
) -> Result<bool, String> {
    let bridge = state.bridge.clone()?;
    // Probing and copying a media batch must never block the webview thread.
    tauri::async_runtime::spawn_blocking(move || bridge.decide(&id, allow, minutes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err_str)
}

#[tauri::command]
async fn agent_configure(
    state: State<'_, AppState>,
    client: String,
    install: bool,
) -> Result<bool, String> {
    state.bridge.as_ref().map_err(Clone::clone)?;
    tauri::async_runtime::spawn_blocking(move || ovp_mcp::install::configure(&client, install))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err_str)
}

#[tauri::command]
fn pairing_list_grants(state: State<'_, AppState>) -> Result<Vec<Value>, String> {
    with_ws(&state, |ws| ws.host.pairing_list())
}

#[tauri::command]
fn pairing_create_grant(
    state: State<'_, AppState>,
    actor: String,
    ttl_minutes: i64,
    capabilities: Option<Vec<Capability>>,
) -> Result<Value, String> {
    with_ws(&state, |ws| {
        let snap = ws.host.snapshot(&ws.human, None, "main")?;
        let mut grant = Grant::agent_default(&actor, &snap.project_id, ttl_minutes.clamp(5, 1440));
        if let Some(caps) = capabilities {
            // Never allow creating a CommitMain or ReviewDecide grant for an external agent through pairing!
            let filtered: BTreeSet<Capability> = caps
                .into_iter()
                .filter(|c| {
                    !matches!(
                        c,
                        Capability::CommitMain | Capability::ReviewDecide | Capability::Revert
                    )
                })
                .collect();
            grant.capabilities = filtered;
        }
        ws.host.begin_pairing(grant)
    })
}

#[tauri::command]
fn pairing_revoke_grant(state: State<'_, AppState>, pairing_id: String) -> Result<bool, String> {
    with_ws(&state, |ws| ws.host.unpair_id(&pairing_id))
}

#[tauri::command]
fn branch_stage_merge(
    state: State<'_, AppState>,
    branch_id: String,
    proposal_id: String,
) -> Result<Value, String> {
    with_ws(&state, |ws| {
        let staged = ws.host.branch_stage_merge(
            &ws.human,
            &branch_id,
            "main",
            BranchMergeMode::Squash,
            &proposal_id,
            &format!("run_{proposal_id}"),
        )?;
        Ok(serde_json::to_value(staged).unwrap())
    })
}

#[tauri::command]
fn interchange_export(
    state: State<'_, AppState>,
    sequence_id: String,
    format: String,
    out_path: String,
    branch: Option<String>,
) -> Result<Value, String> {
    with_ws(&state, |ws| {
        ws.host.flush_pending()?;
        let snap = ws
            .host
            .snapshot(&ws.human, None, branch.as_deref().unwrap_or("main"))?;
        let (text, report) = match format.as_str() {
            "fcpxml" => export_fcpxml(&snap, &sequence_id)?,
            "edl" => export_cmx3600_edl(&snap, &sequence_id)?,
            "aaf" => export_aaf_manifest(&snap, &sequence_id)?,
            "otio" => export_otio(&snap, &sequence_id)?,
            _ => {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "Unknown interchange format",
                ))
            }
        };
        ovp_io::write_interchange(std::path::Path::new(&out_path), &text)?;
        Ok(json!({ "outputPath": out_path, "lossReport": report }))
    })
}

#[tauri::command]
fn handoff_export(
    state: State<'_, AppState>,
    target: String,
    sequence_id: String,
    clip_id: String,
    frame: i64,
    branch: Option<String>,
) -> Result<Value, String> {
    let br = branch.unwrap_or_else(|| "main".into());
    let (proj, dir) = with_ws(&state, |ws| {
        ws.host.flush_pending()?;
        let snap = ws.host.snapshot(&ws.human, None, &br)?;
        Ok((snap, ws.dir.clone()))
    })?;
    let mut r_guard = state.renderer.lock().unwrap();
    let renderer = ensure_renderer(&mut r_guard).map_err(err_str)?;
    let req_id = format!("desk_{}_{}", target, uuid::Uuid::new_v4().simple());
    let res = if target == "audacity" {
        export_audacity_stem_handoff(
            &proj,
            &dir,
            renderer,
            &br,
            &sequence_id,
            &clip_id,
            &req_id,
            24000,
            24000,
        )
    } else {
        export_neuralchroma_plate_handoff(
            &proj,
            &dir,
            renderer,
            &br,
            &sequence_id,
            &clip_id,
            frame,
            &req_id,
        )
    };
    res.map(|v| serde_json::to_value(v).unwrap())
        .map_err(err_str)
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .register_uri_scheme_protocol("ovpframe", |context, request| {
            let state = context.app_handle().state::<AppState>();
            let id = request.uri().path().trim_start_matches('/');
            let frames = state.monitor.lock().unwrap();
            match frames.iter().find(|(key, _)| key == id) {
                Some((_, data)) => tauri::http::Response::builder()
                    .header("Content-Type", "image/png")
                    .header("Cache-Control", "no-store")
                    .body(data.clone())
                    .unwrap(),
                None => tauri::http::Response::builder()
                    .status(404)
                    .body(Vec::new())
                    .unwrap(),
            }
        })
        .setup(|app| {
            let _ = app.get_webview_window("main");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            inspector_registry,
            project_open,
            project_create,
            project_open_demo,
            project_snapshot,
            project_save,
            project_collect,
            clip_source_time,
            project_package_history,
            project_inspect,
            project_validate,
            project_commit,
            edit_compile,
            timeline_query,
            history_list,
            project_diff,
            history_restore,
            media_append,
            history_step,
            branch_create,
            branch_compare,
            branch_stage_merge,
            proposal_stage_simulated,
            proposal_list,
            proposal_transaction,
            proposal_review,
            proposal_decide,
            run_revert,
            history_storage,
            recover_folder,
            media_import,
            waveform_tiles,
            studio_request,
            audio_summary,
            preview_configure,
            open_editor_help,
            preview_detach,
            preview_render_frame,
            transport_poll,
            transport_set,
            export_preflight,
            job_submit,
            job_cancel,
            interchange_export,
            handoff_export,
            agent_requests,
            agent_decide,
            agent_configure,
            pairing_list_grants,
            pairing_create_grant,
            pairing_revoke_grant,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OVP Studio desktop application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_inspector_registry_parses_all_five_effects() {
        let v: Value = serde_json::from_str(INSPECTOR_REGISTRY_JSON).unwrap();
        let obj = v.as_object().unwrap();
        for fx in [
            "core.opacity",
            "color.exposure",
            "audio.gain",
            "core.transform",
            "core.crop",
        ] {
            assert!(
                obj.contains_key(fx),
                "missing inspector registry entry {fx}"
            );
        }
    }

    #[test]
    fn embedded_monitor_renders_demo_and_evicts_old_preview_frames() {
        let tmp = tempfile::TempDir::new().unwrap();
        let proj = create_demo_workspace(tmp.path()).unwrap();
        let host = SessionHost::open(
            ovp_session::journal_path(tmp.path()).unwrap(),
            Some(&proj),
            Some(tmp.path().join("project.json")),
        )
        .unwrap();
        let human = host.local_reviewer();
        let snap = host.snapshot(&human, None, "main").unwrap();
        let mut renderer = SceneRenderer::new(true).unwrap();
        let (png, w, h, _) = renderer
            .render_frame_png_bytes(&snap, "main", 24, tmp.path())
            .unwrap();
        assert!(png.len() > 2000, "rendered preview PNG must be non-empty");
        assert!(w >= 320 && h >= 180);
        let state = AppState::default();
        let (first, _) =
            software_preview(&state, &mut renderer, &snap, "main", 24, tmp.path()).unwrap();
        for frame in 25..31 {
            software_preview(&state, &mut renderer, &snap, "main", frame, tmp.path()).unwrap();
        }
        let monitor = state.monitor.lock().unwrap();
        assert_eq!(monitor.len(), 6);
        assert!(!monitor.iter().any(|(id, _)| *id == first));
        for (_, bytes) in monitor.iter() {
            assert_eq!(&bytes[1..4], b"PNG");
            assert!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()) <= 1280);
            assert!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()) <= 720);
        }
        drop(monitor);
        let aud = renderer
            .audio_summary(&snap, "main", 0, 240, tmp.path())
            .unwrap();
        assert!(aud.integrated_lufs.is_some());
    }
}
