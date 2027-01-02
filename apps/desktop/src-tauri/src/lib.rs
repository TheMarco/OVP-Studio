//! OVP Studio Desktop Backend (`Tauri 2`) — implements the V4 §2.4 desktop command surface,
//! native `CAMetalLayer` underlay/front/detached viewer hosting (`VIEW-001`),
//! CoreAudio CPAL master clock, Metal linear RGBA16F preview + before/after proposal compare,
//! and human-in-the-loop agent review/rebase/revert/branch/pairing flows.

// The Vulkan backend's nested wgpu types exceed rustc's default trait
// evaluation depth when checking Send/Sync for the async Tauri commands.
#![recursion_limit = "256"]

// Compile the portable surface on Mac too, to keep the shared path checked.
#[cfg(target_os = "linux")]
mod linux_microphone;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod monitor;

use ovp_audio::{write_wav_f32, AudioAnalysis, AudioBuffer48k, WaveformTile};
use ovp_format::{
    BlendSpace, Clip, ClipFades, ClipSource, ColorConfig, EditorialIntent, ErrorCode, OvpError,
    OvpResult, Project, Proposal, Receipt, ReviewResult, SdrView, Sequence, Track, TrackKind,
    TrackMix, Transaction,
};
use ovp_io::{export_aaf_manifest, export_cmx3600_edl, export_fcpxml, export_otio};
use ovp_media::probe_media_asset;
use ovp_plan::{
    preflight_export, proxy_path_for, ExportPreset, ExportReport, PreflightResult, SceneRenderer,
};
use ovp_session::{
    Capability, Grant, InspectResponse, SessionEvent, SessionHost, TimelineQueryResponse,
};
use ovp_store::{BranchMergeMode, DiffEntry};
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

mod projects;
use projects::{attach_workspace, with_ws, EditorState, OpenProjectResponse, OpenTabs};

struct AppState {
    bridge: Result<Arc<ovp_mcp::studio::Bridge>, String>,
    monitor: Mutex<std::collections::VecDeque<(String, Vec<u8>)>>,
    workspace: Mutex<OpenTabs>,
    focus: std::sync::atomic::AtomicU64,
    export: Arc<std::sync::atomic::AtomicI32>,
    summary_generation: Arc<std::sync::atomic::AtomicU64>,
    renderer: Mutex<Option<SceneRenderer>>,
    viewer: Mutex<Option<NativeViewer>>,
    audio_clock: Mutex<Option<ovp_media::SequencePlayback>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::with_bridge(
            ovp_mcp::studio::Bridge::start()
                .map(Arc::new)
                .map_err(err_str),
        )
    }
}

impl AppState {
    fn with_bridge(bridge: Result<Arc<ovp_mcp::studio::Bridge>, String>) -> Self {
        Self {
            bridge,
            monitor: Mutex::new(Default::default()),
            workspace: Mutex::new(OpenTabs::default()),
            focus: std::sync::atomic::AtomicU64::new(0),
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
    monitor_png(state, &pixels, dw, dh, warnings)
}

fn monitor_png(
    state: &AppState,
    pixels: &[u8],
    dw: u32,
    dh: u32,
    warnings: Vec<String>,
) -> Result<(String, Vec<String>), String> {
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, dw, dh);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(pixels).map_err(|e| e.to_string())?;
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let mut frames = state.monitor.lock().unwrap();
    if frames.len() >= 6 {
        frames.pop_front();
    }
    frames.push_back((id.clone(), png));
    Ok((id, warnings))
}

fn ensure_renderer<'a>(guard: &'a mut Option<SceneRenderer>) -> OvpResult<&'a mut SceneRenderer> {
    if guard.is_none() {
        *guard = Some(SceneRenderer::new(true)?);
    }
    Ok(guard.as_mut().unwrap())
}

#[tauri::command]
fn inspector_registry() -> Result<Value, String> {
    serde_json::from_str(INSPECTOR_REGISTRY_JSON)
        .map_err(|e| err_str(OvpError::new(ErrorCode::IoFailure, e.to_string())))
}

#[tauri::command]
async fn project_open(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
) -> Result<OpenProjectResponse, String> {
    let path = PathBuf::from(&dir);
    attach_workspace(&state, &app, path, None, false).map_err(err_str)
}

#[tauri::command]
async fn project_create(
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
    let proj = empty_project(name, fps_num, fps_den, width, height).map_err(err_str)?;
    ovp_session::create_project_directory(&path).map_err(err_str)?;
    attach_workspace(&state, &app, path, Some(&proj), false).map_err(err_str)
}

fn empty_project(
    name: String,
    fps_num: i64,
    fps_den: i64,
    width: i64,
    height: i64,
) -> OvpResult<Project> {
    let fps = Rational::new(fps_num as i128, fps_den as i128).and_then(|r| r.to_wire_nonneg())?;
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
    ovp_domain::validate::validate_project(&proj)?;
    Ok(proj)
}

fn create_demo_workspace(demo_dir: &Path) -> OvpResult<Project> {
    fs::create_dir(demo_dir.join("media"))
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
/// when the editor explicitly opens the demo.
#[tauri::command]
async fn project_open_demo(
    app: AppHandle,
    state: State<'_, AppState>,
    reset: Option<bool>,
) -> Result<OpenProjectResponse, String> {
    let demo_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("ovp-studio-demo-5");
    let reset = reset.unwrap_or(false);
    if reset {
        state
            .workspace
            .lock()
            .unwrap()
            .flush_demo(&demo_dir)
            .map_err(err_str)?;
    }
    ovp_session::open_demo(&demo_dir, reset, create_demo_workspace, |initial| {
        attach_workspace(&state, &app, demo_dir.clone(), initial, true)
    })
    .map_err(err_str)
}

#[tauri::command]
fn agent_original_access(
    state: EditorState<'_>,
    enabled: bool,
    viewed: Option<String>,
) -> Result<(), String> {
    with_ws(&state, |ws| {
        ws.agent.set_original_access(enabled, viewed.as_deref());
        Ok(())
    })
}

#[tauri::command]
fn project_snapshot(
    state: EditorState<'_>,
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
    state: EditorState<'_>,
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
fn project_collect(state: EditorState<'_>, out: String, history: bool) -> Result<Value, String> {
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
fn project_save(state: EditorState<'_>) -> Result<String, String> {
    with_ws(&state, |ws| {
        ws.host.flush_portable(ws.dir.join("project.json"))
    })
}

#[tauri::command]
fn project_inspect(
    app: AppHandle,
    state: EditorState<'_>,
    branch: Option<String>,
) -> Result<Value, String> {
    let info = with_ws(&state, |ws| {
        ws.host
            .editor_inspect(&ws.human, branch.as_deref().unwrap_or("main"))
    })?;
    if let Some(message) = info.get("warning") {
        let _ = app.emit(
            "session-warning",
            json!({"projectSession":state.session,"message":message}),
        );
    }
    Ok(info)
}

#[tauri::command]
fn project_validate(state: EditorState<'_>, transaction: Transaction) -> Result<Receipt, String> {
    let mut transaction = transaction;
    ovp_domain::validate::prepare_inspector_tx(&mut transaction);
    with_ws(&state, |ws| ws.host.validate_tx(&ws.human, &transaction))
}

#[tauri::command]
fn project_commit(state: EditorState<'_>, transaction: Transaction) -> Result<Receipt, String> {
    let mut transaction = transaction;
    ovp_domain::validate::prepare_inspector_tx(&mut transaction);
    with_ws(&state, |ws| ws.host.commit_tx(&ws.human, &transaction))
}

#[tauri::command]
fn edit_compile(
    state: EditorState<'_>,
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
    state: EditorState<'_>,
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
    state: EditorState<'_>,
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
    state: EditorState<'_>,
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
async fn proxy_generate(
    state: EditorState<'_>,
    branch: String,
    revision: i64,
    asset_id: String,
) -> Result<Value, String> {
    projects::workspace_worker(&state, move |host, human, dir| {
        let info = ovp_suite::media_import::generate_asset_proxy(
            &host,
            &human,
            &dir,
            &branch,
            Some(revision),
            &asset_id,
        )?;
        Ok(serde_json::to_value(info).unwrap())
    })
    .await
}

#[tauri::command]
fn proxy_status(state: EditorState<'_>, branch: String) -> Result<Value, String> {
    let use_proxies = state
        .state
        .renderer
        .lock()
        .unwrap()
        .as_ref()
        .map(|r| r.use_proxies())
        .unwrap_or(false);
    with_ws(&state, |ws| {
        let proj = ws.host.snapshot(&ws.human, None, &branch)?;
        let mut ready = BTreeMap::new();
        for (aid, asset) in &proj.assets {
            if asset
                .streams
                .values()
                .any(|s| matches!(s, ovp_format::Stream::Video { .. }))
            {
                ready.insert(
                    aid.clone(),
                    proxy_path_for(&ws.dir, &asset.sha256).is_file(),
                );
            }
        }
        Ok(json!({ "useProxies": use_proxies, "ready": ready }))
    })
}

#[tauri::command]
fn proxy_mode(state: EditorState<'_>, enabled: bool) -> Result<bool, String> {
    let mut guard = state.renderer.lock().unwrap();
    state.check()?;
    ensure_renderer(&mut guard)
        .map_err(err_str)?
        .set_use_proxies(enabled);
    Ok(enabled)
}

#[tauri::command]
fn media_append(
    state: EditorState<'_>,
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
    state: EditorState<'_>,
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
    state: EditorState<'_>,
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
async fn portrait_alternate(
    state: EditorState<'_>,
    branch: String,
    revision: i64,
    follow: bool,
) -> Result<Value, String> {
    projects::workspace_worker(&state, move |host, human, dir| {
        ovp_suite::portrait::create_alternate(&host, &human, &dir, &branch, revision, follow)
    })
    .await
}

#[tauri::command]
fn branch_create(
    state: EditorState<'_>,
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
    state: EditorState<'_>,
    branch_id: String,
    target_branch: Option<String>,
) -> Result<Value, String> {
    with_ws(&state, |ws| {
        ws.host.editor_branch_compare(
            &ws.human,
            &branch_id,
            target_branch.as_deref().unwrap_or("main"),
        )
    })
}

#[tauri::command]
fn proposal_stage_simulated(
    state: EditorState<'_>,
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
fn proposal_list(state: EditorState<'_>, branch: Option<String>) -> Result<Vec<Proposal>, String> {
    with_ws(&state, |ws| {
        ws.host
            .list_proposals(&ws.human, branch.as_deref().unwrap_or("main"))
    })
}

#[tauri::command]
fn proposal_transaction(
    state: EditorState<'_>,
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
fn proposal_review(state: EditorState<'_>, proposal_id: String) -> Result<ReviewResult, String> {
    with_ws(&state, |ws| {
        ws.host.review_proposal(&ws.human, &proposal_id)
    })
}

#[tauri::command]
fn proposal_preview_cut(
    state: EditorState<'_>,
    proposal_id: String,
    expected_revision: i64,
    review_digest: String,
) -> Result<String, String> {
    with_ws(&state, |ws| {
        ws.host
            .preview_proposal_cut(&ws.human, &proposal_id, expected_revision, &review_digest)
    })
}

#[tauri::command]
fn proposal_decide(
    state: EditorState<'_>,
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
    state: EditorState<'_>,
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
async fn history_storage(state: EditorState<'_>, archive: bool) -> Result<Option<String>, String> {
    let host = with_ws(&state, |ws| Ok((ws.host.clone(), ws.human.clone())))?;
    tauri::async_runtime::spawn_blocking(move || {
        host.0.choose_storage(&host.1, archive).map_err(err_str)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn recover_folder(
    state: EditorState<'_>,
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
    state: EditorState<'_>,
    media_path: String,
    asset_id: String,
    copy_into_project: bool,
    branch: Option<String>,
) -> Result<Value, String> {
    with_ws(&state, |ws| {
        ovp_suite::media_import::import_media_on_branch(
            &ws.host,
            &ws.human,
            branch.as_deref().unwrap_or("main"),
            &ws.dir,
            Path::new(&media_path),
            &asset_id,
            copy_into_project,
            |percent| {
                let _ = app.emit(
                    "media-progress",
                    json!({"projectSession":state.session, "percent":percent}),
                );
            },
        )
    })
}

#[tauri::command]
async fn voiceover_import(
    state: EditorState<'_>,
    branch: String,
    revision: i64,
    wav: String,
) -> Result<Value, String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::io::Write;
    if wav.len() > 77_000_000 {
        return Err("Take exceeds ten minutes".into());
    }
    let bytes = STANDARD.decode(wav).map_err(|e| e.to_string())?;
    if bytes.len() <= 44
        || bytes.len() % 2 != 0
        || &bytes[..4] != b"RIFF"
        || &bytes[8..16] != b"WAVEfmt "
        || &bytes[20..24] != [1, 0, 1, 0]
        || bytes[24..28] != 48000u32.to_le_bytes()
        || &bytes[34..40] != b"\x10\0data"
        || bytes[40..44] != ((bytes.len() - 44) as u32).to_le_bytes()
    {
        return Err("Invalid voice recording".into());
    }
    let id = format!("voice_{}", uuid::Uuid::new_v4().simple());
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = dir.path().join(format!("{id}.wav"));
    std::fs::File::create(&path)
        .and_then(|mut f| f.write_all(&bytes))
        .map_err(|e| e.to_string())?;
    with_ws(&state, |ws| {
        let p = ws.host.snapshot(&ws.human, None, &branch)?;
        if p.revision != revision {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "The timeline changed. Retry to add this take.",
            ));
        }
        ovp_suite::media_import::import_media_on_branch(
            &ws.host,
            &ws.human,
            &branch,
            &ws.dir,
            &path,
            &id,
            true,
            |_| {},
        )
    })
}

#[tauri::command]
async fn waveform_tiles(
    state: EditorState<'_>,
    asset_id: String,
    stream_id: String,
    bins: Option<usize>,
    branch: Option<String>,
) -> Result<WaveformTile, String> {
    let (proj, dir) = with_ws(&state, |ws| {
        Ok((
            ws.host
                .snapshot(&ws.human, None, branch.as_deref().unwrap_or("main"))?,
            ws.dir.clone(),
        ))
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

/// Only write to a destination chosen in the native save dialog.
// The native save dialog has already confirmed replacement. Publish only a
// fully written file, keeping the previous export on write or sync failure.
fn save_confirmed_file(path: &std::path::Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing destination folder"))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data.as_ref())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[test]
fn sidecar_replace_existing_captions_and_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    for ext in ["srt", "vtt", "json"] {
        let path = dir.path().join(format!("timeline.{ext}"));
        save_confirmed_file(&path, "previous longer contents").unwrap();
        save_confirmed_file(&path, "new").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new");
    }
    assert!(save_confirmed_file(dir.path(), "bad destination").is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
}

// MediaRecorder output may be recoverable by another decoder. Preserve the
// exact bytes, including the container, even when Web Audio rejects the take.
fn original_take(url: &str) -> Result<(&'static str, Vec<u8>), String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let (mime, payload) = url
        .strip_prefix("data:")
        .and_then(|v| v.rsplit_once(";base64,"))
        .ok_or("Invalid recording data")?;
    if payload.is_empty() || payload.len() > 256 * 1024 * 1024 {
        return Err("Unsupported recording size".into());
    }
    let ext = match mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "audio/webm" | "video/webm" => "webm",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "video/mp4" => "mp4",
        "audio/mpeg" => "mp3",
        "audio/aac" => "aac",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        _ => "bin",
    };
    Ok((ext, STANDARD.decode(payload).map_err(|e| e.to_string())?))
}

#[test]
fn original_take_preserves_undecodable_recorder_bytes() {
    let (ext, bytes) = original_take("data:audio/webm;codecs=opus;base64,AP9XPg==").unwrap();
    assert_eq!(ext, "webm");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("take.{ext}"));
    save_confirmed_file(&path, bytes).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), [0, 255, 87, 62]);
    assert_eq!(
        original_take("data:audio/mp4;codecs=mp4a.40.2;base64,AA==")
            .unwrap()
            .0,
        "m4a"
    );
    assert_eq!(
        original_take("data:audio/unknown;base64,AA==").unwrap().0,
        "bin"
    );
    for invalid in ["", "data:audio/webm;base64,", "data:audio/webm;base64,!"] {
        assert!(original_take(invalid).is_err());
    }
}

#[tauri::command]
async fn save_original_take(
    app: AppHandle,
    state: EditorState<'_>,
    data_url: String,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;
    let (host, dir) = with_ws(&state, |ws| Ok((ws.host.clone(), ws.dir.clone())))?;
    tauri::async_runtime::spawn_blocking(move || {
        let (ext, bytes) = original_take(&data_url)?;
        let Some(file) = app
            .dialog()
            .file()
            .add_filter("Original recording", &[ext])
            .set_file_name(format!("voiceover.{ext}"))
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = file.into_path().map_err(|e| e.to_string())?;
        if !path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(ext))
        {
            return Err(format!("Choose a .{ext} file"));
        }
        host.protect_retained_inputs(&dir, &path).map_err(err_str)?;
        save_confirmed_file(&path, &bytes).map_err(|e| e.to_string())?;
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_sidecar(app: AppHandle, text: String, format: String) -> Result<(), String> {
    use tauri_plugin_dialog::DialogExt;
    if !matches!(
        format.as_str(),
        "srt" | "vtt" | "ttml" | "scc" | "mcc" | "txt" | "json"
    ) || text.len() > 16 * 1024 * 1024
    {
        return Err("Unsupported sidecar type or size".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let path = app
            .dialog()
            .file()
            .add_filter("Sidecar", &[&format])
            .set_file_name(format!("timeline.{format}"))
            .blocking_save_file()
            .ok_or_else(|| "Save cancelled".to_string())?
            .into_path()
            .map_err(|e| e.to_string())?;
        if path.extension().and_then(|s| s.to_str()) != Some(&format) {
            return Err(format!("Choose a .{format} file"));
        }
        save_confirmed_file(&path, &text).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn print_output(
    app: AppHandle,
    state: EditorState<'_>,
    branch: String,
    revision: i64,
    kind: String,
    id: String,
    at: i64,
) -> Result<Value, String> {
    use tauri_plugin_dialog::DialogExt;
    let (p, dir, host) = with_ws(&state, |ws| {
        Ok((
            ws.host.snapshot(&ws.human, Some(revision), &branch)?,
            ws.dir.clone(),
            ws.host.clone(),
        ))
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        let ext = if kind == "still" { "png" } else { "wav" };
        let file = app
            .dialog()
            .file()
            .add_filter("Output", &[ext])
            .set_file_name(format!("{kind}-r{revision}.{ext}"))
            .blocking_save_file()
            .ok_or_else(|| "Save cancelled".to_string())?
            .into_path()
            .map_err(|e| e.to_string())?;
        ovp_plan::print_output(&p, &dir, &file, &kind, &id, at, || {
            host.protect_retained_inputs(&dir, &file)
        })
        .map_err(err_str)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn studio_request(
    state: EditorState<'_>,
    body: Value,
    branch: String,
) -> Result<Value, String> {
    if body["action"] == "collaboration" {
        return with_ws(&state, |ws| {
            ws.host.collaboration_request(&ws.human, &branch, &body)
        });
    }
    if body["action"] == "previewRange" {
        let (p, dir, playback) = with_ws(&state, |ws| {
            Ok((
                ws.host.preview_head(&ws.human, &branch)?,
                ws.dir.clone(),
                ws.agent.playback.clone(),
            ))
        })?;
        return tauri::async_runtime::spawn_blocking(move || {
            playback
                .request(p, &dir, &branch, &body, None)
                .map_err(err_str)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    if body["action"] == "clipUsage" {
        return with_ws(&state, |ws| {
            ws.host.clip_usage(
                &ws.human,
                &branch,
                body["assetId"].as_str().unwrap_or_default(),
            )
        });
    }
    let (proj, dir, copy) = with_ws(&state, |ws| {
        let copy = body["copyRevision"]
            .as_i64()
            .map(|r| ws.host.snapshot(&ws.human, Some(r), &branch))
            .transpose()?;
        Ok((
            ws.host.snapshot(&ws.human, None, &branch)?,
            ws.dir.clone(),
            copy,
        ))
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        ovp_plan::studio::request_with_clipboard(&proj, &dir, &branch, &body, copy.as_ref())
            .map_err(err_str)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn audio_summary(
    state: EditorState<'_>,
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

// The caller can only name a link from the bundled credits. Never pass
// a client-supplied path or URL directly to the platform opener.
fn studio_link(key: &str) -> Result<String, String> {
    let credits: Value = serde_json::from_str(include_str!("../../../StudioCredits.json"))
        .map_err(|error| error.to_string())?;
    credits["links"][key]
        .as_str()
        .filter(|url| url.starts_with("https://"))
        .map(str::to_owned)
        .ok_or_else(|| "Unknown OVP Studio link".to_string())
}

#[tauri::command]
fn open_studio_link(link: &str) -> Result<(), String> {
    open_document(studio_link(link)?)
}

// Help stays separate from studio_request and all project state. Inference
// and file operations must not block playback or delivery of a cancel request.
#[tauri::command]
async fn hub_help(window: tauri::WebviewWindow, request: serde_json::Value) -> Result<serde_json::Value, String> {
    neural_hub::check(&window)?;
    neural_hub::help(request).await
}

#[tauri::command]
async fn help_request(request: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || ovp_help::request(&request))
        .await
        .map_err(|_| "The help worker stopped.".to_owned())?
}

// The Debian app lives in /usr/bin. A per-user Hub installation has its
// own bin and share directories, even when a standalone copy is installed.
#[cfg(any(target_os = "linux", test))]
fn linux_editor_manual(editor: &std::path::Path) -> Option<PathBuf> {
    let bin = editor.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    Some(bin.parent()?.join("share/doc/ovp-studio/Studio-Help.html"))
}

#[tauri::command]
fn open_editor_help() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let manual = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("Studio-Help.html");
    #[cfg(target_os = "linux")]
    let manual = std::env::current_exe()
        .ok()
        .and_then(|editor| linux_editor_manual(&editor))
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    let manual = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../OVP-Developer-Kit-v5/Studio-Help.html");
    if manual.is_file() {
        open_document(manual)
    } else {
        open_document("https://themarco.github.io/OVP-Studio/manual/")
    }
}

fn open_document(path: impl AsRef<std::ffi::OsStr>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let opener = "explorer.exe";
    #[cfg(target_os = "linux")]
    let opener = "xdg-open";
    #[cfg(target_os = "macos")]
    let opener = "open";
    std::process::Command::new(opener)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preview_configure(
    window: WebviewWindow,
    state: EditorState<'_>,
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
    state.check()?;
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
fn preview_detach(app: AppHandle, state: EditorState<'_>) -> Result<(), String> {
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
    project_session: u64,
    sequence_id: String,
    frame: i64,
    branch: Option<String>,
    revision: Option<i64>,
    compare_proposal_id: Option<String>,
    present_native: Option<bool>,
    playing: Option<bool>,
    wipe_fraction: Option<f32>,
) -> Result<RenderedFramePayload, String> {
    // Decoding, GPU readback and image compression can take longer than a
    // display interval. Keep audio-clock queries and other commands responsive.
    tauri::async_runtime::spawn_blocking(move || {
        let state = EditorState {
            state: app.state::<AppState>().inner(),
            session: project_session,
        };
        render_preview(
            &app,
            state,
            sequence_id,
            frame,
            branch,
            revision,
            compare_proposal_id,
            present_native,
            playing.unwrap_or(false),
            wipe_fraction,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

fn render_preview(
    app: &AppHandle,
    state: EditorState<'_>,
    sequence_id: String,
    frame: i64,
    branch: Option<String>,
    revision: Option<i64>,
    compare_proposal_id: Option<String>,
    present_native: Option<bool>,
    playing: bool,
    wipe_fraction: Option<f32>,
) -> Result<RenderedFramePayload, String> {
    let started = std::time::Instant::now();
    let br = branch.as_deref().unwrap_or("main");
    let (proj, dir, proposal_after, playback) = with_ws(&state, |ws| {
        let snap = match revision {
            Some(r) => Arc::new(ws.host.snapshot(&ws.human, Some(r), br)?),
            None => ws.host.preview_head(&ws.human, br)?,
        };
        let after_proj = compare_proposal_id
            .as_deref()
            .map(|id| ws.host.preview_comparison(&ws.human, br, id, &snap))
            .transpose()?;
        Ok((snap, ws.dir.clone(), after_proj, ws.agent.playback.clone()))
    })?;

    let mut r_guard = state.renderer.lock().unwrap();
    state.check()?;
    let renderer = ensure_renderer(&mut r_guard).map_err(err_str)?;

    renderer.prepare_timeline(&proj);
    let mut cached = if playing && proposal_after.is_none() && revision.is_none() {
        playback.lookup(&proj, &dir, br, &sequence_id, frame)
    } else {
        None
    };
    let mut presented_native = false;
    let mut generation = 0u64;
    let mut native_warnings = Vec::new();
    if present_native.unwrap_or(false) {
        if let Some(ref viewer) = *state.viewer.lock().unwrap() {
            generation = viewer.bump_generation();
            #[cfg(not(target_os = "macos"))]
            {
                let (rgba, w, h, extra) = if let Some(after) = &proposal_after {
                    renderer
                        .render_comparison_rgba(
                            &proj,
                            after,
                            &sequence_id,
                            frame,
                            wipe_fraction.unwrap_or(0.5),
                            &dir,
                        )
                        .map_err(err_str)?
                } else if let Some(hit) = cached.take() {
                    (hit.rgba, hit.width, hit.height, hit.warnings)
                } else {
                    let seq = proj.sequences.get(&sequence_id).ok_or("Unknown sequence")?;
                    let (rgba, warnings) = renderer
                        .render_frame_rgba(&proj, &sequence_id, frame, &dir, true, None)
                        .map_err(err_str)?;
                    (rgba, seq.width as u32, seq.height as u32, warnings)
                };
                native_warnings.extend(extra);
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
                    } else if let Some(hit) = cached.take() {
                        renderer
                            .present_preview(&proj, &hit, ml)
                            .map(|_| hit.warnings)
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
        let (handle, extra) = if let Some(hit) = cached.take() {
            monitor_png(&state, &hit.rgba, hit.width, hit.height, hit.warnings)?
        } else {
            software_preview(&state, renderer, &proj, &sequence_id, frame, &dir)?
        };
        frame_handle = Some(handle);
        warnings.extend(extra);
        if let Some(after) = &proposal_after {
            let target = after
                .sequences
                .get(&sequence_id)
                .ok_or("Unknown sequence")?;
            let after_frame =
                ovp_plan::comparison_frame(frame, seq.fps, target.fps).map_err(err_str)?;
            let (handle, extra) =
                software_preview(&state, renderer, after, &sequence_id, after_frame, &dir)?;
            after_handle = Some(handle);
            warnings.extend(extra);
        }
    }

    let stats = renderer.gpu_stats();
    let _ = app.emit(
        "preview-presented",
        json!({ "projectSession": state.session, "frame": frame, "revision": proj.revision, "generation": generation, "gpuMs": stats.last_gpu_ms }),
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
fn transport_poll(state: EditorState<'_>) -> Value {
    match state.audio_clock.lock().unwrap().as_ref() {
        Some(clock) => {
            json!({"playing":clock.is_playing(),"positionSamples":clock.position_samples()})
        }
        None => json!({"playing":false,"positionSamples":0}),
    }
}

#[tauri::command]
fn transport_set(
    state: EditorState<'_>,
    playing: bool,
    frame: i64,
    sequence_id: String,
    branch: Option<String>,
) -> Result<Value, String> {
    if !playing {
        let mut clock = state.audio_clock.lock().unwrap();
        state.check()?;
        clock.take();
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
    state.check()?;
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

// The queued path may have acquired a new master after the original
// save dialog. Recheck the directory entry, including dangling symlinks.
fn occupied_destination(path: &std::path::Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Could not check the export destination. {e}")),
    }
}

#[tauri::command]
fn delivery_output_occupied(_state: EditorState<'_>, path: String) -> Result<bool, String> {
    occupied_destination(std::path::Path::new(&path))
}

#[test]
fn queued_path_can_acquire_a_new_master_before_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("master.mov");
    assert!(!occupied_destination(&out).unwrap());
    std::fs::write(&out, "newer render").unwrap();
    assert!(occupied_destination(&out).unwrap());
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "newer render");
}

#[tauri::command]
fn export_preflight(
    state: EditorState<'_>,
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
fn job_cancel(state: EditorState<'_>) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    state
        .export
        .fetch_update(SeqCst, SeqCst, |n| (n >= 0).then_some(-2))
        .is_ok()
}

#[tauri::command]
async fn job_audio(
    state: EditorState<'_>,
    branch: String,
    revision: i64,
    kind: String,
    id: String,
    out_path: String,
) -> Result<Value, String> {
    use std::sync::atomic::Ordering::SeqCst;
    if !matches!(kind.as_str(), "bus" | "mix" | "track" | "musicEffects") {
        return Err("Unknown WAV delivery".into());
    }
    let (project, dir, host) = with_ws(&state, |ws| {
        ws.host.flush_pending()?;
        Ok((
            ws.host.snapshot(&ws.human, Some(revision), &branch)?,
            ws.dir.clone(),
            ws.host.clone(),
        ))
    })?;
    let control = state.export.clone();
    control
        .compare_exchange(-1, 0, SeqCst, SeqCst)
        .map_err(|_| "An export is already running".to_string())?;
    let progress = control.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let file = Path::new(&out_path);
        ovp_plan::print_output(&project, &dir, file, &kind, &id, 0, || {
            if control.load(SeqCst) < 0 {
                return Err(OvpError::new(ErrorCode::Cancelled, "Export cancelled"));
            }
            host.protect_retained_inputs(&dir, file)
        })
        .map_err(err_str)
    })
    .await;
    progress.store(-1, SeqCst);
    result.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn job_submit(
    app: AppHandle,
    state: EditorState<'_>,
    sequence_id: String,
    preset: ExportPreset,
    out_path: String,
    branch: Option<String>,
    revision: Option<i64>,
    range: Option<(i64, i64)>,
) -> Result<ExportReport, String> {
    let (proj, dir, host) = with_ws(&state, |ws| {
        ws.host.flush_pending()?;
        let snap = ws
            .host
            .snapshot(&ws.human, revision, branch.as_deref().unwrap_or("main"))?;
        Ok((snap, ws.dir.clone(), ws.host.clone()))
    })?;
    use std::sync::atomic::Ordering::SeqCst;
    let progress = state.export.clone();
    progress
        .compare_exchange(-1, 0, SeqCst, SeqCst)
        .map_err(|_| "An export is already running".to_owned())?;
    let control = progress.clone();
    let events = app.clone();
    let session = state.session;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut renderer = SceneRenderer::new(true).map_err(err_str)?;
        renderer
            .export_range(
                &proj,
                &sequence_id,
                &dir,
                Path::new(&out_path),
                preset,
                range,
                |done, total| {
                    if done == total {
                        host.protect_retained_inputs(&dir, Path::new(&out_path))?;
                    }
                    let percent = if total == 0 {
                        0
                    } else {
                        (100 * done / total) as i32
                    };
                    let last = control
                        .fetch_update(SeqCst, SeqCst, |n| (n >= 0).then_some(percent))
                        .map_err(|_| OvpError::new(ErrorCode::Cancelled, "Export cancelled"))?;
                    if last != percent {
                        let _ = events.emit(
                            "job-progress",
                            json!({"projectSession":session, "percent":percent}),
                        );
                    }
                    Ok(())
                },
            )
            .map_err(err_str)
    })
    .await;
    progress.store(-1, SeqCst);
    let _ = app.emit(
        "job-completed",
        json!({"projectSession":session,"success": matches!(&result, Ok(Ok(_)))}),
    );
    result.map_err(|err| err.to_string())?
}

#[tauri::command]
async fn agent_requests(state: EditorState<'_>) -> Result<Value, String> {
    let bridge = state.bridge.clone()?;
    tauri::async_runtime::spawn_blocking(move || bridge.inbox())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn agent_media_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Choose a media folder for this agent")
            .blocking_pick_folder()
            .map(|folder| {
                folder
                    .into_path()
                    .map_err(|err| err.to_string())
                    .and_then(|path| {
                        path.into_os_string()
                            .into_string()
                            .map_err(|_| "Choose a folder with a Unicode name.".to_owned())
                    })
            })
            .transpose()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn agent_decide(
    state: EditorState<'_>,
    id: String,
    allow: bool,
    minutes: i64,
    mode: Option<String>,
    media_folder: Option<String>,
) -> Result<bool, String> {
    let bridge = state.bridge.clone()?;
    // Probing and copying a media batch must never block the webview thread.
    tauri::async_runtime::spawn_blocking(move || {
        if allow && !id.starts_with("import_") {
            bridge.allow(
                &id,
                minutes,
                mode.as_deref().unwrap_or("supervised"),
                media_folder.as_deref(),
            )
        } else {
            bridge.decide(&id, allow, minutes)
        }
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err_str)
}

#[tauri::command]
async fn agent_configure(
    state: EditorState<'_>,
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
fn pairing_list_grants(state: EditorState<'_>) -> Result<Vec<Value>, String> {
    with_ws(&state, |ws| ws.host.pairing_list())
}

#[tauri::command]
fn pairing_create_grant(
    state: EditorState<'_>,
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
fn pairing_revoke_grant(state: EditorState<'_>, pairing_id: String) -> Result<bool, String> {
    with_ws(&state, |ws| ws.host.unpair_id(&pairing_id))
}

#[tauri::command]
fn branch_stage_merge(
    state: EditorState<'_>,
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
    state: EditorState<'_>,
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
        ws.host
            .protect_retained_inputs(&ws.dir, Path::new(&out_path))?;
        ovp_format::media_path::check_output(&ws.dir, &snap, Path::new(&out_path))?;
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
    state: EditorState<'_>,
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
    state.check()?;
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
    neural_hub::check_connection_argument();
    #[cfg(neural_hub)]
    {
        // The registered editor owns Hub access. The stdio relay stays unprivileged.
        unsafe extern "C" {
            fn hub_agent_call(input: *const std::ffi::c_char) -> *mut std::ffi::c_char;
            fn hub_string_free(reply: *mut std::ffi::c_char);
            fn hub_intake(id: *const std::ffi::c_char, receipt: *const std::ffi::c_char) -> bool;
        }
        unsafe { ovp_mcp::studio::hub::install(hub_agent_call, hub_string_free, hub_intake) }
    }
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
            #[cfg(target_os = "linux")]
            if let Some(main) = app.get_webview_window("main") {
                main.with_webview(|webview| linux_microphone::install(&webview.inner()))?;
            }
            #[cfg(not(target_os = "linux"))]
            let _ = app;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            inspector_registry,
            projects::project_focus,
            projects::launch_demo,
            project_open,
            project_create,
            project_open_demo,
            agent_original_access,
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
            portrait_alternate,
            branch_compare,
            branch_stage_merge,
            proposal_stage_simulated,
            proposal_list,
            proposal_transaction,
            proposal_review,
            proposal_decide,
            proposal_preview_cut,
            run_revert,
            history_storage,
            recover_folder,
            proxy_generate,
            proxy_mode,
            proxy_status,
            neural_hub::hub_connections,
            hub_receive,
            hub_import,
            media_import,
            voiceover_import,
            save_original_take,
            waveform_tiles,
            print_output,
            save_sidecar,
            studio_request,
            audio_summary,
            preview_configure,
            open_editor_help,
            help_request,
            hub_help,
            open_studio_link,
            preview_detach,
            preview_render_frame,
            transport_poll,
            transport_set,
            export_preflight,
            delivery_output_occupied,
            job_submit,
            job_audio,
            job_cancel,
            interchange_export,
            handoff_export,
            agent_requests,
            agent_decide,
            agent_media_folder,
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
    fn linux_help_belongs_to_the_running_editor() {
        for root in ["/usr", "/home/example/.local/share/NeuralHub/packages/ovp-123"] {
            let prefix = PathBuf::from(root);
            assert_eq!(
                linux_editor_manual(&prefix.join("bin/ovp-desktop")),
                Some(prefix.join("share/doc/ovp-studio/Studio-Help.html"))
            );
        }
        assert!(linux_editor_manual(&PathBuf::from("/tmp/ovp-desktop")).is_none());
    }

    #[test]
    fn help_is_standalone() {
        let ask = r#"{"action":"ask","question":{"text":"How do I split a clip?"}}"#;
        let answer = tauri::async_runtime::block_on(help_request(ask.to_owned())).unwrap();
        assert_eq!(answer["source"]["id"], "keys");
        assert!(
            tauri::async_runtime::block_on(help_request(r#"{"action":"commit"}"#.to_owned()))
                .is_err()
        );
    }

    #[test]
    fn about_links_are_limited_to_the_bundled_credits() {
        for link in ["website", "source", "notices", "profile", "social"] {
            assert!(studio_link(link).is_ok());
        }
        for input in [
            "https://example.com",
            "../manual.html",
            "website?next=elsewhere",
        ] {
            assert!(studio_link(input).is_err());
        }
    }

    #[test]
    fn grade_controls_match_the_parameters_accepted_by_the_editor() {
        let registry = inspector_registry().unwrap();
        let grade = &registry["color.grade"];
        let controls = grade["controls"].as_object().unwrap();
        let keys = ovp_domain::builtin_param_keys("color.grade").unwrap();
        assert_eq!(controls.len(), keys.len());
        for &key in keys {
            let spec = &controls[key];
            let (min, max) = ovp_domain::param_spec("color.grade", key).unwrap();
            assert_eq!(spec["min"].as_f64(), Some(min), "{key}");
            assert_eq!(spec["max"].as_f64(), Some(max), "{key}");
            let neutral = if key.starts_with("lift") || matches!(key, "temp" | "tint") {
                0.0
            } else {
                1.0
            };
            assert_eq!(spec["default"].as_f64(), Some(neutral), "{key}");
        }
    }

    #[test]
    fn bundled_inspector_registry_parses_core_effects() {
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

mod neural_hub;

struct HubMedia {
    session: u64, branch: String, revision: i64, path: std::path::PathBuf, id: String,
}
static HUB_MEDIA: std::sync::Mutex<Option<HubMedia>> = std::sync::Mutex::new(None);

#[tauri::command]
async fn hub_receive(window: tauri::WebviewWindow, state: EditorState<'_>, existing: bool,
                     branch: String, revision: i64) -> Result<Value,String> {
    neural_hub::check(&window)?;
    let item = neural_hub::compose("video.mp4.v1,image.png.v1,audio.wav.v1",existing).await?;
    let path = std::path::PathBuf::from(item["path"].as_str().ok_or("Missing result")?);
    let id = item["id"].as_str().ok_or("Missing offer")?.to_string();
    state.check()?;
    let preview = json!({"offer":id,"media":item["output"]});
    *HUB_MEDIA.lock().map_err(|_| "Review unavailable")? = Some(HubMedia {
        session:state.session, branch, revision, path, id,
    });
    Ok(preview)
}

#[tauri::command]
async fn hub_import(window: tauri::WebviewWindow, state: EditorState<'_>, offer: String,
                    branch: String, revision: i64) -> Result<Value,String> {
    neural_hub::check(&window)?;
    neural_hub::intake(offer.clone(), None).await?;
    state.check()?;
    let result = {
        let mut lock = HUB_MEDIA.lock().map_err(|_| "Review unavailable")?;
        let item = lock.as_ref().filter(|i| i.session == state.session && i.branch == branch
            && i.revision == revision && i.id == offer).ok_or("This offer no longer matches the open cut.")?;
        let result = with_ws(&state, |ws| {
            let p = ws.host.snapshot(&ws.human, None, &branch)?;
            if p.revision != revision {
                return Err(OvpError::new(ErrorCode::InvalidInput, "The cut changed. Review the asset again."));
            }
            let asset_id = format!("hub_{}", item.id);
            if p.assets.contains_key(&asset_id) { return Ok(json!({"assetId":asset_id,"replayed":true})); }
            ovp_suite::media_import::import_media_on_branch(&ws.host,&ws.human,&branch,&ws.dir,
                &item.path,&asset_id,true,|_|{})
        })?;
        lock.take();
        result
    };
    let transaction = result["receipt"]["transactionId"].as_str()
        .or_else(|| result["assetId"].as_str()).ok_or("Missing local import receipt")?;
    let mut result = result.clone();
    result["acknowledged"] = json!(neural_hub::intake(offer, Some(transaction.to_owned())).await.is_ok());
    Ok(result)
}
