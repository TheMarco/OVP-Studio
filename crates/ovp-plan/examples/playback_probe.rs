//! Measure sequential rendering and random seeks. Append --monitor for embedded preview dimensions.
//!
//! Measures synchronous render + CPU readback for a local project directory
//! (default `OVP-Developer-Kit-v4/fixture`, 320x180, 144 frames): sequential
//! frame times after warmup plus a deterministic random-seek p95. Prints one
//! JSON object to stdout. Timing includes decoding, compositing and readback.
//!
//! Run in a release build.
//! ```sh
//! cargo run --release -p ovp-plan --example playback_probe -- [project_dir] [frames]
//! ```
//! `frames` defaults to 48, must be >= 1, and is clamped to the sequence
//! length. Any render failure or invalid input exits nonzero. The probe only
//! reads the project directory and never writes to it.

use ovp_format::Project;
use ovp_plan::{preflight_export, SceneRenderer};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const DEFAULT_FRAMES: i64 = 48;
const WARMUP_RENDERS: usize = 2;
const SEEK_SAMPLES: usize = 16;
const CHECKSUM_SAMPLES: usize = 8;

/// Nearest-rank percentile over ascending `sorted` (non-empty).
fn percentile(sorted: &[f64], q: f64) -> f64 {
    let n = sorted.len();
    sorted[((q * n as f64).ceil() as usize)
        .saturating_sub(1)
        .min(n - 1)]
}

fn median(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

/// FNV-1a/64 folded to 16 lowercase hex digits (no extra dependencies).
fn fnv_hex(frames: &[&[u8]]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for bytes in frames {
        for &b in *bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

/// Deterministic xorshift32 seek order over `0..n` (fixed seed, no RNG crate).
fn seek_order(n: i64, count: usize) -> Vec<i64> {
    let mut state: u32 = 0x9e37_79b9;
    (0..count)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as i64).rem_euclid(n)
        })
        .collect()
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("playback_probe: {msg}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let dir = args.next().map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4/fixture")
    });
    let requested: i64 = match args.next() {
        None => DEFAULT_FRAMES,
        Some(raw) => match raw.parse() {
            Ok(n) if n >= 1 => n,
            _ => return fail("frames must be an integer >= 1"),
        },
    };
    let monitor = match args.next().as_deref() {
        None => false,
        Some("--monitor") => true,
        _ => return fail("usage: playback_probe [project_dir] [frames] [--monitor]"),
    };
    if args.next().is_some() {
        return fail("too many arguments");
    }

    let project_json = dir.join("project.json");
    if !project_json.is_file() {
        return fail(&format!("no project.json in {}", dir.display()));
    }
    let text = match std::fs::read_to_string(&project_json) {
        Ok(t) => t,
        Err(e) => return fail(&format!("cannot read {}: {e}", project_json.display())),
    };
    let project: Project = match ovp_format::parse_dto(&text) {
        Ok(p) => p,
        Err(e) => return fail(&format!("invalid project.json: {e}")),
    };
    let seq_id = project.main_sequence_id.clone();
    let Some(seq) = project.sequences.get(&seq_id) else {
        return fail("missing main sequence");
    };
    let fps = seq.fps.n as f64 / seq.fps.d as f64;
    if !fps.is_finite() || fps <= 0.0 {
        return fail("sequence fps must be positive");
    }
    let preflight = match preflight_export(&project, &seq_id, &dir) {
        Ok(p) => p,
        Err(e) => return fail(&format!("preflight failed: {e}")),
    };
    if preflight.total_frames < 1 {
        return fail("sequence has no frames");
    }
    let actual = requested.min(preflight.total_frames);
    let (mut width, mut height) = (seq.width as u32, seq.height as u32);

    let mut renderer = match SceneRenderer::new(true) {
        Ok(r) => r,
        Err(e) => return fail(&format!("renderer init failed: {e}")),
    };
    let project = std::sync::Arc::new(project);
    renderer.prepare_timeline(&project);
    let mut render = |f| -> ovp_format::OvpResult<Vec<u8>> {
        let (rgba, warnings) = if monitor {
            let (pixels, w, h, warnings) =
                renderer.render_monitor_rgba(&project, &seq_id, f, &dir)?;
            (width, height) = (w, h);
            (pixels, warnings)
        } else {
            renderer.render_frame_rgba(&project, &seq_id, f, &dir, true, None)?
        };
        if let Some(warning) = warnings.first() {
            return Err(ovp_format::OvpError::new(
                ovp_format::ErrorCode::InvalidInput,
                warning.clone(),
            ));
        }
        assert_eq!(rgba.len(), width as usize * height as usize * 4);
        Ok(rgba)
    };
    for _ in 0..WARMUP_RENDERS {
        if let Err(e) = render(0) {
            return fail(&format!("warmup render failed: {e}"));
        }
    }

    let mut times_ms = Vec::new();
    let mut sampled: Vec<Vec<u8>> = Vec::new();
    let sample_every = (actual.max(1) as usize).div_ceil(CHECKSUM_SAMPLES);
    let wall = Instant::now();
    for f in 0..actual {
        let t0 = Instant::now();
        let frame = match render(f) {
            Ok(rgba) => rgba,
            Err(e) => return fail(&format!("render of frame {f} failed: {e}")),
        };
        times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        if (f as usize) % sample_every == 0 {
            sampled.push(
                frame
                    .chunks(4096)
                    .flat_map(|chunk| chunk.iter().take(16))
                    .copied()
                    .collect(),
            );
        }
    }
    let wall_ms = wall.elapsed().as_secs_f64() * 1000.0;

    times_ms.sort_by(|a, b| a.total_cmp(b));
    let median_ms = median(&times_ms);
    let p95_ms = percentile(&times_ms, 0.95);

    let mut seeks_ms: Vec<f64> = Vec::with_capacity(SEEK_SAMPLES);
    for f in seek_order(preflight.total_frames, SEEK_SAMPLES.min(actual as usize)) {
        let t0 = Instant::now();
        if let Err(e) = render(f) {
            return fail(&format!("seek render of frame {f} failed: {e}"));
        }
        seeks_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    seeks_ms.sort_by(|a, b| a.total_cmp(b));
    let seek_p95_ms = percentile(&seeks_ms, 0.95);

    let budget_ms = 1000.0 / fps;
    let budget_misses = times_ms.iter().filter(|&&t| t > budget_ms).count();
    let report = serde_json::json!({
        "device": renderer.gpu_stats().device_name,
        "compositing": renderer.gpu_stats(),
        "decoders": renderer.decoder_telemetry(),
        "sequence": seq_id,
        "monitor": monitor,
        "width": width,
        "height": height,
        "fps": fps,
        "requestedFrames": requested,
        "actualFrames": actual,
        "totalFrames": preflight.total_frames,
        "wallClockFps": actual as f64 / (wall_ms / 1000.0),
        "medianMs": median_ms,
        "p95Ms": p95_ms,
        "seekP95Ms": seek_p95_ms,
        "budgetMs": budget_ms,
        "budgetMisses": budget_misses,
        "sampleChecksum": fnv_hex(&sampled.iter().map(Vec::as_slice).collect::<Vec<_>>()),
        "note": "Measures synchronous rendering and CPU readback. Display and audio are excluded.",
    });
    println!("{report}");
    ExitCode::SUCCESS
}
