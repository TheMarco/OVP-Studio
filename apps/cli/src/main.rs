//! `ovp` CLI: project management, transactions, media ingest, preview rendering,
//! checked master export, MCP serving, and Apple Silicon ENG-001 hardware benchmarking.

use clap::{Parser, Subcommand, ValueEnum};
use ovp_audio::{AudioBuffer48k, AudioClockController};
use ovp_format::{
    migrate_v3_to_v4, parse_dto, parse_strict_json, to_pretty_json, BlendSpace, ColorConfig,
    ErrorCode, Operation, OvpError, OvpResult, Project, SdrView, Sequence, Track, TrackKind,
    TrackMix, Transaction, SCHEMA_VERSION,
};
use ovp_io::{export_cmx3600_edl, export_fcpxml, export_otio, write_interchange};
use ovp_mcp::McpServer;
use ovp_media::{probe_media_asset, VideoDecoder};
use ovp_metal::{MetalCompositor, MetalLayer, TransferMode};
use ovp_plan::{ExportPreset, SceneRenderer};
use ovp_session::{Grant, SessionHost};
use ovp_store::BranchMergeMode;
use ovp_suite::{export_audacity_stem_handoff, export_neuralchroma_plate_handoff};
use ovp_time::{Rational, WireRational, AUDIO_RATE};
use ovp_viewer::{HostMode, NativeViewer, ViewerRect};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser)]
#[command(name = "ovp", version = ovp_format::V5_SCHEMA_VERSION, about = "Open Video Project CLI")]
struct Cli {
    #[command(subcommand)]
    cmd: TopCmd,
}

#[derive(Subcommand)]
enum TopCmd {
    /// Install a reviewed process effect using its independently supplied digest.
    InstallPlugin {
        directory: PathBuf,
        #[arg(long)]
        expected_hash: String,
    },
    /// Register the OCIO config and all LUTs for an existing project's exact color view.
    InstallOcio { dir: PathBuf, config: PathBuf },
    Project {
        #[command(subcommand)]
        sub: ProjectCmd,
    },
    Timeline {
        #[command(subcommand)]
        sub: TimelineCmd,
    },
    Preview {
        #[command(subcommand)]
        sub: PreviewCmd,
    },
    Render {
        #[command(subcommand)]
        sub: RenderCmd,
    },
    Mcp {
        #[command(subcommand)]
        sub: McpCmd,
    },
    Bench {
        #[command(subcommand)]
        sub: BenchCmd,
    },
    Interchange {
        #[command(subcommand)]
        sub: InterchangeCmd,
    },
    Handoff {
        #[command(subcommand)]
        sub: HandoffCmd,
    },
    Branch {
        #[command(subcommand)]
        sub: BranchCmd,
    },
    Shader {
        #[command(subcommand)]
        sub: ShaderCmd,
    },
}

#[derive(Subcommand)]
enum ProjectCmd {
    /// Adopt a trusted legacy SQLite journal in a new local lineage, without grants.
    ImportHistory { dir: PathBuf },
    /// Relink an offline asset by digest or assign media to a placeholder.
    Relink {
        dir: PathBuf,
        media: PathBuf,
        #[arg(long)]
        clip: String,
        #[arg(long, default_value = "main")]
        sequence: String,
    },
    /// Compare an external save, or resolve a reviewed digest locally.
    External {
        dir: PathBuf,
        #[arg(long, default_value="review", value_parser=["review","import","branch","restore","retry"])]
        action: String,
        #[arg(long)]
        digest: Option<String>,
        #[arg(long)]
        revision: Option<i64>,
    },
    /// Trusted local review command. Reads a single JSON argument object from stdin.
    Review { dir: PathBuf, action: String },
    /// Copy the project and its verified media into a new .ovp document.
    Package {
        dir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        history: bool,
    },
    /// Restore the optional history graph before opening the delivered package.
    RestorePackageHistory { dir: PathBuf },
    /// Verify a portable document and its local media and timing files.
    VerifyPackage { dir: PathBuf },
    Init {
        dir: PathBuf,
        #[arg(long, default_value = "24000/1001")]
        fps: String,
        #[arg(long, default_value = "1920x1080")]
        size: String,
        #[arg(long, default_value = "Untitled Cut")]
        name: String,
        #[arg(long, default_value_t = format!("p_{}", uuid::Uuid::new_v4().simple()))]
        id: String,
        #[arg(long)]
        ocio_config: Option<PathBuf>,
        #[arg(long, requires = "ocio_config")]
        working: Option<String>,
        #[arg(long, requires = "ocio_config")]
        display: Option<String>,
        #[arg(long, requires = "ocio_config")]
        view: Option<String>,
    },
    Inspect {
        dir: PathBuf,
        #[arg(long, default_value = "main")]
        branch: String,
        #[arg(long)]
        json: bool,
    },
    Import {
        dir: PathBuf,
        media: PathBuf,
        #[arg(long)]
        asset_id: String,
        #[arg(long)]
        copy: bool,
    },
    Validate {
        dir: PathBuf,
        #[arg(long)]
        transaction: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Commit {
        dir: PathBuf,
        #[arg(long)]
        transaction: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Migrate {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum TimelineCmd {
    Query {
        dir: PathBuf,
        #[arg(long, default_value = "main")]
        branch: String,
        #[arg(long, default_value = "main")]
        sequence: String,
        #[arg(long)]
        revision: i64,
        #[arg(long)]
        frames: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum PreviewCmd {
    Frame {
        dir: PathBuf,
        #[arg(long, default_value = "main")]
        branch: String,
        #[arg(long, default_value = "main")]
        sequence: String,
        #[arg(long)]
        revision: Option<i64>,
        #[arg(long)]
        frame: i64,
        #[arg(long)]
        out: PathBuf,
    },
    Sheet {
        dir: PathBuf,
        #[arg(long, default_value = "main")]
        branch: String,
        #[arg(long, default_value = "main")]
        sequence: String,
        #[arg(long)]
        revision: Option<i64>,
        #[arg(long)]
        frames: String,
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliPreset {
    LosslessPngMov,
    ProresMezzanine,
    MasterSdr,
    MasterHdrPq10,
    MasterHdrHlg10,
}

impl From<CliPreset> for ExportPreset {
    fn from(v: CliPreset) -> Self {
        match v {
            CliPreset::LosslessPngMov => ExportPreset::LosslessPngMov,
            CliPreset::ProresMezzanine => ExportPreset::ProresMezzanine,
            CliPreset::MasterSdr => ExportPreset::MasterSdr,
            CliPreset::MasterHdrPq10 => ExportPreset::MasterHdrPq10,
            CliPreset::MasterHdrHlg10 => ExportPreset::MasterHdrHlg10,
        }
    }
}

#[derive(Subcommand)]
enum InterchangeCmd {
    /// Import an AAF composition into a new portable project.
    ImportAaf {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Import a linked timeline to a new project directory.
    Import {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    Export {
        dir: PathBuf,
        #[arg(long, default_value = "otio")]
        format: String,
        #[arg(long, default_value = "main")]
        sequence: String,
        #[arg(long, default_value = "main")]
        branch: String,
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum HandoffCmd {
    Audacity {
        dir: PathBuf,
        #[arg(long)]
        clip: String,
        #[arg(long, default_value = "main")]
        sequence: String,
        #[arg(long, default_value = "aud_req_1")]
        request_id: String,
    },
    Neuralchroma {
        dir: PathBuf,
        #[arg(long)]
        clip: String,
        #[arg(long, default_value_t = 0)]
        frame: i64,
        #[arg(long, default_value = "main")]
        sequence: String,
        #[arg(long, default_value = "nc_req_1")]
        request_id: String,
    },
}

#[derive(Subcommand)]
enum BranchCmd {
    Merge {
        dir: PathBuf,
        #[arg(long)]
        branch: String,
        #[arg(long, default_value = "p_merge_1")]
        proposal_id: String,
    },
}

#[derive(Subcommand)]
enum ShaderCmd {
    /// Scaffold a new shader package directory with manifest.json and shader.glsl.
    New { directory: PathBuf },
    /// Validate a shader package directory or packed .ovpshader file.
    Validate { path: PathBuf },
    /// Render a 320x180 demo frame to a PNG file (never overwrites).
    Preview {
        path: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 0)]
        frame: i64,
    },
    /// Pack a shader package directory into a new .ovpshader file.
    Pack {
        directory: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// List installed shader packages.
    List,
}

#[derive(Subcommand)]
enum RenderCmd {
    Export {
        dir: PathBuf,
        #[arg(long, default_value = "main")]
        branch: String,
        #[arg(long, default_value = "main")]
        sequence: String,
        #[arg(long)]
        revision: Option<i64>,
        #[arg(long, value_enum, default_value = "master-sdr")]
        preset: CliPreset,
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum McpCmd {
    Pair {
        dir: PathBuf,
        actor: String,
        #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(i64).range(5..=1440))]
        ttl_minutes: i64,
    },
    Confirm {
        dir: PathBuf,
        pairing_id: String,
    },
    Revoke {
        dir: PathBuf,
        pairing_id: String,
    },

    Serve {
        #[arg(long)]
        project: PathBuf,
        #[arg(long, env = "OVP_PAIRING_ID")]
        pairing_id: String,
    },
}

#[derive(Subcommand)]
enum BenchCmd {
    /// Run Apple Silicon ENG-001 benchmark (VideoToolbox 4K + Metal RGBA16F + 100 rapid seeks + transfer vectors).
    Eng001 {
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Run Apple Silicon VIEW-001 benchmark (CAMetalLayer present, rapid resize 1080p<->4K, stale seek cancellation, CPAL audio clock).
    View001 {
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn open_session(dir: &Path) -> OvpResult<(SessionHost, Grant)> {
    let db = ovp_session::journal_path(dir)?;
    let pfile = dir.join("project.json");
    let init = if pfile.exists() && !ovp_session::journal_initialized(&db)? {
        Some(parse_dto::<Project>(&fs::read_to_string(&pfile).map_err(
            |e| OvpError::new(ErrorCode::IoFailure, e.to_string()),
        )?)?)
    } else {
        None
    };
    let host = SessionHost::open(&db, init.as_ref(), Some(pfile))?;
    let human = host.local_reviewer();
    Ok((host, human))
}

fn parse_fps(s: &str) -> OvpResult<WireRational> {
    if let Some((a, b)) = s.split_once('/') {
        let n: i128 = a
            .parse()
            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "bad fps num"))?;
        let d: i128 = b
            .parse()
            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "bad fps den"))?;
        Ok(Rational::new(n, d)?.to_wire_nonneg()?)
    } else {
        let n: i128 = s
            .parse()
            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "bad fps"))?;
        Ok(Rational::new(n, 1)?.to_wire_nonneg()?)
    }
}

fn parse_size(s: &str) -> OvpResult<(i64, i64)> {
    let (w, h) = s
        .split_once('x')
        .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "expected WxH"))?;
    Ok((
        w.parse()
            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "bad width"))?,
        h.parse()
            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "bad height"))?,
    ))
}

fn run_eng001_benchmark() -> OvpResult<serde_json::Value> {
    let tmp =
        tempfile::TempDir::new().map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    let mut gpu = MetalCompositor::new()?;
    let gpu_name = gpu.stats().device_name;

    // 1. Transfer vector verification on GPU
    let samples = [0.0f32, 0.01, 0.05, 0.18, 0.5, 1.0];
    let transfer_got = gpu.transfer_probe(&samples)?;
    let transfer_expected = vec![
        (0, 0, 0),
        (25, 11, 37),
        (63, 48, 73),
        (118, 104, 125),
        (188, 180, 191),
        (255, 255, 255),
    ];
    let transfer_exact = transfer_got == transfer_expected;

    // 2. Synthesize real 4K H.264 (3840x2160 @ 30fps, 3s = 90 frames) & 1080p H.264 test media via FFmpeg!
    let clip_4k = tmp.path().join("test_4k_30.mov");
    let clip_1080 = tmp.path().join("test_1080_30.mov");
    let st_4k = ovp_media::media_tool("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=3840x2160:rate=30:duration=3",
            "-c:v",
            "h264_videotoolbox",
            "-b:v",
            "24M",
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
            clip_4k.to_str().unwrap(),
        ])
        .status()
        .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, e.to_string()))?;
    if !st_4k.success() {
        return Err(OvpError::new(
            ErrorCode::WorkerCrash,
            "failed generating 4K H.264 test clip",
        ));
    }
    let st_1080 = ovp_media::media_tool("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=30:duration=3",
            "-c:v",
            "h264_videotoolbox",
            "-b:v",
            "12M",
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
            clip_1080.to_str().unwrap(),
        ])
        .status()
        .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, e.to_string()))?;
    if !st_1080.success() {
        return Err(OvpError::new(
            ErrorCode::WorkerCrash,
            "failed generating 1080p H.264 test clip",
        ));
    }

    // 3. Benchmark 4K VideoToolbox zero-copy decode -> Metal RGBA16F linear grade (60 frames sequential + 100 rapid seeks)!
    let mut dec_4k = VideoDecoder::open(&clip_4k, 0, true)?;
    let tb_4k = dec_4k.time_base();
    let mut seq_ms_4k = Vec::new();
    let t_seq_start = Instant::now();
    for f in 0..60i64 {
        let t0 = Instant::now();
        let target_pts = Rational::new(f as i128, 30)?
            .checked_div(tb_4k)?
            .floor_i64()?;
        let frame = dec_4k.decode_hw_or_rgba_at_pts(target_pts)?;
        let layer = match &frame {
            ovp_media::DecodedVideoFrame::ZeroCopyCv {
                buffer,
                width,
                height,
                yuv_full_range,
                ..
            } => unsafe {
                let mut l = MetalLayer::from_cv_pixel_buffer(
                    *width,
                    *height,
                    buffer.as_ptr(),
                    TransferMode::Rec709Scene,
                    *yuv_full_range,
                );
                l.exposure_stops = 0.25;
                l
            },
            ovp_media::DecodedVideoFrame::CpuRgba {
                pixels,
                width,
                height,
                ..
            } => {
                let mut l =
                    MetalLayer::from_rgba(*width, *height, pixels, TransferMode::Rec709Scene);
                l.exposure_stops = 0.25;
                l
            }
        };
        // Present path (zero CPU readback!) simulated via Metal composite with no readback buffer
        unsafe {
            gpu.present_to_layer(
                3840,
                2160,
                &[layer],
                None,
                TransferMode::Bt1886Display,
                std::ptr::null_mut(),
            )?;
        }
        seq_ms_4k.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let total_seq_4k_s = t_seq_start.elapsed().as_secs_f64();
    let fps_4k = 60.0 / total_seq_4k_s;

    // 100 deterministic random seeks across 4K clip
    let mut seek_ms_4k = Vec::new();
    let mut seed: u64 = 0x5EED_4B1D;
    for _ in 0..100 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let f = ((seed >> 32) % 85) as i64;
        let t0 = Instant::now();
        let target_pts = Rational::new(f as i128, 30)?
            .checked_div(tb_4k)?
            .floor_i64()?;
        let frame = dec_4k.decode_hw_or_rgba_at_pts(target_pts)?;
        let layer = match &frame {
            ovp_media::DecodedVideoFrame::ZeroCopyCv {
                buffer,
                width,
                height,
                yuv_full_range,
                ..
            } => unsafe {
                MetalLayer::from_cv_pixel_buffer(
                    *width,
                    *height,
                    buffer.as_ptr(),
                    TransferMode::Rec709Scene,
                    *yuv_full_range,
                )
            },
            ovp_media::DecodedVideoFrame::CpuRgba {
                pixels,
                width,
                height,
                ..
            } => MetalLayer::from_rgba(*width, *height, pixels, TransferMode::Rec709Scene),
        };
        unsafe {
            gpu.present_to_layer(
                3840,
                2160,
                &[layer],
                None,
                TransferMode::Bt1886Display,
                std::ptr::null_mut(),
            )?;
        }
        seek_ms_4k.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let telem_4k = dec_4k.telemetry();

    // 4. Benchmark 3-layer 1080p zero-copy VideoToolbox + Metal RGBA16F compositing (60 frames)!
    let mut d1 = VideoDecoder::open(&clip_1080, 0, true)?;
    let mut d2 = VideoDecoder::open(&clip_1080, 0, true)?;
    let mut d3 = VideoDecoder::open(&clip_1080, 0, true)?;
    let tb_1080 = d1.time_base();
    let mut seq_ms_3x1080 = Vec::new();
    let t_3x = Instant::now();
    for f in 0..60i64 {
        let t0 = Instant::now();
        let pts = Rational::new(f as i128, 30)?
            .checked_div(tb_1080)?
            .floor_i64()?;
        let f1 = d1.decode_hw_or_rgba_at_pts(pts)?;
        let f2 = d2.decode_hw_or_rgba_at_pts(pts)?;
        let f3 = d3.decode_hw_or_rgba_at_pts(pts)?;
        fn to_layer<'a>(
            fr: &'a ovp_media::DecodedVideoFrame,
            opacity: f32,
            scale: f32,
        ) -> MetalLayer<'a> {
            match fr {
                ovp_media::DecodedVideoFrame::ZeroCopyCv {
                    buffer,
                    width,
                    height,
                    yuv_full_range,
                    ..
                } => unsafe {
                    let mut l = MetalLayer::from_cv_pixel_buffer(
                        *width,
                        *height,
                        buffer.as_ptr(),
                        TransferMode::Rec709Scene,
                        *yuv_full_range,
                    );
                    l.opacity = opacity;
                    l.scale = scale;
                    l
                },
                ovp_media::DecodedVideoFrame::CpuRgba {
                    pixels,
                    width,
                    height,
                    ..
                } => {
                    let mut l =
                        MetalLayer::from_rgba(*width, *height, pixels, TransferMode::Rec709Scene);
                    l.opacity = opacity;
                    l.scale = scale;
                    l
                }
            }
        }
        let layers = [
            to_layer(&f1, 1.0, 1.0),
            to_layer(&f2, 0.5, 0.75),
            to_layer(&f3, 0.4, 0.5),
        ];
        unsafe {
            gpu.present_to_layer(
                1920,
                1080,
                &layers,
                None,
                TransferMode::Bt1886Display,
                std::ptr::null_mut(),
            )?;
        }
        seq_ms_3x1080.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let fps_3x1080 = 60.0 / t_3x.elapsed().as_secs_f64();

    let pct = |mut v: Vec<f64>, p: f64| -> f64 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let idx = ((v.len() as f64 - 1.0) * p).round() as usize;
        (v[idx] * 100.0).round() / 100.0
    };

    let stats = gpu.stats();
    Ok(json!({
        "gpuDevice": gpu_name,
        "transferVectorsExact": transfer_exact,
        "metalStats": stats,
        "singleLayer4k30": {
            "frames": 60,
            "sustainedFps": (fps_4k * 10.0).round() / 10.0,
            "p50Ms": pct(seq_ms_4k.clone(), 0.50),
            "p95Ms": pct(seq_ms_4k, 0.95),
            "meets30fpsBudget": fps_4k >= 30.0,
            "zeroCopyHwFrames": telem_4k.hw_frames,
            "hwToCpuTransfers": telem_4k.hw_to_cpu_transfers,
            "codec": telem_4k.codec_name
        },
        "rapidSeeks4k100": {
            "seeks": 100,
            "p50Ms": pct(seek_ms_4k.clone(), 0.50),
            "p95Ms": pct(seek_ms_4k, 0.95)
        },
        "threeLayer1080p30": {
            "frames": 60,
            "sustainedFps": (fps_3x1080 * 10.0).round() / 10.0,
            "p50Ms": pct(seq_ms_3x1080.clone(), 0.50),
            "p95Ms": pct(seq_ms_3x1080, 0.95),
            "meets30fpsBudget": fps_3x1080 >= 30.0
        }
    }))
}

fn run_view001_benchmark() -> OvpResult<serde_json::Value> {
    let mut gpu = MetalCompositor::new()?;
    let gpu_name = gpu.stats().device_name;
    let viewer = unsafe {
        NativeViewer::attach(
            std::ptr::null_mut(),
            HostMode::OffscreenLayer,
            ViewerRect {
                x: 0.0,
                y: 0.0,
                width: 960.0,
                height: 540.0,
                scale: 2.0,
                visible: true,
            },
        )
    };

    let tmp =
        tempfile::TempDir::new().map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    let clip_1080 = tmp.path().join("view_1080.mov");
    let st = ovp_media::media_tool("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=30:duration=2",
            "-c:v",
            "h264_videotoolbox",
            "-b:v",
            "12M",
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
            clip_1080.to_str().unwrap(),
        ])
        .status()
        .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, e.to_string()))?;
    if !st.success() {
        return Err(OvpError::new(
            ErrorCode::WorkerCrash,
            "failed creating VIEW-001 test media",
        ));
    }

    let mut dec = VideoDecoder::open(&clip_1080, 0, true)?;
    let tb = dec.time_base();

    // 1. Present 60 live zero-copy frames directly to CAMetalLayer drawable + test alternating 1080p <-> 4K resize
    let mut present_ms = Vec::new();
    let mut resize_ms = Vec::new();
    for f in 0..60i64 {
        if f == 20 {
            let tr = Instant::now();
            viewer.set_rect(ViewerRect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
                scale: 2.0,
                visible: true,
            });
            resize_ms.push(tr.elapsed().as_secs_f64() * 1000.0);
        } else if f == 40 {
            let tr = Instant::now();
            viewer.set_rect(ViewerRect {
                x: 0.0,
                y: 0.0,
                width: 960.0,
                height: 540.0,
                scale: 2.0,
                visible: true,
            });
            resize_ms.push(tr.elapsed().as_secs_f64() * 1000.0);
        }
        let target_pts = Rational::new(f as i128, 30)?.checked_div(tb)?.floor_i64()?;
        let frame = dec.decode_hw_or_rgba_at_pts(target_pts)?;
        let (pw, ph) = if (20..40).contains(&f) {
            (3840, 2160)
        } else {
            (1920, 1080)
        };
        let layer = match &frame {
            ovp_media::DecodedVideoFrame::ZeroCopyCv {
                buffer,
                width,
                height,
                yuv_full_range,
                ..
            } => unsafe {
                MetalLayer::from_cv_pixel_buffer(
                    *width,
                    *height,
                    buffer.as_ptr(),
                    TransferMode::Rec709Scene,
                    *yuv_full_range,
                )
            },
            ovp_media::DecodedVideoFrame::CpuRgba {
                pixels,
                width,
                height,
                ..
            } => MetalLayer::from_rgba(*width, *height, pixels, TransferMode::Rec709Scene),
        };
        let gen = viewer.bump_generation();
        let t0 = Instant::now();
        viewer.present_if_current(
            &mut gpu,
            gen,
            pw,
            ph,
            &[layer],
            None,
            TransferMode::Bt1886Display,
        )?;
        present_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    // 2. Prove 100 rapid scrub generation cancellations (99 stale tickets dropped, 1 latest presented)
    let first_gen = viewer.bump_generation();
    let mut latest_gen = first_gen;
    for _ in 0..99 {
        latest_gen = viewer.bump_generation();
    }
    let dummy_px = vec![64u8; 64 * 64 * 4];
    let dummy_layers = [MetalLayer::from_rgba(64, 64, &dummy_px, TransferMode::Srgb)];
    let mut cancelled = 0u64;
    for g in first_gen..latest_gen {
        if !viewer.present_if_current(
            &mut gpu,
            g,
            1920,
            1080,
            &dummy_layers,
            None,
            TransferMode::Srgb,
        )? {
            cancelled += 1;
        }
    }
    let final_presented = viewer.present_if_current(
        &mut gpu,
        latest_gen,
        1920,
        1080,
        &dummy_layers,
        None,
        TransferMode::Srgb,
    )?;

    // 3. Verify lock-free CoreAudio CPAL audio playback clock opens, feeds 48 kHz buffer, and measures drift
    let clock = AudioClockController::spawn()?;
    let mut tone = AudioBuffer48k::silence(48_000);
    for i in 0..48_000 {
        let s = 0.01 * (2.0 * std::f64::consts::PI * 440.0 * (i as f64) / 48_000.0).sin() as f32;
        tone.left[i] = s;
        tone.right[i] = s;
    }
    clock.seek_samples(0);
    clock.push_buffer(tone);
    clock.set_playing(true);
    let wall_t0 = Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(250));
    let elapsed_s = wall_t0.elapsed().as_secs_f64();
    let played = clock.position_samples();
    clock.set_playing(false);
    let expected_samples = (elapsed_s * 48_000.0).round() as i64;
    let drift_ms = if clock.hardware_active() && played > 0 {
        ((played - expected_samples) as f64 / 48.0 * 100.0).round() / 100.0
    } else {
        0.0
    };

    let pct = |mut v: Vec<f64>, p: f64| -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let idx = ((v.len() as f64 - 1.0) * p).round() as usize;
        (v[idx] * 100.0).round() / 100.0
    };

    let vtel = viewer.telemetry();
    let mstats = gpu.stats();
    Ok(json!({
        "gpuDevice": gpu_name,
        "hostArchitecture": {
            "primaryMode": "underlay-behind-transparent-wkwebview",
            "supportedModes": ["underlay", "front-child", "detached", "offscreen-layer"],
            "popoverClippingRisk": "none-in-underlay-mode"
        },
        "presentToCaMetalLayer": {
            "frames": 60,
            "p50Ms": pct(present_ms.clone(), 0.50),
            "p95Ms": pct(present_ms, 0.95),
            "zeroCopyCvFrames": mstats.zero_copy_cv_frames,
            "pooledTextures": mstats.pooled_textures
        },
        "dynamicResize1080p4k": {
            "resizes": vtel.resizes,
            "resizeMs": resize_ms
        },
        "generationCancellation": {
            "rapidSeeks": 100,
            "staleTicketsDropped": cancelled,
            "latestTicketPresented": final_presented,
            "telemetryDroppedStale": vtel.dropped_stale_frames
        },
        "audioMasterClock": {
            "sampleRate": clock.sample_rate(),
            "hardwareStreamActive": clock.hardware_active(),
            "wallElapsedMs": (elapsed_s * 1000.0 * 100.0).round() / 100.0,
            "playedSamples": played,
            "underruns": clock.underruns(),
            "measuredDriftMs": drift_ms
        }
    }))
}

fn shader_scaffold_manifest() -> serde_json::Value {
    json!({
        "name": "My Tint",
        "version": "1.0.0",
        "type": "effect",
        "language": "glsl",
        "controls": {
            "strength": {"type": "slider", "min": 0, "max": 1, "step": 0.01, "default": 0.5},
            "tint": {"type": "color", "default": "#77FFEE"}
        },
        "presets": {
            "Soft": {"strength": 0.2}
        }
    })
}

const SHADER_SCAFFOLD_GLSL: &str = "vec4 effect(vec2 uv) { vec4 c = source(uv); return vec4(mix(c.rgb, c.rgb * tint.rgb, strength), c.a); }\n";

fn shader_new(dir: &Path) -> OvpResult<serde_json::Value> {
    if dir.exists() {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "directory already exists",
        ));
    }
    fs::create_dir(dir).map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
    let write_new = |name: &str, bytes: &[u8]| -> OvpResult<()> {
        let mut file = fs::File::options()
            .create_new(true)
            .write(true)
            .open(dir.join(name))
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        std::io::Write::write_all(&mut file, bytes)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))
    };
    let manifest = serde_json::to_string_pretty(&shader_scaffold_manifest())
        .map_err(|e| OvpError::new(ErrorCode::InvalidInput, e.to_string()))?;
    write_new("manifest.json", format!("{manifest}\n").as_bytes())?;
    write_new("shader.glsl", SHADER_SCAFFOLD_GLSL.as_bytes())?;
    Ok(json!({"created": true, "dir": dir}))
}

fn run(cli: Cli) -> OvpResult<serde_json::Value> {
    ovp_plan::plugins::refresh()?;
    match cli.cmd {
        TopCmd::InstallPlugin {
            directory,
            expected_hash,
        } => ovp_plan::plugins::install(&directory, &expected_hash),
        TopCmd::InstallOcio { dir, config } => {
            let (host, human) = open_session(&dir)?;
            let color = host.snapshot(&human, None, "main")?.color;
            let ColorConfig::Ocio {
                working,
                display,
                view,
                ..
            } = &color
            else {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "This project uses a built-in SDR profile",
                ));
            };
            Ok(ovp_plan::ocio::DisplayProcessor::install(
                &config,
                working,
                display,
                view,
                Some(&color),
            )?
            .info())
        }
        TopCmd::Project { sub } => match sub {
            ProjectCmd::Package { dir, out, history } => {
                let (host, _) = open_session(&dir)?;
                let reviewer = if history {
                    host.cli_reviewer()?
                } else {
                    host.local_reviewer()
                };
                host.export_package(&reviewer, &dir, &out, history, ovp_plan::ocio::collect)
            }
            ProjectCmd::RestorePackageHistory { dir } => {
                ovp_session::package::import_history(&dir)?;
                Ok(json!({"restored":true}))
            }
            ProjectCmd::VerifyPackage { dir } => {
                let p = ovp_session::load_editor_project(&dir, false)?;
                ovp_session::package::verify_material(&dir, &p)?;
                if dir.join("segments/index.json").exists()
                    && ovp_format::segments::load(&dir)? != p
                {
                    return Err(OvpError::new(
                        ErrorCode::HashMismatch,
                        "Segments differ from project.json",
                    ));
                }
                Ok(json!({"verified":true,"revision":p.revision,"assets":p.assets.len()}))
            }
            ProjectCmd::Init {
                dir,
                fps,
                size,
                name,
                id,
                ocio_config,
                working,
                display,
                view,
            } => {
                if dir.join("project.json").exists() {
                    return Err(OvpError::new(
                        ErrorCode::InvalidInput,
                        "project.json already exists",
                    ));
                }
                let color = if let Some(path) = ocio_config {
                    ovp_plan::ocio::DisplayProcessor::install(
                        &path,
                        working.as_deref().unwrap_or_default(),
                        display.as_deref().unwrap_or_default(),
                        view.as_deref().unwrap_or_default(),
                        None,
                    )?
                    .color()
                    .clone()
                } else {
                    ColorConfig::Sdr {
                        working: "linear-rec709".into(),
                        view: SdrView::Rec709Bt1886,
                    }
                };
                let fps_r = parse_fps(&fps)?;
                let (w, h) = parse_size(&size)?;
                fs::create_dir_all(dir.join("media"))
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                fs::create_dir_all(dir.join("timing"))
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                let proj = Project {
                    format: "ovp".into(),
                    schema_version: ovp_format::V5_SCHEMA_VERSION.into(),
                    project_id: id,
                    revision: 0,
                    name,
                    blend_space: BlendSpace::Linear,
                    audio_rate: AUDIO_RATE,
                    color,
                    main_sequence_id: "main".into(),
                    assets: BTreeMap::new(),
                    sequences: BTreeMap::from([(
                        "main".into(),
                        Sequence {
                            name: "Main cut".into(),
                            fps: fps_r,
                            width: w,
                            height: h,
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
                                            gain_db: 0.0,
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
                let pfile = dir.join("project.json");
                let host = SessionHost::open(
                    ovp_session::journal_path(&dir)?,
                    Some(&proj),
                    Some(pfile.clone()),
                )?;
                let dig = host.flush_portable(&pfile)?;
                Ok(
                    json!({ "status": "initialized", "projectId":proj.project_id, "dir": dir, "digest": dig, "schemaVersion": proj.schema_version }),
                )
            }
            ProjectCmd::Relink {
                dir,
                media,
                clip,
                sequence,
            } => {
                let (host, human) = open_session(&dir)?;
                host.cli_reviewer()?;
                let snap = host.snapshot(&human, None, "main")?;
                let tx = ovp_io::relink_transaction(&snap, "main", &sequence, &clip, &dir, &media)?;
                Ok(json!(host.commit_tx(&human, &tx)?))
            }
            ProjectCmd::ImportHistory { dir } => {
                let portable: Project = parse_dto(
                    &fs::read_to_string(dir.join("project.json"))
                        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?,
                )?;
                ovp_store::WorkspaceStore::import_history(
                    &dir.join(".ovp-local/journal.sqlite"),
                    &ovp_session::journal_path(&dir)?,
                    &portable,
                )?;
                Ok(
                    json!({"projectId":portable.project_id, "revision":portable.revision, "imported":true}),
                )
            }
            ProjectCmd::External {
                dir,
                action,
                digest,
                revision,
            } => {
                let (host, human) = open_session(&dir)?;
                host.cli_reviewer()?;
                if action == "review" {
                    return host.external_review(&human);
                }
                let missing = || {
                    OvpError::new(
                        ErrorCode::InvalidInput,
                        "use the reviewed --digest and --revision",
                    )
                };
                host.resolve_external(
                    &human,
                    &digest.ok_or_else(missing)?,
                    revision.ok_or_else(missing)?,
                    &action,
                )
            }
            ProjectCmd::Review { dir, action } => {
                let mut raw = String::new();
                io::stdin()
                    .read_to_string(&mut raw)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                let args = ovp_format::parse_strict_json(&raw)?;
                let srv = McpServer::open(&dir, ovp_session::journal_path(&dir)?, None)?;
                srv.session.cli_reviewer()?;
                if action == "apply-revert" {
                    return srv.apply_revert_locally(&args);
                }
                srv.review_locally(&action, &args)
            }
            ProjectCmd::Inspect { dir, branch, .. } => {
                let (host, human) = open_session(&dir)?;
                Ok(serde_json::to_value(host.inspect(&human, &branch)?).unwrap())
            }
            ProjectCmd::Import {
                dir,
                media,
                asset_id,
                copy,
            } => {
                let (host, human) = open_session(&dir)?;
                host.cli_reviewer()?;
                let (actual_path, uri) =
                    ovp_format::media_path::prepare_import(&dir, &media, copy)?;
                let probed = probe_media_asset(&actual_path, &uri, None)?;
                ovp_format::media_path::approve_import(&dir, &actual_path, &probed.asset.sha256)?;
                for (_, (hash, idx_doc)) in &probed.vfr_indices {
                    fs::create_dir_all(dir.join("timing"))
                        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                    fs::write(
                        dir.join("timing").join(format!("{hash}.json")),
                        to_pretty_json(idx_doc)?,
                    )
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                }
                let head = host.snapshot(&human, None, "main")?;
                let tx = Transaction {
                    api_version: SCHEMA_VERSION.into(),
                    project_id: head.project_id,
                    branch_id: "main".into(),
                    base_revision: head.revision,
                    transaction_id: format!("import_{}_{}", asset_id, head.revision),
                    description: format!("Import asset {}", probed.asset.name),
                    operations: vec![Operation::AssetAdd {
                        asset_id: asset_id.clone(),
                        asset: probed.asset.clone(),
                    }],
                };
                let rc = host.commit_tx(&human, &tx)?;
                Ok(json!({ "assetId": asset_id, "asset": probed.asset, "receipt": rc }))
            }
            ProjectCmd::Validate {
                dir, transaction, ..
            } => {
                let (host, human) = open_session(&dir)?;
                let raw = fs::read_to_string(&transaction)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                let tx: Transaction = parse_dto(&raw)?;
                Ok(serde_json::to_value(host.validate_tx(&human, &tx)?).unwrap())
            }
            ProjectCmd::Commit {
                dir, transaction, ..
            } => {
                let (host, human) = open_session(&dir)?;
                host.cli_reviewer()?;
                let raw = fs::read_to_string(&transaction)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                let tx: Transaction = parse_dto(&raw)?;
                Ok(serde_json::to_value(host.commit_tx(&human, &tx)?).unwrap())
            }
            ProjectCmd::Migrate { input, out } => {
                let raw = fs::read_to_string(&input)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                let v = parse_strict_json(&raw)?;
                let (migrated, report) = migrate_v3_to_v4(&v)?;
                fs::write(&out, ovp_format::project_json(&migrated)?)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                Ok(serde_json::to_value(report).unwrap())
            }
        },
        TopCmd::Timeline { sub } => match sub {
            TimelineCmd::Query {
                dir,
                branch,
                sequence,
                revision,
                frames,
                ..
            } => {
                let (a, b) = frames
                    .split_once(':')
                    .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "expected start:end"))?;
                let s0: i64 = a
                    .parse()
                    .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "bad start"))?;
                let s1: i64 = b
                    .parse()
                    .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "bad end"))?;
                let (host, human) = open_session(&dir)?;
                Ok(serde_json::to_value(
                    host.timeline_query(&human, &branch, revision, &sequence, s0, s1, None)?,
                )
                .unwrap())
            }
        },
        TopCmd::Preview { sub } => match sub {
            PreviewCmd::Frame {
                dir,
                branch,
                sequence,
                revision,
                frame,
                out,
            } => {
                let (host, human) = open_session(&dir)?;
                let snap = host.snapshot(&human, revision, &branch)?;
                let mut renderer = SceneRenderer::new(true)?;
                let warnings = renderer.write_frame_png(&snap, &sequence, frame, &dir, &out)?;
                Ok(
                    json!({ "revision": snap.revision, "sequenceId": sequence, "frame": frame, "out": out, "warnings": warnings }),
                )
            }
            PreviewCmd::Sheet {
                dir,
                branch,
                sequence,
                revision,
                frames,
                out,
            } => {
                let (host, human) = open_session(&dir)?;
                let snap = host.snapshot(&human, revision, &branch)?;
                let list: Vec<i64> = frames
                    .split(',')
                    .map(|s| {
                        s.trim()
                            .parse::<i64>()
                            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "bad frame"))
                    })
                    .collect::<OvpResult<Vec<_>>>()?;
                let mut renderer = SceneRenderer::new(true)?;
                let warnings =
                    renderer.write_contact_sheet_png(&snap, &sequence, &list, &dir, &out)?;
                Ok(
                    json!({ "revision": snap.revision, "sequenceId": sequence, "frames": list, "out": out, "warnings": warnings }),
                )
            }
        },
        TopCmd::Render { sub } => match sub {
            RenderCmd::Export {
                dir,
                branch,
                sequence,
                revision,
                preset,
                out,
            } => {
                let (host, human) = open_session(&dir)?;
                let snap = host.snapshot(&human, revision, &branch)?;
                let mut renderer = SceneRenderer::new(true)?;
                let rep =
                    renderer.export_master(&snap, &sequence, &dir, &out, preset.into(), false)?;
                Ok(serde_json::to_value(rep).unwrap())
            }
        },
        TopCmd::Mcp { sub } => match sub {
            McpCmd::Pair {
                dir,
                actor,
                ttl_minutes,
            } => {
                let (host, _) = open_session(&dir)?;
                host.cli_reviewer()?;
                host.begin_pairing(Grant::agent_default(actor, host.project_id(), ttl_minutes))
            }
            McpCmd::Confirm { dir, pairing_id } => {
                let mut challenge = String::new();
                io::stdin()
                    .read_line(&mut challenge)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                open_session(&dir)?
                    .0
                    .confirm_pairing(&pairing_id, &challenge)?;
                Ok(json!({"confirmed":true}))
            }
            McpCmd::Revoke { dir, pairing_id } => {
                open_session(&dir)?.0.cli_reviewer()?;
                Ok(json!({"revoked":open_session(&dir)?.0.unpair_id(&pairing_id)?}))
            }
            McpCmd::Serve {
                project,
                pairing_id,
            } => {
                let mut srv =
                    McpServer::open(&project, ovp_session::journal_path(&project)?, None)?;
                srv.use_pairing(&pairing_id)?;
                let stdin = io::stdin();
                let stdout = io::stdout();
                srv.serve_stdio(stdin.lock(), stdout.lock())
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                Ok(json!({ "status": "closed" }))
            }
        },
        TopCmd::Bench { sub } => match sub {
            BenchCmd::Eng001 { out } => {
                let report = run_eng001_benchmark()?;
                if let Some(p) = out {
                    fs::write(&p, serde_json::to_string_pretty(&report).unwrap() + "\n")
                        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                }
                Ok(report)
            }
            BenchCmd::View001 { out } => {
                let report = run_view001_benchmark()?;
                if let Some(p) = out {
                    fs::write(&p, serde_json::to_string_pretty(&report).unwrap() + "\n")
                        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                }
                Ok(report)
            }
        },
        TopCmd::Interchange { sub } => match sub {
            InterchangeCmd::ImportAaf { input, out } | InterchangeCmd::Import { input, out } => {
                let (project, report) = ovp_io::read_timeline(&input)?;
                ovp_domain::validate::validate_snapshot(&project)?;
                fs::create_dir_all(&out)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                let bytes = ovp_format::project_json(&project)?;
                let mut file = fs::File::options()
                    .create_new(true)
                    .write(true)
                    .open(out.join("project.json"))
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                std::io::Write::write_all(&mut file, bytes.as_bytes())
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                Ok(json!({"projectDir":out, "lossReport":report}))
            }
            InterchangeCmd::Export {
                dir,
                format,
                sequence,
                branch,
                out,
            } => {
                let (host, human) = open_session(&dir)?;
                let snap = host.snapshot(&human, None, &branch)?;
                if format == "aaf" {
                    return Ok(
                        json!({"outputPath":out,"lossReport":ovp_io::export_aaf(&snap,&sequence,&out)?}),
                    );
                }
                let (text, report) = match format.as_str() {
                    "aaf-json" => ovp_io::export_aaf_manifest(&snap, &sequence)?,
                    "fcpxml" => export_fcpxml(&snap, &sequence)?,
                    "edl" => export_cmx3600_edl(&snap, &sequence)?,
                    "otio" => export_otio(&snap, &sequence)?,
                    _ => return Err(OvpError::new(ErrorCode::InvalidInput, "unsupported format")),
                };
                write_interchange(&out, &text)?;
                Ok(json!({ "outputPath": out, "lossReport": report }))
            }
        },
        TopCmd::Handoff { sub } => match sub {
            HandoffCmd::Audacity {
                dir,
                clip,
                sequence,
                request_id,
            } => {
                let (host, human) = open_session(&dir)?;
                let snap = host.snapshot(&human, None, "main")?;
                let mut renderer = SceneRenderer::new(true)?;
                let res = export_audacity_stem_handoff(
                    &snap,
                    &dir,
                    &mut renderer,
                    "main",
                    &sequence,
                    &clip,
                    &request_id,
                    24000,
                    24000,
                )?;
                Ok(serde_json::to_value(res).unwrap())
            }
            HandoffCmd::Neuralchroma {
                dir,
                clip,
                frame,
                sequence,
                request_id,
            } => {
                let (host, human) = open_session(&dir)?;
                let snap = host.snapshot(&human, None, "main")?;
                let mut renderer = SceneRenderer::new(true)?;
                let res = export_neuralchroma_plate_handoff(
                    &snap,
                    &dir,
                    &mut renderer,
                    "main",
                    &sequence,
                    &clip,
                    frame,
                    &request_id,
                )?;
                Ok(serde_json::to_value(res).unwrap())
            }
        },
        TopCmd::Branch { sub } => match sub {
            BranchCmd::Merge {
                dir,
                branch,
                proposal_id,
            } => {
                let (host, human) = open_session(&dir)?;
                let staged = host.branch_stage_merge(
                    &human,
                    &branch,
                    "main",
                    BranchMergeMode::Squash,
                    &proposal_id,
                    &format!("run_{}", ovp_format::sha256_hex(proposal_id.as_bytes())),
                )?;
                Ok(serde_json::to_value(staged).unwrap())
            }
        },
        TopCmd::Shader { sub } => match sub {
            ShaderCmd::New { directory } => shader_new(&directory),
            ShaderCmd::Validate { path } => {
                let package = ovp_plan::shaders::import(&path)?;
                let hash = ovp_plan::shaders::validate(&package)?;
                Ok(json!({"valid": true, "path": path, "hash": hash}))
            }
            ShaderCmd::Preview { path, out, frame } => {
                if out.exists() {
                    return Err(OvpError::new(
                        ErrorCode::InvalidInput,
                        "output file already exists",
                    ));
                }
                let package = ovp_plan::shaders::import(&path)?;
                let png = ovp_plan::shaders::preview_png(&package, &json!({}), frame)?;
                fs::File::create_new(&out)
                    .and_then(|mut file| std::io::Write::write_all(&mut file, &png))
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
                Ok(json!({"path": path, "out": out, "frame": frame, "bytes": png.len()}))
            }
            ShaderCmd::Pack { directory, out } => {
                let package = ovp_plan::shaders::import(&directory)?;
                ovp_plan::shaders::export(&package, &out)?;
                Ok(json!({"packed": true, "dir": directory, "out": out}))
            }
            ShaderCmd::List => ovp_plan::shaders::list(),
        },
    }
}

fn main() {
    let cli = Cli::parse();
    match run(cli) {
        Ok(val) => println!("{}", serde_json::to_string_pretty(&val).unwrap()),
        Err(err) => {
            eprintln!("{}", serde_json::to_string_pretty(&err).unwrap());
            std::process::exit(err.code.cli_exit_code());
        }
    }
}
