//! Immutable RenderPlan compiler, strict export preflight, single-scene Metal + 48 kHz Audio
//! evaluator (preview frame, contact sheet, and checked atomic master export).

use ovp_audio::AudioAnalysis;
use ovp_domain::{clip_end, eval_param, parse_param_value, sequence_duration};
use ovp_format::{
    digest_json, BlendSpace, Clip, ClipSource, ColorConfig, ErrorCode, OvpError, OvpResult,
    Project, SdrView, Stream, TextAlign, TextStyle, TrackKind, TransitionKind,
};
use ovp_media::{sha256_file, DecodedVideoFrame, VideoDecoder};
use ovp_metal::{
    ColorGradeParams, CubeLut3D, MetalCompositor, MetalLayer, TransferMode, VideoScopes,
};
use ovp_time::{frame_sample, Rational};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(target_os = "macos")]
use std::ffi::CString;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;
use std::process::Stdio;
mod chroma;
mod flow;
mod graphics;
mod motion;
pub mod ocio;
pub mod plugins;
pub mod preview;
mod proxy;
mod spatial;
mod window;
use proxy::ProxyStamp;
pub use proxy::{generate_prores_proxy, proxy_path_for, ProxyInfo};
pub mod shaders;
pub mod studio;
mod titles;
pub mod visual_qc;

/// Swift hosts may retain the default SIGPIPE disposition. Protect the
/// specific file descriptor before handing it to any writing thread.
fn worker_input(child: &mut std::process::Child) -> OvpResult<std::process::ChildStdin> {
    let pipe = child
        .stdin
        .take()
        .ok_or_else(|| OvpError::new(ErrorCode::WorkerCrash, "Missing worker input"))?;
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        extern "C" {
            fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        }
        const F_SETNOSIGPIPE: i32 = 73;
        if unsafe { fcntl(pipe.as_raw_fd(), F_SETNOSIGPIPE, 1i32) } < 0 {
            let error = std::io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            return Err(OvpError::new(ErrorCode::WorkerCrash, error.to_string()));
        }
    }
    Ok(pipe)
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn closed_worker_pipe_is_safe_for_native_host() {
    use std::{
        io::Write,
        os::fd::AsRawFd,
        process::{Command, Stdio},
    };
    extern "C" {
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }
    let mut child = Command::new("/usr/bin/true")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = worker_input(&mut child).unwrap();
    assert_eq!(unsafe { fcntl(pipe.as_raw_fd(), 74) }, 1);
    child.wait().unwrap();
    assert_eq!(
        pipe.write_all(b"input").unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
}

#[cfg(target_os = "macos")]
extern "C" {
    fn ovp_rasterize_text_rgba(
        width: u32,
        height: u32,
        text_utf8: *const std::os::raw::c_char,
        font_family_utf8: *const std::os::raw::c_char,
        size_px: f32,
        r: u8,
        g: u8,
        b: u8,
        a: u8,
        align_mode: u32,
        out_rgba_straight: *mut u8,
    ) -> i32;
}

fn parse_rgba_hex(hex: &str) -> (u8, u8, u8, u8) {
    let s = hex.trim_start_matches('#');
    let byte = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or(255);
    if s.len() >= 8 {
        (byte(0), byte(2), byte(4), byte(6))
    } else if s.len() >= 6 {
        (byte(0), byte(2), byte(4), 255)
    } else {
        (255, 255, 255, 255)
    }
}

/// Rasterize native CoreText on Mac and shaped, antialiased outlines elsewhere.
pub fn rasterize_text_rgba(width: u32, height: u32, text: &str, style: &TextStyle) -> Vec<u8> {
    #[cfg(target_os = "macos")]
    if style.family != "OVP Manrope" {
        let mut out = vec![0; width as usize * height as usize * 4];
        let (r, g, b, a) = parse_rgba_hex(&style.rgba);
        let align = match style.align {
            TextAlign::Left => 0,
            TextAlign::Center => 1,
            TextAlign::Right => 2,
        };
        if let (Ok(t), Ok(family)) = (CString::new(text), CString::new(style.family.as_str())) {
            let rc = unsafe {
                ovp_rasterize_text_rgba(
                    width,
                    height,
                    t.as_ptr(),
                    family.as_ptr(),
                    style.size_px as f32,
                    r,
                    g,
                    b,
                    a,
                    align,
                    out.as_mut_ptr(),
                )
            };
            if rc == 0 {
                return out;
            }
        }
    }
    titles::draw(width, height, text, style, &titles::Motion::default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExportPreset {
    /// Lossless PNG-in-MOV RGBA/RGB24 matching OVP fixture & golden verification oracles.
    LosslessPngMov,
    /// Apple ProRes 422 HQ mezzanine (.mov) with 48 kHz PCM audio and Rec.709 NCLC tags.
    ProresMezzanine,
    /// Widely playable SDR H.264 (.mp4/.mov) with Rec.709 1-1-1 tags and 48 kHz audio.
    MasterSdr,
    #[serde(rename = "review-720")]
    Review720,
    #[serde(rename = "share-1080")]
    Share1080,
    /// P5 IO-001: HDR10 PQ (SMPTE ST 2084, HEVC 10-bit Main10, BT.2020) + 48 kHz AAC (.mov/.mp4).
    MasterHdrPq10,
    /// P5 IO-001: HDR HLG (ARIB STD-B67, HEVC 10-bit Main10, BT.2020) + 48 kHz AAC (.mov/.mp4).
    MasterHdrHlg10,
}

impl ExportPreset {
    fn dimensions(self, w: u32, h: u32) -> (u32, u32) {
        let (long, short) = match self {
            Self::Review720 => (1280., 720.),
            Self::Share1080 => (1920., 1080.),
            _ => return (w, h),
        };
        let scale = (long / w.max(h) as f64)
            .min(short / w.min(h) as f64)
            .min(1.);
        let even = |n: u32| (((n as f64 * scale / 2.).round() as u32) * 2).max(2);
        (even(w), even(h))
    }
    /// The 4:2:0 encoders cannot represent an odd-sized canvas. Keep the
    /// requested dimensions intact for formats that can represent them.
    fn check_dimensions(self, width: i64, height: i64) -> OvpResult<()> {
        let codec = match self {
            Self::MasterSdr | Self::Review720 | Self::Share1080 => "H.264",
            Self::MasterHdrPq10 | Self::MasterHdrHlg10 => "HEVC",
            Self::LosslessPngMov | Self::ProresMezzanine => return Ok(()),
        };
        if width % 2 != 0 || height % 2 != 0 {
            return Err(OvpError::new(ErrorCode::InvalidInput, format!(
                "{codec} export requires even width and height. Change {width} × {height} in Project Settings or choose ProRes or Lossless PNG-in-MOV."
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub output_path: String,
    pub preset: ExportPreset,
    pub project_revision: i64,
    pub render_digest: String,
    pub sequence_id: String,
    pub width: u32,
    pub height: u32,
    pub frames: i64,
    pub audio_samples: i64,
    pub gpu_device: String,
    pub verified_decoded_frames: i64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightResult {
    pub sequence_id: String,
    pub render_digest: String,
    pub total_frames: i64,
    pub total_audio_samples: i64,
    pub has_audio: bool,
    pub verified_assets: Vec<String>,
    pub warnings: Vec<String>,
}

/// Plugin installation can change without an edit. Keep this local state
/// out of the portable project digest, but include it in preview cache keys.
/// Check each distinct package only once, including nested sequences.
pub fn missing_preview_packages(project: &Project) -> Vec<&str> {
    let mut packages = std::collections::BTreeSet::new();
    for seq in project.sequences.values() {
        for clip in seq.clips.values() {
            if !clip.enabled || !seq.tracks.get(&clip.track_id).is_some_and(|t| t.enabled) {
                continue;
            }
            for fx in clip.effects.values().filter(|fx| fx.enabled) {
                if let Some(hash) = fx.package_hash.as_deref() {
                    if ovp_domain::validate::studio_package(&fx.effect_type).is_none() {
                        packages.insert((fx.effect_type == ovp_domain::shader::KIND, hash));
                    }
                }
            }
        }
    }
    packages
        .into_iter()
        .filter_map(|(shader, hash)| {
            let missing = if shader {
                shaders::installed(hash).is_err()
            } else {
                plugins::installed(hash).is_err()
            };
            missing.then_some(hash)
        })
        .collect()
}

/// Compute a versioned render dependency digest excluding editorial-only metadata (names, markers).
pub fn render_dependency_digest(project: &Project, sequence_id: &str) -> OvpResult<String> {
    let seq = project.sequences.get(sequence_id).ok_or_else(|| {
        OvpError::new(
            ErrorCode::NotFound,
            format!("sequence {sequence_id} not found"),
        )
    })?;
    let mut tracks_proj = BTreeMap::new();
    for tid in &seq.track_order {
        let tr = &seq.tracks[tid];
        tracks_proj.insert(
            tid.clone(),
            serde_json::json!({ "kind": tr.kind, "enabled": tr.enabled, "mix": tr.mix }),
        );
    }
    let mut clips_proj = BTreeMap::new();
    for (cid, c) in &seq.clips {
        let mut state = serde_json::json!({
            "trackId": c.track_id, "source": c.source, "start": c.start,
            "length": c.length, "sourceIn": c.source_in, "speed": c.speed,
            "enabled": c.enabled, "effects": c.effects, "effectOrder": c.effect_order,
            "fades": c.fades,
        });
        if studio::interpolation::mode(c) == "flow" {
            state["opticalFlow"] = serde_json::Value::Bool(true);
        } else if studio::interpolation::blend_enabled(c) {
            state["frameBlending"] = serde_json::Value::Bool(true);
        }
        clips_proj.insert(cid.clone(), state);
    }
    let mut asset_hashes = BTreeMap::new();
    for (aid, a) in &project.assets {
        asset_hashes.insert(
            aid.clone(),
            serde_json::json!({ "sha256": a.sha256, "streams": a.streams }),
        );
    }
    // A child edit changes a parent's pixels without modifying the parent's
    // sequence clip. Traverse each referenced sequence once, even in a DAG.
    let mut children = BTreeMap::new();
    let mut pending = vec![seq];
    while let Some(parent) = pending.pop() {
        for clip in parent.clips.values() {
            if let ClipSource::Sequence { sequence_id: id } = &clip.source {
                if children.contains_key(id) {
                    continue;
                }
                let child = project
                    .sequences
                    .get(id)
                    .ok_or_else(|| OvpError::new(ErrorCode::NotFound, id))?;
                let mut value = serde_json::json!(child);
                value.as_object_mut().unwrap().remove("markers");
                value.as_object_mut().unwrap().remove("name");
                children.insert(id.clone(), value);
                pending.push(child);
            }
        }
    }
    let v = serde_json::json!({
        "renderDigestVersion": 3,
        "routing": seq.extensions.as_ref().and_then(|e|e.get("ovp.routing")),
        "nested": children,
        "blendSpace": project.blend_space,
        "color": project.color,
        "audioRate": project.audio_rate,
        "fps": seq.fps,
        "width": seq.width,
        "height": seq.height,
        "trackOrder": seq.track_order,
        "tracks": tracks_proj,
        "clips": clips_proj,
        "transitions": seq.transitions,
        "styles": project.styles,
        "assets": asset_hashes,
    });
    digest_json(&v)
}

/// Strict export preflight per V4 §4.6 / §4.8 #7: blocks unresolved placeholders,
/// missing media, SHA-256 mismatch, and unsupported blendSpace before starting render.
pub fn preflight_export(
    project: &Project,
    sequence_id: &str,
    project_dir: &Path,
) -> OvpResult<PreflightResult> {
    ovp_domain::validate::validate_for_export(project)?;
    ovp_audio::check_audio_speed(project, sequence_id)?;
    if project.blend_space != BlendSpace::Linear {
        return Err(OvpError::new(
            ErrorCode::UnsupportedFeature,
            "only blendSpace='linear' is qualified for v0.1 export",
        ));
    }
    let seq = project.sequences.get(sequence_id).ok_or_else(|| {
        OvpError::new(
            ErrorCode::NotFound,
            format!("sequence {sequence_id} not found"),
        )
    })?;

    let mut verified_assets = Vec::new();
    let mut verify_asset = |id: &str| -> OvpResult<()> {
        if verified_assets.iter().any(|s| s == id) {
            return Ok(());
        }
        let asset = &project.assets[id];
        let path = ovp_format::media_path::resolve(project_dir, &asset.uri, Some(&asset.sha256))
            .map_err(|err| {
                if err.code == ErrorCode::MediaMissing {
                    OvpError::new(err.code, format!(
                        "Media {id} ({}) is offline. Reconnect the drive or relink this file before exporting.",
                        asset.name
                    )).with_path(id)
                } else {
                    err.with_path(id)
                }
            })?;
        if sha256_file(&path)? != asset.sha256 {
            return Err(OvpError::new(
                ErrorCode::HashMismatch,
                format!("Media {id} ({}) has changed on disk. Restore the original file before exporting.", asset.name),
            ).with_path(id));
        }
        verified_assets.push(id.to_owned());
        Ok(())
    };
    let mut font_warnings = std::collections::BTreeSet::new();
    let mut has_audio = false;
    let mut pending = vec![sequence_id];
    let mut checked = std::collections::BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !checked.insert(id) {
            continue;
        }
        let seq = project
            .sequences
            .get(id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, id))?;
        for t in seq.transitions.values() {
            if let TransitionKind::Mask(mask) = &t.kind {
                if seq.tracks[&seq.clips[&t.left].track_id].enabled {
                    verify_asset(&mask.asset_id)?;
                }
            }
        }
        for (cid, clip) in &seq.clips {
            if !clip.enabled || !seq.tracks[&clip.track_id].enabled {
                continue;
            }
            if let ClipSource::Text { style_id, .. } = &clip.source {
                if let Some(style) = project.styles.get(style_id) {
                    if font_changed(style) {
                        font_warnings.insert(format!("Pinned font {} unavailable or changed. Using bundled OVP Manrope. Restore the original font for an exact match.", style.family));
                    }
                }
            }
            for fx in clip.effects.values().filter(|fx| fx.enabled) {
                if let Some(hash) = &fx.package_hash {
                    if fx.effect_type == ovp_domain::shader::KIND {
                        shaders::installed(hash)?;
                    } else if ovp_domain::validate::studio_package(&fx.effect_type).is_none() {
                        plugins::installed(hash)?;
                    }
                }
                if matches!(fx.effect_type.as_str(), "motion.mask" | "motion.depth") {
                    let aid = ovp_domain::motion::option(fx, "assetId");
                    if !aid.is_empty() {
                        verify_asset(aid)?;
                    }
                }
                if fx.effect_type == "color.lut" {
                    let file = fx
                        .params
                        .get("lutPath")
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    CubeLut3D::parse_cube_file(&ovp_format::media_path::resolve(
                        project_dir,
                        file,
                        None,
                    )?)?;
                }
            }
            if id == sequence_id && seq.tracks[&clip.track_id].kind == TrackKind::Audio {
                has_audio = true;
            }
            match &clip.source {
                ClipSource::Placeholder { brief, .. } => {
                    return Err(OvpError::new(
                        ErrorCode::PlaceholderUnresolved,
                        format!("unresolved placeholder clip '{cid}': {brief}"),
                    )
                    .with_path(cid));
                }
                ClipSource::Asset { asset_id, .. } => verify_asset(asset_id)?,
                ClipSource::Sequence {
                    sequence_id: child, ..
                } => {
                    pending.push(child.as_str());
                }
                _ => {}
            }
        }
    }

    let fps = Rational::from_wire_positive(seq.fps)?;
    let dur_sec = sequence_duration(seq)?;
    let total_frames = dur_sec.checked_mul(fps)?.ceil_i64()?;
    let total_audio_samples = frame_sample(total_frames, fps)?;
    let render_digest = render_dependency_digest(project, sequence_id)?;

    Ok(PreflightResult {
        sequence_id: sequence_id.into(),
        render_digest,
        total_frames,
        total_audio_samples,
        has_audio,
        verified_assets,
        warnings: font_warnings.into_iter().collect(),
    })
}

/// Owned decode of one timeline clip: either a retained zero-copy video frame or
/// CPU RGBA pixels (stills, text, placeholders, nested composites, plugin output).
enum SceneSource {
    Frame(DecodedVideoFrame),
    Pixels(Vec<u8>),
    Shared(std::sync::Arc<Vec<u8>>),
}

struct SceneItem {
    #[cfg(target_os = "macos")]
    passes: Vec<(ClipParams, Option<CubeLut3D>)>,
    src: SceneSource,
    sw: u32,
    sh: u32,
    transfer_in: TransferMode,
    params: ClipParams,
    lut: Option<CubeLut3D>,
}

impl SceneItem {
    /// Black-transparent picture for disabled dissolve inputs.
    fn transparent(w: u32, h: u32) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            passes: Vec::new(),
            src: SceneSource::Pixels(vec![0u8; (w as usize) * (h as usize) * 4]),
            sw: w,
            sh: h,
            transfer_in: TransferMode::Linear,
            params: ClipParams {
                exposure: 0.0,
                opacity: 1.0,
                fade: 1.0,
                tx: 0.0,
                ty: 0.0,
                scale: 1.0,
                rotation_deg: 0.0,
                crop_left: 0.0,
                crop_right: 0.0,
                crop_top: 0.0,
                crop_bottom: 0.0,
                grade: ColorGradeParams::default(),
                lut_path: None,
                lut_intensity: 0.0,
            },
            lut: None,
        }
    }
}

enum PictureMix {
    Spatial(ovp_format::SpatialTransition),
    Mask(ovp_format::TransitionMask, Box<SceneItem>, bool),
}

/// One video track's ordered contribution: a single covering clip, or a dissolve
/// pair evaluated in place on that track.
enum Contribution {
    Spatial {
        a: SceneItem,
        b: SceneItem,
        weight: f32,
        kind: PictureMix,
    },
    Single {
        clip: Clip,
        item: SceneItem,
    },
    Dissolve {
        a: SceneItem,
        b: SceneItem,
        weight: f32,
    },
}

/// Planned scene in track order (bottom to top) with caption items drawn last.
struct ScenePlan {
    contributions: Vec<Contribution>,
    captions: Vec<SceneItem>,
    canvas_w: u32,
    canvas_h: u32,
}

fn build_layer(item: &SceneItem, passthrough: bool) -> MetalLayer<'_> {
    let mut layer = match &item.src {
        SceneSource::Frame(DecodedVideoFrame::ZeroCopyCv {
            buffer,
            yuv_full_range,
            ..
        }) => unsafe {
            MetalLayer::from_cv_pixel_buffer(
                item.sw,
                item.sh,
                buffer.as_ptr(),
                if passthrough {
                    TransferMode::Linear
                } else {
                    item.transfer_in
                },
                *yuv_full_range,
            )
        },
        SceneSource::Frame(DecodedVideoFrame::CpuRgba { pixels, .. }) => MetalLayer::from_rgba(
            item.sw,
            item.sh,
            pixels,
            if passthrough {
                TransferMode::Linear
            } else {
                item.transfer_in
            },
        ),
        SceneSource::Shared(pixels) => {
            MetalLayer::from_rgba(item.sw, item.sh, pixels, item.transfer_in)
        }
        SceneSource::Pixels(pixels) => {
            MetalLayer::from_rgba(item.sw, item.sh, pixels, item.transfer_in)
        }
    };
    #[cfg(target_os = "macos")]
    if let Some(((first, lut), tail)) = item.passes.split_first() {
        set_params(&mut layer, first, lut.as_ref());
        for (p, lut) in tail {
            let mut pass = MetalLayer::from_rgba(0, 0, &[], TransferMode::Linear);
            pass.rgba_pixels = None;
            set_params(&mut pass, p, lut.as_ref());
            layer.passes.push(pass);
        }
        let mut pass = MetalLayer::from_rgba(0, 0, &[], TransferMode::Linear);
        pass.rgba_pixels = None;
        set_params(&mut pass, &item.params, item.lut.as_ref());
        layer.passes.push(pass);
        return layer;
    }
    set_params(&mut layer, &item.params, item.lut.as_ref());
    layer
}

fn set_params<'a>(layer: &mut MetalLayer<'a>, p: &ClipParams, lut: Option<&'a CubeLut3D>) {
    layer.exposure_stops = p.exposure;
    layer.opacity = p.opacity;
    layer.fade_gain = p.fade;
    layer.tx = p.tx;
    layer.ty = p.ty;
    layer.scale = p.scale;
    layer.rotation_deg = p.rotation_deg;
    layer.crop_left = p.crop_left;
    layer.crop_right = p.crop_right;
    layer.crop_top = p.crop_top;
    layer.crop_bottom = p.crop_bottom;
    layer.grade = p.grade;
    layer.lut_intensity = p.lut_intensity;
    layer.lut_3d = lut;
}

struct ClipParams {
    exposure: f32,
    opacity: f32,
    fade: f32,
    tx: f32,
    ty: f32,
    scale: f32,
    rotation_deg: f32,
    crop_left: f32,
    crop_right: f32,
    crop_top: f32,
    crop_bottom: f32,
    grade: ColorGradeParams,
    lut_path: Option<String>,
    lut_intensity: f32,
}

/// Evaluate source timestamp (seconds) for a video clip at clip-local frame `local_frame`,
/// supporting both exact V4 constant rational speed AND P5 keyframed `core.timewarp` variable speed ramps!
fn eval_clip_source_seconds(clip: &Clip, local_frame: i64, fps: Rational) -> OvpResult<Rational> {
    ovp_domain::validate::mapped_source_time(clip, local_frame, fps)
}

/// Blend axis for retimed picture: exact tick position plus the next frame.
/// CFR carries the integer frame step; VFR carries the next table entry.
enum BlendAxis {
    Cfr { x: Rational, step: i64 },
    Vfr { tick: Rational, next: i64 },
}

/// Decode the bracketing pair around `pts_a` and mix them. Any unverifiable
/// step (misaligned grid, missing partner, short stream) falls back to the
/// single floor frame, never to a wrong blend.
fn decode_blended(
    dec: &mut VideoDecoder,
    duration: Rational,
    pts_a: i64,
    axis: BlendAxis,
    flow: bool,
    warnings: &mut Vec<String>,
) -> OvpResult<DecodedVideoFrame> {
    use crate::studio::interpolation::mix_rgba8;
    let (sw, sh) = (dec.width(), dec.height());
    let (a, actual_a) = dec.decode_rgba_at_pts(pts_a)?;
    let single = move |a: Vec<u8>| DecodedVideoFrame::CpuRgba {
        pixels: a,
        width: sw,
        height: sh,
        actual_pts: actual_a,
    };
    let tb = dec.time_base();
    let start = dec.start_pts();
    let in_range = |pts: i64| {
        pts.checked_sub(start)
            .and_then(|rel| Rational::from_i64(rel).checked_mul(tb).ok())
            .map(|begin| begin < duration)
            .unwrap_or(false)
    };
    // Exact weight of the later frame, or `None` for a single frame.
    let later: Option<(i64, f32)> = match axis {
        BlendAxis::Cfr { x, step } => match actual_a.checked_add(step) {
            Some(next) if in_range(next) && next > actual_a => {
                let w = x
                    .checked_sub(Rational::from_i64(actual_a))
                    .and_then(|d| d.checked_div(Rational::from_i64(step)))
                    .map(|r| r.to_f64() as f32);
                w.ok().map(|weight| (next, weight))
            }
            _ => None,
        },
        BlendAxis::Vfr { tick, next } => {
            if actual_a != pts_a || next <= actual_a || !in_range(next) {
                None
            } else {
                let w = tick
                    .checked_sub(Rational::from_i64(actual_a))
                    .and_then(|d| d.checked_div(Rational::from_i64(next - actual_a)))
                    .map(|r| r.to_f64() as f32);
                w.ok().map(|weight| (next, weight))
            }
        }
    };
    let (next, w) = match later {
        Some((next, w)) if w > 0. && w < 1. => (next, w),
        _ => return Ok(single(a)),
    };
    let b = match dec.decode_rgba_at_pts(next) {
        Ok((pixels, actual)) if actual == next && pixels.len() == a.len() => pixels,
        _ => {
            warnings.push("frame blend partner unavailable; sampled".into());
            return Ok(single(a));
        }
    };
    let pixels = if flow {
        warnings.push("optical flow runs on CPU".into());
        flow::interpolate(&a, &b, sw, sh, w).ok_or_else(|| {
            OvpError::new(ErrorCode::InvalidInput, "Invalid frame for optical flow")
        })?
    } else {
        warnings.push("frame blending decodes on CPU".into());
        mix_rgba8(&a, &b, w)?
    };
    Ok(DecodedVideoFrame::CpuRgba {
        pixels,
        width: sw,
        height: sh,
        actual_pts: actual_a,
    })
}

fn eval_clip_video_params(clip: &Clip, local_frame: i64) -> ClipParams {
    let mut p = ClipParams {
        exposure: 0.0,
        opacity: 1.0,
        fade: 1.0,
        tx: 0.0,
        ty: 0.0,
        scale: 1.0,
        rotation_deg: 0.0,
        crop_left: 0.0,
        crop_right: 0.0,
        crop_top: 0.0,
        crop_bottom: 0.0,
        grade: ColorGradeParams::default(),
        lut_path: None,
        lut_intensity: 0.0,
    };
    for fx_id in &clip.effect_order {
        if let Some(fx) = clip.effects.get(fx_id) {
            if !fx.enabled {
                continue;
            }
            let get = |k: &str, default: f64| -> f32 {
                fx.params
                    .get(k)
                    .and_then(|v| parse_param_value(v).ok())
                    .map(|pv| eval_param(&pv, local_frame))
                    .unwrap_or(default) as f32
            };
            match fx.effect_type.as_str() {
                "color.exposure" => p.exposure += get("stops", 0.0),
                "core.opacity" => p.opacity *= get("amount", 1.0).clamp(0.0, 1.0),
                "core.transform" => {
                    p.tx += get("x", 0.0);
                    p.ty += get("y", 0.0);
                    p.scale *= get("scale", 1.0);
                    p.rotation_deg += get("rotation", 0.0);
                }
                "core.crop" => {
                    p.crop_left = p.crop_left.max(get("left", 0.0));
                    p.crop_right = p.crop_right.max(get("right", 0.0));
                    p.crop_top = p.crop_top.max(get("top", 0.0));
                    p.crop_bottom = p.crop_bottom.max(get("bottom", 0.0));
                }
                "color.grade" => {
                    p.grade.lift_r += get("liftR", 0.0);
                    p.grade.lift_g += get("liftG", 0.0);
                    p.grade.lift_b += get("liftB", 0.0);
                    p.grade.gamma_r *= get("gammaR", 1.0);
                    p.grade.gamma_g *= get("gammaG", 1.0);
                    p.grade.gamma_b *= get("gammaB", 1.0);
                    p.grade.gain_r *= get("gainR", 1.0);
                    p.grade.gain_g *= get("gainG", 1.0);
                    p.grade.gain_b *= get("gainB", 1.0);
                    p.grade.temp += get("temp", 0.0);
                    p.grade.tint += get("tint", 0.0);
                    p.grade.saturation *= get("saturation", 1.0);
                    p.grade.contrast *= get("contrast", 1.0);
                }
                "color.lut" => {
                    if let Some(lp) = fx.params.get("lutPath").and_then(|v| v.as_str()) {
                        if !lp.is_empty() {
                            p.lut_path = Some(lp.to_string());
                            p.lut_intensity = get("intensity", 1.0).clamp(0.0, 1.0);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(fades) = &clip.fades {
        if let Some(h) = fades.head {
            if h > 0 && local_frame < h {
                let g = ((local_frame.max(0) as f64) + 0.5) / (h as f64);
                p.fade *= g.clamp(0.0, 1.0) as f32;
            }
        }
        if let Some(t) = fades.tail {
            let from_end = clip.length - 1 - local_frame;
            if t > 0 && from_end < t {
                let g = ((from_end.max(0) as f64) + 0.5) / (t as f64);
                p.fade *= g.clamp(0.0, 1.0) as f32;
            }
        }
    }
    p
}

/// Generate a labeled diagnostic striped RGBA slate for previewing unresolved placeholder clips.
fn render_placeholder_slate(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        for x in 0..width {
            let stripe = ((x + y) / 16) % 2 == 0;
            let off = ((y * width + x) * 4) as usize;
            if stripe {
                out[off] = 44;
                out[off + 1] = 52;
                out[off + 2] = 66;
            } else {
                out[off] = 28;
                out[off + 1] = 33;
                out[off + 2] = 42;
            }
            out[off + 3] = 255;
        }
    }
    out
}

struct CachedDecoder {
    decoder: VideoDecoder,
    stamp: Option<ProxyStamp>,
    using_proxy: bool,
}

type TimelineLanes = BTreeMap<String, BTreeMap<String, Vec<(i64, String)>>>;

/// Stateful single-scene renderer owning one platform compositor, cached FFmpeg decoders,
/// parsed `.cube` 3D LUTs, live OCIO view LUT, verified plugin workers, CoreText titles, and proxy toggle.
pub struct SceneRenderer {
    // Valid only within one top-level frame. Limit retained linear RGBA16
    // buffers and total work even for a DAG with distinct child times.
    nested_frames: BTreeMap<(String, i64), std::sync::Arc<Vec<u8>>>,
    nested_bytes: usize,
    nested_renders: usize,
    shader_work: usize,
    shader_audio: Option<(String, i64, Vec<[f32; 5]>)>,
    workers: plugins::WorkerPool,
    motion: ovp_metal::motion::Engine,
    indexed: std::sync::Weak<Project>,
    lanes: TimelineLanes,
    gpu: MetalCompositor,
    timing: BTreeMap<PathBuf, ovp_time::PresentationIndex>,
    decoders: BTreeMap<(String, String), CachedDecoder>,
    decoder_order: std::collections::VecDeque<(String, String)>,
    frame_decoders: std::collections::BTreeSet<String>,
    lut_cache: BTreeMap<String, CubeLut3D>,
    text_cache: BTreeMap<String, Vec<u8>>,
    ocio_view_lut: Option<(String, CubeLut3D)>,
    display_processor: Option<ocio::DisplayProcessor>,
    try_hardware: bool,
    use_proxies: bool,
}

impl SceneRenderer {
    pub fn new(try_hardware: bool) -> OvpResult<Self> {
        Ok(Self {
            nested_frames: BTreeMap::new(),
            nested_bytes: 0,
            nested_renders: 0,
            shader_work: 0,
            shader_audio: None,
            workers: Default::default(),
            motion: Default::default(),
            indexed: Default::default(),
            lanes: Default::default(),
            gpu: MetalCompositor::new()?,
            timing: BTreeMap::new(),
            decoders: BTreeMap::new(),
            decoder_order: Default::default(),
            frame_decoders: Default::default(),
            lut_cache: BTreeMap::new(),
            text_cache: BTreeMap::new(),
            ocio_view_lut: None,
            display_processor: None,
            try_hardware,
            use_proxies: false,
        })
    }

    /// Build a sorted lane index once per immutable preview snapshot.
    pub fn prepare_timeline(&mut self, project: &std::sync::Arc<Project>) {
        let current = std::sync::Arc::downgrade(project);
        if self.indexed.ptr_eq(&current) {
            return;
        }
        self.indexed = current;
        self.lanes.clear();
        for (sid, seq) in &project.sequences {
            let lanes = self.lanes.entry(sid.clone()).or_default();
            for (id, clip) in &seq.clips {
                if clip.enabled {
                    lanes
                        .entry(clip.track_id.clone())
                        .or_default()
                        .push((clip.start, id.clone()));
                }
            }
            for clips in lanes.values_mut() {
                clips.sort_unstable();
            }
        }
    }

    pub fn set_ocio_view_lut(&mut self, config_hash: String, lut: CubeLut3D) {
        self.display_processor = None;
        self.ocio_view_lut = Some((config_hash, lut));
    }

    pub fn clear_ocio_view_lut(&mut self) {
        self.ocio_view_lut = None;
        self.display_processor = None;
    }

    pub fn set_display_processor(&mut self, view: ocio::DisplayProcessor) {
        self.ocio_view_lut = None;
        self.display_processor = Some(view);
    }

    fn ensure_display(&mut self, project: &Project) -> OvpResult<()> {
        if matches!(project.color, ColorConfig::Ocio { .. })
            && self.active_ocio_lut(project).is_none()
            && self.display_processor.as_ref().map(|p| p.color()) != Some(&project.color)
        {
            self.set_display_processor(ocio::DisplayProcessor::load(&project.color)?);
        }
        Ok(())
    }

    fn active_ocio_lut<'a>(&'a self, project: &Project) -> Option<&'a CubeLut3D> {
        if let ColorConfig::Ocio { config_hash, .. } = &project.color {
            if let Some((ref loaded_hash, ref lut)) = self.ocio_view_lut {
                if loaded_hash == config_hash {
                    return Some(lut);
                }
            }
        }
        None
    }

    pub fn use_proxies(&self) -> bool {
        self.use_proxies
    }

    pub fn set_use_proxies(&mut self, enabled: bool) {
        if self.use_proxies != enabled {
            self.use_proxies = enabled;
            // Clear cached decoders so playback seamlessly switches between Original Master and ProRes Proxy
            self.decoders.clear();
            self.decoder_order.clear();
        }
    }

    fn load_lut_cached(&mut self, project_dir: &Path, lut_path: &str) -> Option<CubeLut3D> {
        let resolved = ovp_format::media_path::resolve(project_dir, lut_path, None).ok()?;
        let digest = ovp_format::media_path::content_hash(&resolved, true, |_, _| {}).ok()?;
        if let Some(cached) = self.lut_cache.get(&digest) {
            return Some(cached.clone());
        }
        if let Ok(parsed) = CubeLut3D::parse_cube_file(&resolved) {
            if self.lut_cache.len() > 16 {
                self.lut_cache.clear();
            }
            self.lut_cache.insert(digest, parsed.clone());
            Some(parsed)
        } else {
            None
        }
    }

    fn rasterize_text_cached(&mut self, w: u32, h: u32, text: &str, style: &TextStyle) -> Vec<u8> {
        let key = serde_json::to_string(&(w, h, text, style)).expect("serializable text style");
        if let Some(hit) = self.text_cache.get(&key) {
            return hit.clone();
        }
        let rgba = rasterize_text_rgba(w, h, text, style);
        const MAX_TEXT: usize = 128 << 20;
        if self.text_cache.len() >= 64
            || self
                .text_cache
                .values()
                .map(Vec::len)
                .sum::<usize>()
                .saturating_add(rgba.len())
                > MAX_TEXT
        {
            self.text_cache.clear();
        }
        if rgba.len() <= MAX_TEXT {
            self.text_cache.insert(key, rgba.clone());
        }
        rgba
    }

    pub fn gpu_mut(&mut self) -> &mut MetalCompositor {
        &mut self.gpu
    }

    pub fn gpu_stats(&self) -> ovp_metal::MetalStats {
        self.gpu.stats()
    }

    /// Only backends that actually produced frames for the latest scene.
    pub fn frame_decoders(&self) -> &std::collections::BTreeSet<String> {
        &self.frame_decoders
    }

    pub fn decoder_telemetry(&self) -> Vec<ovp_media::DecoderTelemetry> {
        self.decoders
            .values()
            .map(|entry| entry.decoder.telemetry())
            .collect()
    }

    fn ensure_decoder(
        &mut self,
        project: &Project,
        project_dir: &Path,
        asset_id: &str,
        stream_id: &str,
    ) -> OvpResult<((String, String), TransferMode)> {
        let asset = project
            .assets
            .get(asset_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("asset {asset_id}")))?;
        let st = asset
            .streams
            .get(stream_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, format!("stream {stream_id}")))?;
        // Still image streams carry no container index: decode them through the same
        // FFmpeg video decoder at stream 0 and honor their declared color profile.
        let (stream_index, transfer, is_still) = match st {
            Stream::Video { index, color, .. } => (
                *index as i32,
                TransferMode::from_color_profile(color),
                false,
            ),
            Stream::Still { color, .. } => (0, TransferMode::from_color_profile(color), true),
            _ => {
                return Err(OvpError::new(
                    ErrorCode::StreamType,
                    "expected video stream",
                ))
            }
        };
        let key = (
            format!("{}:{}:{}", asset_id, asset.sha256, asset.uri),
            stream_id.to_string(),
        );
        let stamp = if !is_still && self.use_proxies {
            ProxyStamp::read(project_dir, &asset.sha256)
        } else {
            None
        };
        if self
            .decoders
            .get(&key)
            .is_none_or(|entry| entry.stamp != stamp)
        {
            self.decoders.remove(&key);
            self.decoder_order.retain(|k| k != &key);
            let proxy = stamp
                .as_ref()
                .and_then(|file| file.open(&asset.sha256, stream_index, self.try_hardware));
            // Each hardware decoder can pin an entire surface pool. Bound the
            // number of live decoders even on a long, many-cut edit.
            let budget = std::thread::available_parallelism().map_or(12, |n| n.get().clamp(12, 24));
            if self.decoders.len() >= budget {
                if let Some(old) = self.decoder_order.pop_front() {
                    self.decoders.remove(&old);
                }
            }
            let using_proxy = proxy.is_some();
            let decoder = match proxy {
                Some(decoder) => decoder,
                None => {
                    let path =
                        ovp_format::media_path::verified(project_dir, &asset.uri, &asset.sha256)?;
                    VideoDecoder::open(&path, stream_index, self.try_hardware && !is_still)?
                }
            };
            self.decoders.insert(
                key.clone(),
                CachedDecoder {
                    decoder,
                    stamp,
                    using_proxy,
                },
            );
        }
        if self.decoder_order.back() != Some(&key) {
            self.decoder_order.retain(|k| k != &key);
            self.decoder_order.push_back(key.clone());
        }
        Ok((key, transfer))
    }

    fn output_transfer(project: &Project) -> TransferMode {
        match &project.color {
            ColorConfig::Sdr {
                view: SdrView::Srgb,
                ..
            } => TransferMode::Srgb,
            ColorConfig::Sdr {
                view: SdrView::Rec709Bt1886,
                ..
            } => TransferMode::Rec709Scene,
            ColorConfig::Ocio { .. } => TransferMode::Srgb,
        }
    }

    /// Display view transform for live presentation: BT.1886 EOTF when the project
    /// selects the `rec709-bt1886` view, kept distinct from the Rec.709 scene-encoding
    /// transfer used for file output.
    fn display_transfer(project: &Project) -> TransferMode {
        match &project.color {
            ColorConfig::Sdr {
                view: SdrView::Srgb,
                ..
            } => TransferMode::Srgb,
            ColorConfig::Sdr {
                view: SdrView::Rec709Bt1886,
                ..
            } => TransferMode::Bt1886Display,
            ColorConfig::Ocio { .. } => TransferMode::Srgb,
        }
    }

    /// Keep the single-effect zero-copy path. For ordered stacks the output
    /// of each operation becomes the next operation's input, in linear light.
    #[allow(clippy::too_many_arguments)]
    fn decode_item(
        &mut self,
        project: &Project,
        project_dir: &Path,
        clip: &Clip,
        frame_idx: i64,
        fps: Rational,
        w: u32,
        h: u32,
        depth: usize,
        visited: &mut Vec<String>,
        warnings: &mut Vec<String>,
    ) -> OvpResult<SceneItem> {
        let mut available = None;
        for (id, fx) in &clip.effects {
            if fx.enabled && ovp_domain::validate::studio_package(&fx.effect_type).is_none() {
                if let Some(hash) = &fx.package_hash {
                    let missing = if fx.effect_type == ovp_domain::shader::KIND {
                        shaders::installed(hash).is_err()
                    } else {
                        !plugins::root()?.join(hash).is_dir()
                    };
                    if missing {
                        warnings.push(format!(
                            "Effect unavailable: {} on {}",
                            fx.effect_type, clip.name
                        ));
                        available
                            .get_or_insert_with(|| clip.clone())
                            .effects
                            .get_mut(id)
                            .unwrap()
                            .enabled = false;
                    }
                }
            }
        }
        let clip = available.as_ref().unwrap_or(clip);
        if ovp_domain::motion::uses(clip) {
            return self.motion_item(
                project,
                project_dir,
                clip,
                frame_idx,
                fps,
                w,
                h,
                depth,
                visited,
                warnings,
                None,
            );
        }
        let ops: Vec<_> = clip
            .effect_order
            .iter()
            .filter(|id| {
                let fx = &clip.effects[*id];
                fx.enabled && fx.effect_type != "core.timewarp"
            })
            .collect();
        if ops.len() <= 1
            && !ops.iter().any(|id| {
                let fx = &clip.effects[*id];
                fx.package_hash.is_some()
                    && ovp_domain::validate::studio_package(&fx.effect_type).is_none()
            })
        {
            return self.decode_source(
                project,
                project_dir,
                clip,
                frame_idx,
                fps,
                w,
                h,
                depth,
                visited,
                warnings,
            );
        }
        let mut step = clip.clone();
        step.effect_order.clear();
        step.fades = None;
        let mut item = self.decode_source(
            project,
            project_dir,
            &step,
            frame_idx,
            fps,
            w,
            h,
            depth,
            visited,
            warnings,
        )?;
        for (index, id) in ops.iter().enumerate() {
            let fx = &clip.effects[*id];
            step.effect_order = vec![(*id).clone()];
            item.params = eval_clip_video_params(&step, frame_idx - clip.start);
            item.lut = item
                .params
                .lut_path
                .as_deref()
                .and_then(|p| self.load_lut_cached(project_dir, p));
            if item.params.lut_path.is_some() && item.lut.is_none() {
                return Err(OvpError::new(
                    ErrorCode::EffectUnavailable,
                    "missing or unapproved LUT",
                ));
            }
            let external = fx.package_hash.is_some()
                && ovp_domain::validate::studio_package(&fx.effect_type).is_none();
            #[cfg(target_os = "macos")]
            if index + 1 < ops.len() && !external {
                item.passes.push((item.params, item.lut));
                // The next iteration evaluates the next stage from its own defaults.
                step.effect_order.clear();
                item.params = eval_clip_video_params(&step, frame_idx - clip.start);
                item.lut = None;
                continue;
            }
            if index + 1 < ops.len() || external {
                let plugin = if external {
                    let worker = plugins::installed(fx.package_hash.as_deref().unwrap())?;
                    if worker.manifest.id != fx.effect_type || worker.manifest.version != fx.version
                    {
                        return Err(OvpError::new(
                            ErrorCode::EffectUnavailable,
                            "plugin identity mismatch",
                        ));
                    }
                    Some(worker)
                } else {
                    None
                };
                let wide = plugin.as_ref().is_none_or(|p| p.wide_frames());
                let transfer = if wide {
                    TransferMode::Linear
                } else {
                    TransferMode::Srgb
                };
                let mut pixels = self.gpu.composite_encoded(
                    w,
                    h,
                    &[build_layer(&item, false)],
                    None,
                    transfer,
                    false,
                    wide,
                )?;
                if let Some(worker) = plugin {
                    pixels = self
                        .workers
                        .process(&worker, w, h, &pixels, &fx.params, 2500)?;
                }
                step.effect_order.clear();
                item = SceneItem {
                    #[cfg(target_os = "macos")]
                    passes: Vec::new(),
                    src: SceneSource::Pixels(pixels),
                    sw: w,
                    sh: h,
                    transfer_in: transfer,
                    params: eval_clip_video_params(&step, frame_idx - clip.start),
                    lut: None,
                };
            }
        }
        step.effect_order.clear();
        step.fades = clip.fades.clone();
        item.params.fade = eval_clip_video_params(&step, frame_idx - clip.start).fade;
        Ok(item)
    }

    /// Decode a video-track clip at `frame_idx` into an owned scene item. Nested
    /// `ClipSource::Sequence` clips recurse with an acyclic depth cap of 16 and map the
    /// timeline frame onto the child sequence at the same fps.
    #[allow(clippy::too_many_arguments)]
    fn decode_source(
        &mut self,
        project: &Project,
        project_dir: &Path,
        clip: &Clip,
        frame_idx: i64,
        fps: Rational,
        canvas_w: u32,
        canvas_h: u32,
        depth: usize,
        visited: &mut Vec<String>,
        warnings: &mut Vec<String>,
    ) -> OvpResult<SceneItem> {
        let local = frame_idx - clip.start;
        let params = eval_clip_video_params(clip, local);
        let lut = params
            .lut_path
            .as_deref()
            .and_then(|lp| self.load_lut_cached(project_dir, lp));
        if params.lut_path.is_some() && lut.is_none() {
            return Err(OvpError::new(
                ErrorCode::EffectUnavailable,
                "missing or unapproved LUT",
            ));
        }
        match &clip.source {
            ClipSource::Asset {
                asset_id,
                stream_id,
            } => {
                let asset = project
                    .assets
                    .get(asset_id)
                    .ok_or_else(|| OvpError::new(ErrorCode::NotFound, asset_id))?;
                let probe = asset
                    .extensions
                    .as_ref()
                    .and_then(|meta| meta.get("ovp.probe"));
                if probe
                    .and_then(|m| m.get("assumedColor"))
                    .and_then(|v| v.as_bool())
                    == Some(true)
                {
                    warnings.push(format!(
                        "{} has incomplete color tags. Using its assumed SDR profile.",
                        asset.name
                    ));
                }
                // Bind the clock and the pixels to one opened file. A proxy
                // may have finished encoding or been removed during playback.
                let (key, tr_in) =
                    self.ensure_decoder(project, project_dir, asset_id, stream_id)?;
                let entry = self.decoders.get_mut(&key).unwrap();
                if entry.stamp.is_some() && !entry.using_proxy {
                    warnings.push(format!(
                        "Proxy unavailable for {}. Using the original footage.",
                        asset.name
                    ));
                }
                let dec = &mut entry.decoder;
                let (target_pts, blend_axis): (i64, Option<BlendAxis>) = match asset
                    .streams
                    .get(stream_id)
                {
                    Some(Stream::Still { .. }) => (0, None),
                    Some(Stream::Video {
                        cadence,
                        start_offset,
                        index_hash,
                        time_base,
                        nominal_fps,
                        ..
                    }) => {
                        let offset = start_offset
                            .map(Rational::from_wire_nonneg)
                            .transpose()?
                            .unwrap_or(Rational::ZERO);
                        let t = eval_clip_source_seconds(clip, local, fps)?.checked_sub(offset)?;
                        let step = Rational::from_wire_positive(*nominal_fps)
                            .ok()
                            .and_then(|f| {
                                crate::studio::interpolation::frame_step_ticks(f, dec.time_base())
                            });
                        if entry.using_proxy {
                            let ticks = t.checked_div(dec.time_base())?.floor_i64()?;
                            let pts = dec.start_pts().checked_add(ticks).ok_or_else(|| {
                                OvpError::new(ErrorCode::NumberRange, "Proxy timestamp overflow")
                            })?;
                            let x = t
                                .checked_div(dec.time_base())?
                                .checked_add(Rational::from_i64(dec.start_pts()))?;
                            (pts, step.map(|d| BlendAxis::Cfr { x, step: d }))
                        } else if *cadence == ovp_format::Cadence::Vfr {
                            let digest = index_hash.as_ref().ok_or_else(|| {
                                OvpError::new(ErrorCode::MissingIndex, "Missing VFR index")
                            })?;
                            let path = project_dir.join("timing").join(format!("{digest}.json"));
                            if !self.timing.contains_key(&path) {
                                let index = ovp_media::read_vfr_sidecar(&path)?;
                                ovp_media::check_vfr_sidecar(
                                    &index,
                                    &asset.sha256,
                                    stream_id,
                                    digest,
                                )?;
                                if index.time_base != *time_base {
                                    return Err(OvpError::new(
                                        ErrorCode::MissingIndex,
                                        "VFR time base mismatch",
                                    ));
                                }
                                self.timing.insert(path.clone(), index);
                            }
                            let pts_a = ovp_media::vfr_frame_pts(
                                &self.timing[&path],
                                &asset.sha256,
                                stream_id,
                                t,
                            )?;
                            let blend = (|| {
                                let index = &self.timing[&path];
                                let pos =
                                    index.lookup_verified(&asset.sha256, stream_id, t).ok()?;
                                let next = *index.pts.get(pos + 1)?;
                                let itb = Rational::from_wire_positive(index.time_base).ok()?;
                                let tick = Rational::from_i64(index.origin)
                                    .checked_add(t.checked_div(itb).ok()?)
                                    .ok()?;
                                Some(BlendAxis::Vfr { tick, next })
                            })();
                            (pts_a, blend)
                        } else {
                            let tb = dec.time_base();
                            let origin = probe
                                .and_then(|m| m.get(&format!("rawStart.{stream_id}")))
                                .and_then(|v| v.as_str())
                                .and_then(|v| v.parse::<i64>().ok());
                            let first = match origin {
                                Some(pts) => Rational::from_i64(pts)
                                    .checked_mul(Rational::from_wire_positive(*time_base)?)?,
                                None => offset,
                            };
                            let x = t.checked_add(first)?.checked_div(tb)?;
                            (x.floor_i64()?, step.map(|d| BlendAxis::Cfr { x, step: d }))
                        }
                    }
                    _ => {
                        return Err(OvpError::new(
                            ErrorCode::StreamType,
                            "Expected video or still",
                        ))
                    }
                };
                {
                    let decoded = match blend_axis
                        .filter(|_| crate::studio::interpolation::blend_enabled(clip))
                    {
                        Some(axis) => {
                            let duration = match asset.streams.get(stream_id) {
                                Some(Stream::Video { duration, .. }) => {
                                    Rational::from_wire_positive(*duration)?
                                }
                                _ => Rational::ZERO,
                            };
                            decode_blended(
                                dec,
                                duration,
                                target_pts,
                                axis,
                                studio::interpolation::mode(clip) == "flow",
                                warnings,
                            )?
                        }
                        None => dec.decode_hw_or_rgba_at_pts(target_pts)?,
                    };
                    let backend = dec
                        .telemetry()
                        .hardware_backend
                        .unwrap_or_else(|| "software".into());
                    self.frame_decoders.insert(backend);
                    let (sw, sh) = match &decoded {
                        DecodedVideoFrame::ZeroCopyCv { width, height, .. } => (*width, *height),
                        DecodedVideoFrame::CpuRgba { width, height, .. } => (*width, *height),
                    };
                    Ok(SceneItem {
                        #[cfg(target_os = "macos")]
                        passes: Vec::new(),
                        src: SceneSource::Frame(decoded),
                        sw,
                        sh,
                        transfer_in: tr_in,
                        params,
                        lut,
                    })
                }
            }
            ClipSource::Generator => Ok(SceneItem::transparent(canvas_w, canvas_h)),
            ClipSource::Text { text, style_id } => {
                let default_style = TextStyle {
                    family: "HelveticaNeue-Bold".into(),
                    font_hash: "0".repeat(64),
                    size_px: 64.0,
                    rgba: "#FFFFFFFF".into(),
                    align: TextAlign::Center,
                };
                let st = project.styles.get(style_id).unwrap_or(&default_style);
                let mut substitute;
                let st = if font_changed(st) {
                    warnings.push(format!(
                        "Using bundled OVP Manrope for unavailable or changed font {}",
                        st.family
                    ));
                    substitute = st.clone();
                    substitute.family = "OVP Manrope".into();
                    &substitute
                } else {
                    st
                };
                let rgba = if let Some(motion) = motion::title(clip, local) {
                    titles::draw(canvas_w, canvas_h, text, st, &motion)
                } else {
                    self.rasterize_text_cached(canvas_w, canvas_h, text, st)
                };
                Ok(SceneItem {
                    #[cfg(target_os = "macos")]
                    passes: Vec::new(),
                    src: SceneSource::Pixels(rgba),
                    sw: canvas_w,
                    sh: canvas_h,
                    transfer_in: TransferMode::Srgb,
                    params,
                    lut,
                })
            }
            ClipSource::Sequence { sequence_id } => {
                if depth >= 16 || visited.contains(sequence_id) {
                    return Err(OvpError::new(
                        ErrorCode::NestedRate,
                        format!("nested sequence depth or cycle at {sequence_id}"),
                    ));
                }
                let child = project.sequences.get(sequence_id).ok_or_else(|| {
                    OvpError::new(ErrorCode::NotFound, format!("sequence {sequence_id}"))
                })?;
                let child_fps = Rational::from_wire_positive(child.fps)?;
                let (cw, ch) = (child.width as u32, child.height as u32);
                let child_time = eval_clip_source_seconds(clip, local, fps)?;
                let child_frame = child_time.checked_mul(child_fps)?.floor_i64()?;
                let key = (sequence_id.clone(), child_frame);
                let rgba = if let Some(pixels) = self.nested_frames.get(&key) {
                    pixels.clone()
                } else {
                    if self.nested_renders >= 256 {
                        return Err(OvpError::new(
                            ErrorCode::UnsupportedFeature,
                            "Too many nested renders for one frame. Flatten a nested sequence.",
                        ));
                    }
                    self.nested_renders += 1;
                    visited.push(sequence_id.clone());
                    let child_plan = self.plan_scene(
                        project,
                        sequence_id,
                        child_frame,
                        project_dir,
                        depth + 1,
                        visited,
                    );
                    visited.pop();
                    let (plan, mut child_warnings) = child_plan?;
                    warnings.append(&mut child_warnings);
                    // Cache before the parent clip's effects and display transfer.
                    let pixels = std::sync::Arc::new(self.composite_plan(
                        project,
                        &plan,
                        TransferMode::Linear,
                        false,
                        true,
                        false,
                    )?);
                    if pixels.len() <= 128 * 1024 * 1024 - self.nested_bytes {
                        self.nested_bytes += pixels.len();
                        self.nested_frames.insert(key, pixels.clone());
                    }
                    pixels
                };
                Ok(SceneItem {
                    #[cfg(target_os = "macos")]
                    passes: Vec::new(),
                    src: SceneSource::Shared(rgba),
                    sw: cw,
                    sh: ch,
                    transfer_in: TransferMode::Linear,
                    params,
                    lut,
                })
            }
            ClipSource::Placeholder { brief, .. } => {
                warnings.push(format!("Placeholder slate rendered: {brief}"));
                Ok(SceneItem {
                    #[cfg(target_os = "macos")]
                    passes: Vec::new(),
                    src: SceneSource::Pixels(render_placeholder_slate(canvas_w, canvas_h)),
                    sw: canvas_w,
                    sh: canvas_h,
                    transfer_in: TransferMode::Srgb,
                    params,
                    lut,
                })
            }
        }
    }

    /// Plan one evaluated scene: per-track video contributions with each dissolve
    /// resolved in place, plus caption-track text drawn above the picture stack.
    fn plan_scene(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        project_dir: &Path,
        depth: usize,
        visited: &mut Vec<String>,
    ) -> OvpResult<(ScenePlan, Vec<String>)> {
        self.plan_scene_until(
            project,
            sequence_id,
            frame_idx,
            project_dir,
            depth,
            visited,
            None,
        )
    }

    // An adjustment's input is the stack strictly below it. Reuse the normal
    // lane and transition resolution for earlier frames and smaller previews.
    #[allow(clippy::too_many_arguments)]
    fn plan_scene_until(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        project_dir: &Path,
        depth: usize,
        visited: &mut Vec<String>,
        below: Option<(&str, u32, u32)>,
    ) -> OvpResult<(ScenePlan, Vec<String>)> {
        let seq = project
            .sequences
            .get(sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
        let (cw, ch) = below
            .map(|(_, w, h)| (w, h))
            .unwrap_or((seq.width as u32, seq.height as u32));
        let fps = Rational::from_wire_positive(seq.fps)?;
        let mut warnings = Vec::new();
        // Partial plans share the parent frame's shader and nesting budgets.
        if depth == 0 && below.is_none() {
            self.nested_frames.clear();
            self.nested_bytes = 0;
            self.nested_renders = 0;
            self.shader_work = 0;
            self.frame_decoders.clear();
            if let Err(error) = self.ensure_display(project) {
                warnings.push(format!(
                    "OCIO display transform unavailable. Showing an sRGB preview. {}",
                    error.message
                ));
            }
        }
        let mut contributions = Vec::new();
        let mut captions = Vec::new();

        let indexed = self
            .indexed
            .upgrade()
            .is_some_and(|p| std::ptr::eq(p.as_ref(), project));
        for tid in &seq.track_order {
            if below.is_some_and(|(limit, _, _)| tid == limit) {
                break;
            }
            let tr = &seq.tracks[tid];
            if !tr.enabled || (below.is_some() && tr.kind != TrackKind::Video) {
                continue;
            }
            let current = if indexed {
                self.lanes
                    .get(sequence_id)
                    .and_then(|lanes| lanes.get(tid))
                    .and_then(|lane| {
                        let ix = lane.partition_point(|(start, _)| *start <= frame_idx);
                        ix.checked_sub(1).and_then(|n| seq.clips.get(&lane[n].1))
                    })
                    .filter(|clip| frame_idx < clip.start + clip.length)
            } else {
                seq.clips.values().find(|clip| {
                    &clip.track_id == tid
                        && clip.enabled
                        && frame_idx >= clip.start
                        && frame_idx < clip.start + clip.length
                })
            };
            if tr.kind == TrackKind::Caption {
                if let Some(clip) = current {
                    captions.push(self.decode_item(
                        project,
                        project_dir,
                        clip,
                        frame_idx,
                        fps,
                        cw,
                        ch,
                        depth,
                        visited,
                        &mut warnings,
                    )?);
                }
                continue;
            }
            if tr.kind != TrackKind::Video {
                continue;
            }
            let mut matched = None;
            for trn in seq.transitions.values() {
                if trn.kind == TransitionKind::EqualPower {
                    continue;
                }
                let (Some(left), Some(right)) =
                    (seq.clips.get(&trn.left), seq.clips.get(&trn.right))
                else {
                    continue;
                };
                if left.track_id != *tid {
                    continue;
                }
                let cut = clip_end(left)?;
                let t0 = cut - trn.before;
                let t1 = cut + trn.after;
                if frame_idx >= t0 && frame_idx < t1 {
                    let weight =
                        ((frame_idx - t0) as f32 + 0.5) / ((trn.before + trn.after) as f32);
                    let weight = trn.kind.video_weight(weight).ok_or_else(|| {
                        OvpError::new(ErrorCode::InvalidTransition, "invalid video mix envelope")
                    })?;
                    let mix = match &trn.kind {
                        TransitionKind::Spatial(k) => Some(PictureMix::Spatial(*k)),
                        TransitionKind::Mask(m) => {
                            let stream = project
                                .assets
                                .get(&m.asset_id)
                                .and_then(|a| a.streams.get(&m.stream_id))
                                .ok_or_else(|| {
                                    OvpError::new(
                                        ErrorCode::InvalidTransition,
                                        "Missing transition mask",
                                    )
                                })?;
                            let (clip, sample, rate) =
                                spatial::mask_sample(m, stream, frame_idx - t0, t1 - t0)?;
                            let item = self.decode_source(
                                project,
                                project_dir,
                                &clip,
                                sample,
                                rate,
                                cw,
                                ch,
                                depth,
                                visited,
                                &mut warnings,
                            )?;
                            Some(PictureMix::Mask(
                                m.clone(),
                                Box::new(item),
                                matches!(stream, Stream::Video { .. }),
                            ))
                        }
                        _ => None,
                    };
                    matched = Some((left.clone(), right.clone(), weight, mix));
                    break;
                }
            }
            if let Some((left, right, weight, spatial)) = matched {
                // A disabled dissolve input contributes black-transparent picture.
                let a = if left.enabled {
                    self.decode_item(
                        project,
                        project_dir,
                        &left,
                        frame_idx,
                        fps,
                        cw,
                        ch,
                        depth,
                        visited,
                        &mut warnings,
                    )?
                } else {
                    SceneItem::transparent(cw, ch)
                };
                let b = if right.enabled {
                    self.decode_item(
                        project,
                        project_dir,
                        &right,
                        frame_idx,
                        fps,
                        cw,
                        ch,
                        depth,
                        visited,
                        &mut warnings,
                    )?
                } else {
                    SceneItem::transparent(cw, ch)
                };
                contributions.push(if let Some(kind) = spatial {
                    Contribution::Spatial { a, b, weight, kind }
                } else {
                    Contribution::Dissolve { a, b, weight }
                });
                continue;
            }
            if let Some(clip) = current {
                let item = self.motion_layer(
                    project,
                    project_dir,
                    clip,
                    frame_idx,
                    fps,
                    cw,
                    ch,
                    depth,
                    visited,
                    &mut warnings,
                    &mut contributions,
                )?;
                contributions.push(Contribution::Single {
                    clip: clip.clone(),
                    item,
                });
            }
        }
        Ok((
            ScenePlan {
                contributions,
                captions,
                canvas_w: cw,
                canvas_h: ch,
            },
            warnings,
        ))
    }

    /// Composite a planned scene with one evaluated path: exact two-layer premultiplied
    /// linear dissolves (direct, or premixed per track when other layers are present),
    /// over-operator stacking with accurate linear alpha, captions last, and the live
    /// OCIO view LUT applied after the full composite.
    fn composite_plan(
        &mut self,
        project: &Project,
        plan: &ScenePlan,
        out_transfer: TransferMode,
        opaque_black_bg: bool,
        wide: bool,
        apply_view: bool,
    ) -> OvpResult<Vec<u8>> {
        let (cw, ch) = (plan.canvas_w, plan.canvas_h);
        let single_ungraded = !wide
            && apply_view
            && plan.contributions.len() == 1
            && plan.captions.is_empty()
            && matches!(&plan.contributions[0], Contribution::Single { clip, .. }
                if matches!(clip.source, ClipSource::Asset { .. })
                    && clip.effects.is_empty()
                    && clip.fades.is_none()
                    && matches!(out_transfer, TransferMode::Linear));

        let ocio = if apply_view {
            self.active_ocio_lut(project).cloned()
        } else {
            None
        };
        let native_view = self
            .display_processor
            .as_ref()
            .filter(|p| apply_view && p.color() == &project.color);
        let use_view = ocio.is_some() || native_view.is_some();
        let transfer = if use_view {
            TransferMode::Linear
        } else {
            out_transfer
        };
        let depth16 = wide || use_view;
        let mut layers = Vec::new();
        let mut mixed = Vec::new();
        let mut dissolve = None;
        let lone = plan.contributions.len() == 1 && plan.captions.is_empty();
        for c in &plan.contributions {
            if let Contribution::Spatial { a, b, weight, kind } = c {
                let mut outgoing = self.gpu.composite_encoded(
                    cw,
                    ch,
                    &[build_layer(a, false)],
                    None,
                    TransferMode::Linear,
                    false,
                    true,
                )?;
                let incoming = self.gpu.composite_encoded(
                    cw,
                    ch,
                    &[build_layer(b, false)],
                    None,
                    TransferMode::Linear,
                    false,
                    true,
                )?;
                match kind {
                    PictureMix::Spatial(effect) => spatial::apply(
                        &mut outgoing,
                        &incoming,
                        cw as usize,
                        ch as usize,
                        *effect,
                        *weight,
                    ),
                    PictureMix::Mask(mask, item, animated) => {
                        // The compositor normally fits footage inside the canvas.
                        // A matte must cover it. Scale up from fit to a centered
                        // crop using the actual decoded and output dimensions.
                        let mut layer = build_layer(item, true);
                        let sx = cw as f32 / layer.src_w as f32;
                        let sy = ch as f32 / layer.src_h as f32;
                        layer.scale = sx.max(sy) / sx.min(sy);
                        let matte = self.gpu.composite_encoded(
                            cw,
                            ch,
                            &[layer],
                            None,
                            TransferMode::Linear,
                            false,
                            true,
                        )?;
                        spatial::apply_mask(
                            &mut outgoing,
                            &incoming,
                            &matte,
                            cw as usize,
                            mask,
                            *animated,
                            *weight,
                        );
                    }
                }
                mixed.push(outgoing);
            } else if let Contribution::Dissolve { a, b, weight } = c {
                if !lone {
                    mixed.push(self.gpu.composite_encoded(
                        cw,
                        ch,
                        &[build_layer(a, false), build_layer(b, false)],
                        Some(*weight),
                        TransferMode::Linear,
                        false,
                        true,
                    )?);
                }
            }
        }
        let mut buffers = mixed.iter();
        for c in &plan.contributions {
            match c {
                Contribution::Single { item, .. } => {
                    layers.push(build_layer(item, single_ungraded))
                }
                Contribution::Dissolve { a, b, weight } if lone => {
                    layers.push(build_layer(a, false));
                    layers.push(build_layer(b, false));
                    dissolve = Some(*weight);
                }
                Contribution::Spatial { .. } | Contribution::Dissolve { .. } => layers.push(
                    MetalLayer::from_rgba(cw, ch, buffers.next().unwrap(), TransferMode::Linear),
                ),
            }
        }
        layers.extend(plan.captions.iter().map(|item| build_layer(item, false)));
        let rgba = self.gpu.composite_encoded(
            cw,
            ch,
            &layers,
            dissolve,
            transfer,
            opaque_black_bg,
            depth16,
        )?;
        // The OCIO display processor includes its output transform. Do not re-encode it.
        if let Some(view) = native_view {
            return view.apply(rgba, cw, ch, wide);
        }
        if let Some(lut) = ocio {
            let mut layer = MetalLayer::from_rgba(cw, ch, &rgba, TransferMode::Linear);
            layer.lut_3d = Some(&lut);
            layer.lut_intensity = 1.0;
            self.gpu
                .composite_encoded(cw, ch, &[layer], None, out_transfer, opaque_black_bg, wide)
        } else {
            Ok(rgba)
        }
    }

    /// Evaluate a single output frame `frame_idx` of `sequence_id` on the Metal GPU into RGBA8.
    /// `transfer_override`: pass `Some(TransferMode::Linear)` for lossless passthrough matching source encoding,
    /// or `None` to use the project's declared SDR transfer.
    pub fn render_frame_rgba(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        project_dir: &Path,
        opaque_black_bg: bool,
        transfer_override: Option<TransferMode>,
    ) -> OvpResult<(Vec<u8>, Vec<String>)> {
        let out_transfer = transfer_override.unwrap_or_else(|| Self::display_transfer(project));
        let mut visited = vec![sequence_id.to_string()];
        let (plan, warnings) = self.plan_scene(
            project,
            sequence_id,
            frame_idx,
            project_dir,
            0,
            &mut visited,
        )?;
        let rgba =
            self.composite_plan(project, &plan, out_transfer, opaque_black_bg, false, true)?;
        Ok((rgba, warnings))
    }

    /// Composite at monitor resolution before readback. Keep timeline geometry,
    /// nested scenes, scopes, exported frames and full-resolution stills intact.
    pub fn render_monitor_rgba(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frame: i64,
        project_dir: &Path,
    ) -> OvpResult<(Vec<u8>, u32, u32, Vec<String>)> {
        let mut visited = vec![sequence_id.to_owned()];
        let (mut plan, warnings) =
            self.plan_scene(project, sequence_id, frame, project_dir, 0, &mut visited)?;
        (plan.canvas_w, plan.canvas_h) = preview::dimensions(plan.canvas_w, plan.canvas_h);
        let rgba = self.composite_plan(
            project,
            &plan,
            Self::display_transfer(project),
            true,
            false,
            true,
        )?;
        Ok((rgba, plan.canvas_w, plan.canvas_h, warnings))
    }

    pub fn write_frame_png(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        project_dir: &Path,
        out_png: &Path,
    ) -> OvpResult<Vec<String>> {
        // A standalone still is the same preview at full resolution. Do not
        // bake the live monitor's BT.1886 display encoding into a PNG.
        self.write_preview_png(
            project,
            sequence_id,
            &[frame_idx],
            project_dir,
            out_png,
            u32::MAX,
        )
    }

    /// Encode a single rendered frame directly to in-memory PNG bytes (for desktop UI canvas fallback / compare view).
    pub fn render_frame_png_bytes(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        project_dir: &Path,
    ) -> OvpResult<(Vec<u8>, u32, u32, Vec<String>)> {
        let seq = project
            .sequences
            .get(sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
        let w = seq.width as u32;
        let h = seq.height as u32;
        let (rgba, warnings) =
            self.render_frame_rgba(project, sequence_id, frame_idx, project_dir, true, None)?;
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc
                .write_header()
                .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
            writer
                .write_image_data(&rgba)
                .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        }
        Ok((out, w, h, warnings))
    }

    /// Present an already display-encoded monitor frame without evaluating the scene again.
    /// # Safety
    /// The layer must be a valid CAMetalLayer or null.
    pub unsafe fn present_preview(
        &mut self,
        project: &Project,
        frame: &preview::Frame,
        layer: *mut std::ffi::c_void,
    ) -> OvpResult<()> {
        if !layer.is_null() {
            let display = Self::display_transfer(project);
            let image = MetalLayer::from_rgba(frame.width, frame.height, &frame.rgba, display);
            self.gpu
                .present_to_layer(frame.width, frame.height, &[image], None, display, layer)?;
        }
        Ok(())
    }

    /// Zero-CPU-readback live Metal presentation directly into a native `CAMetalLayer*`.
    /// Decodes via VideoToolbox CVPixelBuffer -> CVMetalTextureCache -> RGBA16F linear shaders
    /// -> CAMetalLayer drawable with ZERO CPU pixel readback!
    /// # Safety
    /// `ca_metal_layer` must be a valid `CAMetalLayer*` or null.
    pub unsafe fn present_frame_to_metal_layer(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        project_dir: &Path,
        ca_metal_layer: *mut std::ffi::c_void,
    ) -> OvpResult<Vec<String>> {
        if ca_metal_layer.is_null() {
            return Ok(Vec::new());
        }
        let seq = project
            .sequences
            .get(sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
        let (w, h) = (seq.width as u32, seq.height as u32);
        // Live presentation uses the BT.1886 display view, distinct from the
        // Rec.709 scene-encoding transfer used for file output.
        let display = Self::display_transfer(project);
        let mut visited = vec![sequence_id.to_string()];
        let (plan, warnings) = self.plan_scene(
            project,
            sequence_id,
            frame_idx,
            project_dir,
            0,
            &mut visited,
        )?;
        // Zero-copy direct presentation where possible: a lone stack or dissolve with
        // no captions and no OCIO view pass presents decoded layers as-is.
        let direct = plan.captions.is_empty()
            && plan.contributions.len() <= 1
            && !matches!(project.color, ColorConfig::Ocio { .. });
        if direct {
            match plan.contributions.as_slice() {
                [] => {
                    self.gpu
                        .present_to_layer(w, h, &[], None, display, ca_metal_layer)?;
                    return Ok(warnings);
                }
                [Contribution::Single { item, .. }] => {
                    let layer = build_layer(item, false);
                    self.gpu
                        .present_to_layer(w, h, &[layer], None, display, ca_metal_layer)?;
                    return Ok(warnings);
                }
                [Contribution::Dissolve { a, b, weight }] => {
                    let la = build_layer(a, false);
                    let lb = build_layer(b, false);
                    self.gpu.present_to_layer(
                        w,
                        h,
                        &[la, lb],
                        Some(*weight),
                        display,
                        ca_metal_layer,
                    )?;
                    return Ok(warnings);
                }
                _ => {}
            }
        }
        // Complex compositions share the single evaluated composite path, then present it.
        let rgba = self.composite_plan(project, &plan, display, true, true, true)?;
        let layer = MetalLayer::from_rgba(w, h, &rgba, display);
        self.gpu
            .present_to_layer(w, h, &[layer], None, display, ca_metal_layer)?;
        Ok(warnings)
    }

    /// Compute real-time Metal GPU Video Scopes (Luma Waveform, RGB Parade, Vectorscope)
    /// directly on the composited linear frame at `frame_idx`.
    pub fn compute_frame_scopes(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        project_dir: &Path,
    ) -> OvpResult<VideoScopes> {
        let seq = project
            .sequences
            .get(sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
        let w = seq.width as u32;
        let h = seq.height as u32;
        let out_transfer = Self::display_transfer(project);
        // Render encoded frame into RGBA via Metal (includes dissolve, grade, LUT, CoreText titles),
        // then run GPU scope histograms on the exact monitor signal!
        let (rgba, _) =
            self.render_frame_rgba(project, sequence_id, frame_idx, project_dir, true, None)?;
        let layer = MetalLayer::from_rgba(w, h, &rgba, out_transfer);
        self.gpu.compute_scopes(w, h, &[layer], None, out_transfer)
    }

    /// Composite a Before (committed) vs After (proposed) split wipe directly onto a native `CAMetalLayer*`.
    /// # Safety
    /// `ca_metal_layer` must be a valid `CAMetalLayer*` or null.
    pub unsafe fn present_compare_to_metal_layer(
        &mut self,
        before_project: &Project,
        after_project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        wipe_fraction: f32,
        project_dir: &Path,
        ca_metal_layer: *mut std::ffi::c_void,
    ) -> OvpResult<Vec<String>> {
        if ca_metal_layer.is_null() {
            return Ok(Vec::new());
        }
        let (before_rgba, w, h, warnings) = self.render_comparison_rgba(
            before_project,
            after_project,
            sequence_id,
            frame_idx,
            wipe_fraction,
            project_dir,
        )?;
        let layer = MetalLayer::from_rgba(w, h, &before_rgba, TransferMode::Linear);
        self.gpu
            .present_to_layer(w, h, &[layer], None, TransferMode::Linear, ca_metal_layer)?;
        Ok(warnings)
    }

    /// Compare the same moment in both cuts. The wipe spans the original
    /// canvas, even if the proposal changes orientation or picture rate.
    pub fn render_comparison_rgba(
        &mut self,
        before_project: &Project,
        after_project: &Project,
        sequence_id: &str,
        frame_idx: i64,
        wipe_fraction: f32,
        project_dir: &Path,
    ) -> OvpResult<(Vec<u8>, u32, u32, Vec<String>)> {
        let seq = before_project
            .sequences
            .get(sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
        let w = seq.width as u32;
        let h = seq.height as u32;
        let (mut before_rgba, mut warnings) = self.render_frame_rgba(
            before_project,
            sequence_id,
            frame_idx,
            project_dir,
            true,
            None,
        )?;
        let after = after_project
            .sequences
            .get(sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
        let after_frame = comparison_frame(frame_idx, seq.fps, after.fps)?;
        let (after_rgba, w2) = self.render_frame_rgba(
            after_project,
            sequence_id,
            after_frame,
            project_dir,
            true,
            None,
        )?;
        warnings.extend(w2);
        let after_rgba = fit_rgba_to_canvas(
            after_rgba,
            after.width as usize,
            after.height as usize,
            w as usize,
            h as usize,
        )?;
        let split_x = ((wipe_fraction.clamp(0.0, 1.0) * (w as f32)).round() as u32).min(w);
        for y in 0..h {
            let row_start = (y * w * 4) as usize;
            let split_off = row_start + (split_x * 4) as usize;
            let row_end = row_start + (w * 4) as usize;
            before_rgba[split_off..row_end].copy_from_slice(&after_rgba[split_off..row_end]);
        }
        Ok((before_rgba, w, h, warnings))
    }

    pub fn write_contact_sheet_png(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frames: &[i64],
        project_dir: &Path,
        out_png: &Path,
    ) -> OvpResult<Vec<String>> {
        self.write_preview_png(project, sequence_id, frames, project_dir, out_png, 960)
    }

    /// Bounded sRGB previews. A single requested frame is a one-tile sheet.
    pub fn write_preview_png(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frames: &[i64],
        project_dir: &Path,
        out_png: &Path,
        max_width: u32,
    ) -> OvpResult<Vec<String>> {
        let (file, warnings) = self.stage_preview_png(
            project,
            sequence_id,
            frames,
            project_dir,
            out_png,
            max_width,
        )?;
        publish_png(file, out_png)?;
        Ok(warnings)
    }

    fn stage_preview_png(
        &mut self,
        project: &Project,
        sequence_id: &str,
        frames: &[i64],
        project_dir: &Path,
        out_png: &Path,
        max_width: u32,
    ) -> OvpResult<(tempfile::NamedTempFile, Vec<String>)> {
        if frames.is_empty() || frames.len() > 24 {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "contact sheet expects 1..24 frames",
            ));
        }
        let seq = project
            .sequences
            .get(sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
        let (sw, sh) = (seq.width as u32, seq.height as u32);
        let fw = sw.min(max_width.max(1));
        let fh = ((sh as u64 * fw as u64 + sw as u64 / 2) / sw as u64).max(1) as u32;
        let cols = (frames.len() as f64).sqrt().ceil() as u32;
        let rows = ((frames.len() as u32) + cols - 1) / cols;
        let cw = fw * cols;
        let ch = fh * rows;
        ovp_format::media_path::check_output(project_dir, project, out_png)?;
        let mut render = |f| {
            self.render_frame_rgba(
                project,
                sequence_id,
                f,
                project_dir,
                true,
                Some(TransferMode::Srgb),
            )
        };
        // An OCIO display transform may target a different output space.
        let tag_srgb = matches!(project.color, ColorConfig::Sdr { .. });
        if frames.len() == 1 && sw == fw {
            let (rgba, warnings) = render(frames[0])?;
            return Ok((stage_png(out_png, sw, sh, &rgba, tag_srgb)?, warnings));
        }
        let mut sheet = vec![0u8; (cw as usize) * (ch as usize) * 4];
        let mut warnings = Vec::new();

        for (i, &f) in frames.iter().enumerate() {
            let (rgba, w) = render(f)?;
            warnings.extend(w);
            let gx = (i as u32) % cols;
            let gy = (i as u32) / cols;
            for y in 0..fh {
                let sy = (2 * y + 1) * sh / (2 * fh);
                let dst = (((gy * fh + y) * cw + gx * fw) * 4) as usize;
                for x in 0..fw {
                    let sx = (2 * x + 1) * sw / (2 * fw);
                    let start = ((sy * sw + sx) * 4) as usize;
                    let out = dst + 4 * x as usize;
                    sheet[out..out + 4].copy_from_slice(&rgba[start..start + 4]);
                }
            }
        }
        Ok((stage_png(out_png, cw, ch, &sheet, tag_srgb)?, warnings))
    }

    pub fn audio_summary(
        &mut self,
        project: &Project,
        sequence_id: &str,
        start_frame: i64,
        end_frame: i64,
        project_dir: &Path,
    ) -> OvpResult<AudioAnalysis> {
        let seq = project
            .sequences
            .get(sequence_id)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, sequence_id))?;
        let fps = Rational::from_wire_positive(seq.fps)?;
        let s0 = frame_sample(start_frame, fps)?;
        let s1 = frame_sample(end_frame, fps)?;
        ovp_media::analyze_sequence(project, sequence_id, s0, s1, project_dir)
    }

    pub fn export_controlled(
        &mut self,
        project: &Project,
        sequence_id: &str,
        project_dir: &Path,
        out_path: &Path,
        preset: ExportPreset,
        progress: impl FnMut(i64, i64) -> OvpResult<()>,
    ) -> OvpResult<ExportReport> {
        self.export_range(
            project,
            sequence_id,
            project_dir,
            out_path,
            preset,
            None,
            progress,
        )
    }

    pub fn export_range(
        &mut self,
        project: &Project,
        sequence_id: &str,
        project_dir: &Path,
        out_path: &Path,
        preset: ExportPreset,
        range: Option<(i64, i64)>,
        progress: impl FnMut(i64, i64) -> OvpResult<()>,
    ) -> OvpResult<ExportReport> {
        let start = std::time::Instant::now();
        let previous = self.use_proxies;
        self.set_use_proxies(false);
        let result = self.export_master_inner(
            project,
            sequence_id,
            project_dir,
            out_path,
            preset,
            false,
            range,
            start,
            progress,
        );
        self.set_use_proxies(previous);
        result
    }

    /// Checked atomic master export: preflights media, renders all frames on Metal GPU + mixes exact
    /// B(0)..B(N) 48 kHz PCM audio, muxes to temp sibling, verifies frame count via ffprobe, then renames atomically!
    pub fn export_master(
        &mut self,
        project: &Project,
        sequence_id: &str,
        project_dir: &Path,
        out_path: &Path,
        preset: ExportPreset,
        keep_alpha: bool,
    ) -> OvpResult<ExportReport> {
        let t0 = std::time::Instant::now();
        // Checked master exports ALWAYS force original SHA-256-verified masters (never proxy media!)
        let prev_proxies = self.use_proxies;
        if prev_proxies {
            self.set_use_proxies(false);
        }
        let res = self.export_master_inner(
            project,
            sequence_id,
            project_dir,
            out_path,
            preset,
            keep_alpha,
            None,
            t0,
            |_, _| Ok(()),
        );
        if prev_proxies {
            self.set_use_proxies(true);
        }
        res
    }

    fn export_master_inner(
        &mut self,
        project: &Project,
        sequence_id: &str,
        project_dir: &Path,
        out_path: &Path,
        preset: ExportPreset,
        keep_alpha: bool,
        range: Option<(i64, i64)>,
        t0: std::time::Instant,
        mut progress: impl FnMut(i64, i64) -> OvpResult<()>,
    ) -> OvpResult<ExportReport> {
        ovp_format::media_path::check_output(project_dir, project, out_path)?;
        progress(0, 0)?;
        if let Some(seq) = project.sequences.get(sequence_id) {
            preset.check_dimensions(seq.width, seq.height)?;
        }
        let mut preflight = preflight_export(project, sequence_id, project_dir)?;
        let (first, end) = range.unwrap_or((0, preflight.total_frames));
        if first < 0 || first >= end || end > preflight.total_frames {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "Select a nonempty range within the timeline",
            ));
        }
        let fps = Rational::from_wire_positive(project.sequences[sequence_id].fps)?;
        let sample_start = frame_sample(first, fps)?;
        let sample_end = frame_sample(end, fps)?;
        if first != 0 || end != preflight.total_frames {
            preflight.render_digest =
                digest_json(&serde_json::json!([preflight.render_digest, first, end]))?;
            preflight.total_frames = end - first;
            preflight.total_audio_samples = sample_end - sample_start;
        }
        self.timing.clear();
        let total = preflight.total_frames;
        progress(0, total)?;
        self.ensure_display(project)?;
        if let Some(view) = self
            .display_processor
            .as_ref()
            .filter(|p| p.color() == &project.color)
        {
            view.verify()?;
        }
        let seq = &project.sequences[sequence_id];
        let w = seq.width as u32;
        let h = seq.height as u32;
        let fps_str = format!("{}/{}", seq.fps.n, seq.fps.d);
        let timescale = seq.fps.n.to_string();

        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
            }
        }
        let ext = out_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("mov");
        let parent = out_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let staging = tempfile::Builder::new()
            .prefix(".ovp-export-")
            .tempdir_in(parent)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        let tmp_out = staging.path().join(format!("master.{ext}"));
        let tmp_wav = staging.path().join("mix.wav");

        // Mix exact B(0)..B(total_frames) audio if sequence has enabled audio tracks
        if preflight.has_audio && preflight.total_audio_samples > 0 {
            ovp_media::bounce_checked(
                project,
                sequence_id,
                sample_start,
                sample_end,
                project_dir,
                &tmp_wav,
                || progress(0, total),
            )?;
        }

        let wide = matches!(
            preset,
            ExportPreset::ProresMezzanine
                | ExportPreset::MasterHdrPq10
                | ExportPreset::MasterHdrHlg10
        );
        let pix_in = if wide {
            "rgba64le"
        } else if keep_alpha {
            "rgba"
        } else {
            "rgb24"
        };
        let mut cmd = ovp_media::media_tool("ffmpeg");
        cmd.args([
            "-y",
            "-v",
            "error",
            "-f",
            "rawvideo",
            "-pixel_format",
            pix_in,
            "-video_size",
            &format!("{w}x{h}"),
            "-framerate",
            &fps_str,
            "-i",
            "pipe:0",
        ]);
        if preflight.has_audio && tmp_wav.exists() {
            cmd.args(["-i", tmp_wav.to_str().unwrap()]);
        }
        cmd.args(["-map", "0:v:0"]);
        if preflight.has_audio && tmp_wav.exists() {
            cmd.args(["-map", "1:a:0"]);
        } else {
            cmd.arg("-an");
        }

        let is_srgb_view = matches!(
            project.color,
            ColorConfig::Sdr {
                view: SdrView::Srgb,
                ..
            }
        );
        let trc_tag = if is_srgb_view {
            "iec61966-2-1"
        } else {
            "bt709"
        };

        match preset {
            ExportPreset::LosslessPngMov => {
                // PNG takes its color information from the incoming AVFrame.
                // Encoder flags alone can leave MOV without a transfer tag,
                // causing an sRGB movie to reopen as Rec.709.
                let color = format!(
                    "setparams=range=full:color_primaries=bt709:color_trc={trc_tag}:colorspace=gbr"
                );
                cmd.args([
                    "-vf",
                    &color,
                    "-movflags",
                    "+write_colr",
                    "-c:v",
                    "png",
                    "-pix_fmt",
                    pix_in,
                    "-threads:v",
                    "1",
                    "-r",
                    &fps_str,
                    "-fps_mode",
                    "cfr",
                    "-video_track_timescale",
                    &timescale,
                    "-movie_timescale",
                    &timescale,
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    trc_tag,
                    "-colorspace",
                    "rgb",
                    "-color_range",
                    "pc",
                ]);
                if preflight.has_audio && tmp_wav.exists() {
                    cmd.args(["-c:a", "pcm_s24le"]);
                }
            }
            ExportPreset::ProresMezzanine => {
                cmd.args([
                    "-c:v",
                    "prores_ks",
                    "-profile:v",
                    "3",
                    "-pix_fmt",
                    "yuv422p10le",
                    "-r",
                    &fps_str,
                    "-fps_mode",
                    "cfr",
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "bt709",
                    "-colorspace",
                    "bt709",
                    "-color_range",
                    "tv",
                ]);
                if preflight.has_audio && tmp_wav.exists() {
                    cmd.args(["-c:a", "pcm_s24le"]);
                }
            }
            ExportPreset::MasterSdr | ExportPreset::Review720 | ExportPreset::Share1080 => {
                if preset == ExportPreset::MasterSdr {
                    cmd.args(["-crf", "16", "-preset", "medium"]);
                } else {
                    cmd.args([
                        "-b:v",
                        if preset == ExportPreset::Review720 {
                            "3000k"
                        } else {
                            "8000k"
                        },
                        "-preset",
                        "fast",
                    ]);
                }
                cmd.args([
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                    "-r",
                    &fps_str,
                    "-fps_mode",
                    "cfr",
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "bt709",
                    "-colorspace",
                    "bt709",
                    "-color_range",
                    "tv",
                ]);
                if preflight.has_audio && tmp_wav.exists() {
                    cmd.args(["-c:a", "aac", "-b:a", "256k"]);
                }
            }
            ExportPreset::MasterHdrPq10 => {
                cmd.args([
                    "-c:v",
                    "libx265",
                    "-crf",
                    "16",
                    "-preset",
                    "medium",
                    "-tag:v",
                    "hvc1",
                    "-pix_fmt",
                    "yuv420p10le",
                    "-r",
                    &fps_str,
                    "-fps_mode",
                    "cfr",
                    "-color_primaries",
                    "bt2020",
                    "-color_trc",
                    "smpte2084",
                    "-colorspace",
                    "bt2020nc",
                    "-color_range",
                    "tv",
                ]);
                if preflight.has_audio && tmp_wav.exists() {
                    cmd.args(["-c:a", "aac", "-b:a", "320k"]);
                }
            }
            ExportPreset::MasterHdrHlg10 => {
                cmd.args([
                    "-c:v",
                    "libx265",
                    "-crf",
                    "16",
                    "-preset",
                    "medium",
                    "-tag:v",
                    "hvc1",
                    "-pix_fmt",
                    "yuv420p10le",
                    "-r",
                    &fps_str,
                    "-fps_mode",
                    "cfr",
                    "-color_primaries",
                    "bt2020",
                    "-color_trc",
                    "arib-std-b67",
                    "-colorspace",
                    "bt2020nc",
                    "-color_range",
                    "tv",
                ]);
                if preflight.has_audio && tmp_wav.exists() {
                    cmd.args(["-c:a", "aac", "-b:a", "320k"]);
                }
            }
        }
        // Explicit RGB → limited-range YUV conversion and frame metadata.
        // Encoder flags alone can leave primaries/transfer unspecified.
        if preset != ExportPreset::LosslessPngMov {
            let (matrix, pix, primaries, transfer, space) = match preset {
                ExportPreset::MasterHdrPq10 => {
                    ("bt2020", "yuv420p10le", "bt2020", "smpte2084", "bt2020nc")
                }
                ExportPreset::MasterHdrHlg10 => (
                    "bt2020",
                    "yuv420p10le",
                    "bt2020",
                    "arib-std-b67",
                    "bt2020nc",
                ),
                ExportPreset::ProresMezzanine => {
                    ("bt709", "yuv422p10le", "bt709", "bt709", "bt709")
                }
                _ => ("bt709", "yuv420p", "bt709", "bt709", "bt709"),
            };
            let (ow, oh) = preset.dimensions(w, h);
            let resize = if (w, h) == (ow, oh) {
                String::new()
            } else {
                format!("w={ow}:h={oh}:flags=lanczos:")
            };
            let filter = format!("scale={resize}out_color_matrix={matrix}:out_range=tv,format={pix},setsar=1,setparams=range=limited:color_primaries={primaries}:color_trc={transfer}:colorspace={space}");
            cmd.args([
                "-vf",
                &filter,
                "-movflags",
                "+write_colr",
                "-movie_timescale",
                "48000",
            ]);
        }
        cmd.arg(tmp_out.to_str().unwrap());
        // Do not let a full stderr pipe stop the encoder from consuming video.
        let diagnostics = staging.path().join("encoder.log");
        let log = File::create(&diagnostics)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        cmd.stdin(Stdio::piped()).stderr(log);

        let mut child = cmd.spawn().map_err(|e| {
            OvpError::new(
                ErrorCode::WorkerCrash,
                format!("failed to launch ffmpeg: {e}"),
            )
        })?;
        let mut stdin = worker_input(&mut child)?;

        // Decide encoded passthrough per frame, after resolving every layer.
        let tr_override = if preset == ExportPreset::MasterHdrPq10 {
            Some(TransferMode::Pq2084)
        } else if preset == ExportPreset::MasterHdrHlg10 {
            Some(TransferMode::Hlg)
        } else if matches!(
            preset,
            ExportPreset::MasterSdr
                | ExportPreset::Review720
                | ExportPreset::Share1080
                | ExportPreset::ProresMezzanine
        ) {
            Some(TransferMode::Rec709Scene)
        } else if is_srgb_view {
            Some(TransferMode::Srgb)
        } else {
            None
        };

        let mut rgb_scratch = if !keep_alpha && !wide {
            vec![0u8; (w as usize) * (h as usize) * 3]
        } else {
            Vec::new()
        };

        let render_result = (|| -> OvpResult<()> {
            for f in 0..preflight.total_frames {
                progress(f, total)?;
                let mut visited = vec![sequence_id.to_owned()];
                let (plan, warnings) = self.plan_scene(
                    project,
                    sequence_id,
                    first + f,
                    project_dir,
                    0,
                    &mut visited,
                )?;
                if let Some(reason) = warnings
                    .into_iter()
                    .find(|s| s.starts_with("Effect unavailable"))
                {
                    return Err(OvpError::new(ErrorCode::EffectUnavailable, reason));
                }
                let encoding = tr_override.unwrap_or_else(|| Self::output_transfer(project));
                let passthrough = preset == ExportPreset::LosslessPngMov
                    && !keep_alpha
                    && plan.captions.is_empty()
                    && matches!(project.color, ColorConfig::Sdr { .. })
                    && matches!(plan.contributions.as_slice(), [Contribution::Single { clip, item }]
                    if matches!(clip.source, ClipSource::Asset { .. })
                    && clip.effects.is_empty() && clip.fades.is_none()
                    && item.sw == w && item.sh == h && item.transfer_in == encoding);
                let transfer = if passthrough {
                    TransferMode::Linear
                } else {
                    encoding
                };
                let rgba =
                    self.composite_plan(project, &plan, transfer, !keep_alpha, wide, true)?;
                if keep_alpha || wide {
                    stdin.write_all(&rgba).map_err(|e| {
                        OvpError::new(ErrorCode::IoFailure, format!("ffmpeg pipe write: {e}"))
                    })?;
                } else {
                    for px in 0..(w as usize * h as usize) {
                        rgb_scratch[px * 3] = rgba[px * 4];
                        rgb_scratch[px * 3 + 1] = rgba[px * 4 + 1];
                        rgb_scratch[px * 3 + 2] = rgba[px * 4 + 2];
                    }
                    stdin.write_all(&rgb_scratch).map_err(|e| {
                        OvpError::new(ErrorCode::IoFailure, format!("ffmpeg pipe write: {e}"))
                    })?;
                }
            }
            Ok(())
        })();
        drop(stdin);
        if let Err(err) = render_result {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        let output = child
            .wait_with_output()
            .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, e.to_string()))?;
        let _ = fs::remove_file(&tmp_wav);
        if !output.status.success() {
            let _ = fs::remove_file(&tmp_out);
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                format!(
                    "ffmpeg mux failed: {}",
                    fs::read_to_string(&diagnostics)
                        .unwrap_or_default()
                        .chars()
                        .take(8192)
                        .collect::<String>()
                ),
            ));
        }

        progress(total, total)?;
        // Independent readback verification via ffprobe BEFORE atomic publication!
        let probe = ovp_media::media_tool("ffprobe")
            .args([
                "-v",
                "error",
                "-count_frames",
                "-show_entries",
                "stream=codec_type,codec_name,width,height,nb_read_frames,pix_fmt,color_transfer,color_primaries,color_space,sample_rate,time_base,duration_ts,channels",
                "-of",
                "json",
                tmp_out.to_str().unwrap(),
            ])
            .output()
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        let pjson: serde_json::Value = serde_json::from_slice(&probe.stdout)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        let streams = pjson["streams"]
            .as_array()
            .ok_or_else(|| OvpError::new(ErrorCode::WorkerCrash, "no streams in encoded master"))?;
        let stream = streams
            .iter()
            .find(|s| s["codec_type"] == "video")
            .ok_or_else(|| OvpError::new(ErrorCode::WorkerCrash, "no video in encoded master"))?;
        let verified_frames = stream["nb_read_frames"]
            .as_str()
            .and_then(|n| n.parse::<i64>().ok())
            .unwrap_or(0);
        if preflight.has_audio {
            let audio = streams
                .iter()
                .find(|s| s["codec_type"] == "audio")
                .ok_or_else(|| {
                    OvpError::new(ErrorCode::WorkerCrash, "no audio in encoded master")
                })?;
            let valid_audio = audio["sample_rate"] == "48000"
                && audio["time_base"] == "1/48000"
                && audio["channels"] == 2
                && audio["duration_ts"] == preflight.total_audio_samples
                && audio["nb_read_frames"]
                    .as_str()
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(0)
                    > 0;
            if !valid_audio {
                return Err(OvpError::new(
                    ErrorCode::WorkerCrash,
                    format!(
                        "expected {} stereo samples at 48 kHz, found {audio}",
                        preflight.total_audio_samples
                    ),
                ));
            }
        }
        if !probe.stderr.is_empty() || streams.len() != 1 + usize::from(preflight.has_audio) {
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                format!(
                    "master stream count or decode error: {}",
                    String::from_utf8_lossy(&probe.stderr)
                ),
            ));
        }
        let valid_encoding = match preset {
            ExportPreset::LosslessPngMov => {
                stream["codec_name"] == "png"
                    && stream["pix_fmt"] == pix_in
                    && stream["color_primaries"] == "bt709"
                    && stream["color_transfer"] == trc_tag
                    && stream["color_space"] == "gbr"
            }
            ExportPreset::ProresMezzanine
            | ExportPreset::MasterSdr
            | ExportPreset::Review720
            | ExportPreset::Share1080 => {
                stream["color_transfer"] == "bt709"
                    && stream["color_primaries"] == "bt709"
                    && stream["color_space"] == "bt709"
                    && stream["pix_fmt"]
                        == if preset == ExportPreset::ProresMezzanine {
                            "yuv422p10le"
                        } else {
                            "yuv420p"
                        }
            }
            ExportPreset::MasterHdrPq10 | ExportPreset::MasterHdrHlg10 => {
                stream["pix_fmt"] == "yuv420p10le"
                    && stream["color_primaries"] == "bt2020"
                    && stream["color_space"] == "bt2020nc"
                    && stream["color_transfer"]
                        == if preset == ExportPreset::MasterHdrPq10 {
                            "smpte2084"
                        } else {
                            "arib-std-b67"
                        }
            }
        };
        let (ow, oh) = preset.dimensions(w, h);
        if stream["width"] != ow || stream["height"] != oh {
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                format!("Expected {ow} × {oh} output. Encoded video metadata: {stream}"),
            ));
        }
        if !probe.status.success() || !valid_encoding {
            let _ = fs::remove_file(&tmp_out);
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                format!("unexpected master pixel format or color tags: {stream}"),
            ));
        }
        if verified_frames != preflight.total_frames {
            let _ = fs::remove_file(&tmp_out);
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                format!(
                    "export verification failed: decoded {verified_frames} != expected {}",
                    preflight.total_frames
                ),
            ));
        }

        // Windows FlushFileBuffers requires a writable handle. Reopen the
        // verified staging file without creating or truncating it.
        File::options()
            .read(true)
            .write(cfg!(windows))
            .open(&tmp_out)
            .and_then(|f| f.sync_all())
            .map_err(|e| {
                OvpError::new(
                    ErrorCode::IoFailure,
                    format!("Could not sync the verified master: {e}"),
                )
            })?;
        #[cfg(test)]
        if std::env::var("OVP_TEST_PUBLICATION").as_deref() == Ok("before") {
            std::process::exit(76);
        }
        progress(total, total)?;
        ovp_format::media_path::check_output(project_dir, project, out_path)?;
        fs::rename(&tmp_out, out_path)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        #[cfg(test)]
        if std::env::var("OVP_TEST_PUBLICATION").as_deref() == Ok("after") {
            std::process::exit(76);
        }
        #[cfg(unix)]
        File::open(parent).and_then(|f| f.sync_all()).map_err(|e| {
            OvpError::new(
                ErrorCode::IoFailure,
                format!("published master, directory sync failed: {e}"),
            )
        })?;

        Ok(ExportReport {
            output_path: out_path.display().to_string(),
            preset,
            project_revision: project.revision,
            render_digest: preflight.render_digest,
            sequence_id: sequence_id.into(),
            width: ow,
            height: oh,
            frames: preflight.total_frames,
            audio_samples: if preflight.has_audio {
                preflight.total_audio_samples
            } else {
                0
            },
            gpu_device: self.gpu.stats().device_name,
            verified_decoded_frames: verified_frames,
            elapsed_ms: t0.elapsed().as_millis() as u64,
        })
    }
}

fn fitted_size(sw: usize, sh: usize, w: usize, h: usize) -> (usize, usize) {
    let scale = (w as f64 / sw as f64).min(h as f64 / sh as f64);
    let dw = ((sw as f64 * scale).round() as usize).clamp(1, w);
    let dh = ((sh as f64 * scale).round() as usize).clamp(1, h);
    (dw, dh)
}

/// Find the target frame containing the source frame's start time. Rounding
/// to the closest cut boundary can advance a preview past the last picture.
pub fn comparison_frame(
    frame: i64,
    source: ovp_time::WireRational,
    target: ovp_time::WireRational,
) -> OvpResult<i64> {
    Ok(Rational::from_i64(frame)
        .checked_div(Rational::from_wire_positive(source)?)?
        .checked_mul(Rational::from_wire_positive(target)?)?
        .floor_i64()?)
}

/// Fit one RGBA frame into an opaque black canvas, preserving its aspect ratio.
pub fn fit_rgba_to_canvas(
    pixels: Vec<u8>,
    sw: usize,
    sh: usize,
    w: usize,
    h: usize,
) -> OvpResult<Vec<u8>> {
    if sw == 0
        || sh == 0
        || w == 0
        || h == 0
        || w.checked_mul(h).and_then(|n| n.checked_mul(4)).is_none()
        || sw.checked_mul(sh).and_then(|n| n.checked_mul(4)) != Some(pixels.len())
    {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "Invalid frame dimensions",
        ));
    }
    if (sw, sh) == (w, h) {
        return Ok(pixels);
    }
    let (dw, dh) = fitted_size(sw, sh, w, h);
    let mut out = [0, 0, 0, 255].repeat(w * h);
    for y in 0..dh {
        let sy = (2 * y + 1) * sh / (2 * dh);
        let row = ((h - dh) / 2 + y) * w + (w - dw) / 2;
        for x in 0..dw {
            let src = (sy * sw + (2 * x + 1) * sw / (2 * dw)) * 4;
            let dst = (row + x) * 4;
            out[dst..dst + 4].copy_from_slice(&pixels[src..src + 4]);
        }
    }
    Ok(out)
}

#[test]
fn compare_wipe_fits_smaller_and_larger_canvases() {
    for (w, h) in [(1, 1), (10, 10)] {
        let frame = fit_rgba_to_canvas([9, 8, 7, 255].repeat(w * h), w, h, 4, 2).unwrap();
        assert_eq!(
            frame,
            [0, 0, 0, 255, 9, 8, 7, 255, 9, 8, 7, 255, 0, 0, 0, 255].repeat(2)
        );
    }
    assert!(fit_rgba_to_canvas(vec![], 1, 1, 4, 4).is_err());
}

/// Still and audio deliveries share the same snapshot and output protection.
pub fn print_output(
    p: &Project,
    dir: &Path,
    output: &Path,
    kind: &str,
    id: &str,
    at: i64,
    mut protect: impl FnMut() -> OvpResult<()>,
) -> OvpResult<serde_json::Value> {
    let sid = &p.main_sequence_id;
    let extension = if kind == "still" { "png" } else { "wav" };
    if !output
        .extension()
        .and_then(|v| v.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(extension))
    {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            format!("Choose a .{extension} file"),
        ));
    }
    if kind != "still" {
        return ovp_media::print_audio::bounce(p, sid, dir, output, kind, id, protect);
    }
    protect()?;
    ovp_format::media_path::check_output(dir, p, output)?;
    let seq = &p.sequences[sid];
    if at < 0
        || at
            >= sequence_duration(seq)?
                .checked_mul(Rational::from_wire_positive(seq.fps)?)?
                .ceil_i64()?
    {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "Move the playhead inside the timeline.",
        ));
    }
    let mut renderer = SceneRenderer::new(true)?;
    renderer.set_use_proxies(false);
    // Keep the encoder's synced file until the final checks. Replacing an
    // intermediate file while its handle is open fails on Windows.
    let (stage, warnings) =
        renderer.stage_preview_png(p, sid, &[at], dir, output, seq.width as u32)?;
    protect()?;
    ovp_format::media_path::check_output(dir, p, output)?;
    publish_png(stage, output)?;
    Ok(serde_json::json!({"frame":at,"warnings":warnings}))
}

pub fn write_png_rgba(path: &Path, width: u32, height: u32, rgba: &[u8]) -> OvpResult<()> {
    publish_png(stage_png(path, width, height, rgba, false)?, path)
}

/// Only tag pixels that the compositor explicitly encoded with the sRGB transfer.
pub fn write_srgb_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> OvpResult<()> {
    publish_png(stage_png(path, width, height, rgba, true)?, path)
}

fn stage_png(
    path: &Path,
    width: u32,
    height: u32,
    rgba: &[u8],
    srgb: bool,
) -> OvpResult<tempfile::NamedTempFile> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
    let png = |e: png::EncodingError| OvpError::new(ErrorCode::IoFailure, e.to_string());
    // A failed PNG write must leave the previous image intact. Publishing
    // by rename also avoids truncating the target of a link.
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
    let mut enc = png::Encoder::new(&mut file, width, height);
    if srgb {
        enc.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    }
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(png)?;
    writer.write_image_data(rgba).map_err(png)?;
    writer.finish().map_err(png)?;
    file.as_file().sync_all().map_err(io)?;
    Ok(file)
}

fn publish_png(file: tempfile::NamedTempFile, path: &Path) -> OvpResult<()> {
    file.persist(path)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.error.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_domain::{validate_project, ProjectReducer};
    use ovp_format::{parse_dto, ClipSource, PlaceholderKind, Transaction};
    use tempfile::TempDir;

    #[test]
    fn custom_canvas_checks_only_restrict_420_master_presets() {
        use ExportPreset::*;
        for preset in [MasterSdr, MasterHdrPq10, MasterHdrHlg10] {
            preset.check_dimensions(1080, 1920).unwrap();
            for (width, height) in [(181, 320), (180, 321)] {
                let err = preset.check_dimensions(width, height).unwrap_err();
                assert_eq!(err.code, ErrorCode::InvalidInput);
                assert!(err.message.contains("Project Settings"));
            }
        }
        for preset in [ProresMezzanine, LosslessPngMov] {
            preset.check_dimensions(181, 321).unwrap();
        }
    }

    fn kit_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4")
    }

    #[test]
    fn compare_wipe_uses_matching_time_and_fits_the_proposed_canvas() {
        let root = kit_root().join("fixture");
        let before: Project =
            parse_dto(&fs::read_to_string(root.join("project.json")).unwrap()).unwrap();
        let mut after = before.clone();
        ovp_domain::conform::sequence(
            after.sequences.get_mut("main").unwrap(),
            ovp_time::WireRational { n: 30000, d: 1001 },
            180,
            320,
        )
        .unwrap();
        let mut renderer = SceneRenderer::new(true).unwrap();
        // Frame 50 begins halfway through frame 62 on the other clock.
        // Sampling frame 63 instead would show the following picture.
        let (pixels, _) = renderer
            .render_frame_rgba(&after, "main", 62, &root, true, None)
            .unwrap();
        let (wrong, _) = renderer
            .render_frame_rgba(&after, "main", 63, &root, true, None)
            .unwrap();
        assert!(
            pixels != wrong,
            "the test clip must vary between these frames"
        );
        let expected = fit_rgba_to_canvas(pixels, 180, 320, 320, 180).unwrap();
        let (wipe, w, h, _) = renderer
            .render_comparison_rgba(&before, &after, "main", 50, 0.0, &root)
            .unwrap();
        assert_eq!((w, h), (320, 180));
        assert!(wipe == expected, "comparison used the wrong time or canvas");
    }

    #[test]
    fn export_preflight_identifies_missing_and_changed_media() {
        let dir = TempDir::new().unwrap();
        let raw = fs::read_to_string(kit_root().join("fixture/project.json")).unwrap();
        let project: Project = parse_dto(&raw).unwrap();
        let (id, asset) = project.assets.first_key_value().unwrap();
        let path = dir.path().join(&asset.uri);
        for code in [ErrorCode::MediaMissing, ErrorCode::HashMismatch] {
            let err = preflight_export(&project, "main", dir.path()).unwrap_err();
            assert_eq!(err.code, code);
            assert_eq!(err.path.as_ref(), Some(id));
            assert!(err.message.contains(id) && err.message.contains(&asset.name));
            if code == ErrorCode::MediaMissing {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, b"a different clip with the same name").unwrap();
            }
        }
    }

    #[test]
    fn abrupt_export_exit_preserves_a_complete_master() {
        if let Some(path) = std::env::var_os("OVP_TEST_MASTER_PATH") {
            let dir = kit_root().join("fixture");
            let project: Project =
                parse_dto(&fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
            let mut renderer = SceneRenderer::new(true).unwrap();
            renderer
                .export_master(
                    &project,
                    "main",
                    &dir,
                    Path::new(&path),
                    ExportPreset::MasterSdr,
                    false,
                )
                .unwrap();
            panic!("expected to stop during master publication");
        }
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("edit.mov");
        fs::write(&path, b"old master").unwrap();
        for point in ["before", "after"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::abrupt_export_exit_preserves_a_complete_master",
                ])
                .env("OVP_TEST_MASTER_PATH", &path)
                .env("OVP_TEST_PUBLICATION", point)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(76));
            if point == "before" {
                assert_eq!(fs::read(&path).unwrap(), b"old master");
            }
        }
        let probe = ovp_media::media_tool("ffprobe")
            .args([
                "-v",
                "error",
                "-count_frames",
                "-show_entries",
                "stream=nb_read_frames",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "144");
    }

    #[test]
    fn metal_pipeline_passes_independent_python_frame_and_golden_dissolve_oracles() {
        let kit = kit_root();
        let fixture_dir = kit.join("fixture");
        let p0: Project =
            parse_dto(&fs::read_to_string(fixture_dir.join("project.json")).unwrap()).unwrap();
        let trim: Transaction =
            parse_dto(&fs::read_to_string(fixture_dir.join("trim.json")).unwrap()).unwrap();
        let extend: Transaction =
            parse_dto(&fs::read_to_string(fixture_dir.join("extend.json")).unwrap()).unwrap();

        let mut reducer = ProjectReducer::new(p0.clone(), "main").unwrap();
        let mut renderer = SceneRenderer::new(true).unwrap();
        let tmp = TempDir::new().unwrap();

        // 1. Export all 3 cuts (144, 96, 120) through our Metal + FFmpeg pipeline and verify
        // EVERY SINGLE FRAME & RGB BYTE with the kit's independent `fixture/check_frames.py --check`!
        let cuts = [(144, None), (96, Some(&trim)), (120, Some(&extend))];
        for (count, tx_opt) in cuts {
            if let Some(tx) = tx_opt {
                reducer.submit(tx, "human", false, None).unwrap();
            }
            let out_mov = tmp.path().join(format!("ovp-{count}.mov"));
            let rep = renderer
                .export_master(
                    &reducer.project,
                    "main",
                    &fixture_dir,
                    &out_mov,
                    ExportPreset::LosslessPngMov,
                    false,
                )
                .unwrap();
            assert_eq!(rep.verified_decoded_frames, count);

            let check = Command::new("python3")
                .args([
                    kit.join("fixture/check_frames.py").to_str().unwrap(),
                    "--check",
                    out_mov.to_str().unwrap(),
                    "--count",
                    &count.to_string(),
                ])
                .output()
                .unwrap();
            assert!(
                check.status.success(),
                "check_frames.py failed on {count}: {}",
                String::from_utf8_lossy(&check.stderr)
            );
        }

        // 2. Emit golden dissolve inputs via `golden/check_dissolve.py --emit`, build a real OVP v4
        // project with a 2-clip exposure + dissolve timeline, export via our Metal GPU renderer,
        // and certify with `golden/check_dissolve.py --check` (0 / 18,432 bad pixels!)!
        let gdir = tmp.path().join("golden_in");
        let emit = Command::new("python3")
            .args([
                kit.join("golden/check_dissolve.py").to_str().unwrap(),
                "--emit",
                gdir.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            emit.status.success(),
            "golden emit failed: {}",
            String::from_utf8_lossy(&emit.stderr)
        );

        let mut pa = ovp_media::probe_media_asset(gdir.join("a.mov"), "a.mov", Some("A"))
            .unwrap()
            .asset;
        let mut pb = ovp_media::probe_media_asset(gdir.join("b.mov"), "b.mov", Some("B"))
            .unwrap()
            .asset;
        for asset in [&mut pa, &mut pb] {
            if let Some(Stream::Video { color, .. }) = asset.streams.get_mut("picture") {
                *color = "srgb/rgb/full".into();
            }
        }

        // A occupies [0, 4) with 4-frame tail handle, B occupies [4, 8) with 4-frame head handle,
        // dissolve spans [0, 8) (before=4, after=4) with +1 EV linear exposure on A!
        let mut proj = p0.clone();
        proj.color = ColorConfig::Sdr {
            working: "linear-rec709".into(),
            view: SdrView::Srgb,
        };
        proj.assets = BTreeMap::from([("a".into(), pa), ("b".into(), pb)]);
        let seq = proj.sequences.get_mut("main").unwrap();
        seq.fps = ovp_time::WireRational::from_reduced(24, 1);
        seq.width = 128;
        seq.height = 32;
        seq.clips.clear();
        seq.clips.insert(
            "clipA".into(),
            Clip {
                name: "A".into(),
                track_id: "v1".into(),
                source: ClipSource::Asset {
                    asset_id: "a".into(),
                    stream_id: "picture".into(),
                },
                start: 0,
                length: 4,
                source_in: ovp_time::WireRational::from_reduced(0, 1),
                speed: ovp_time::WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::from([(
                    "exp".into(),
                    ovp_format::Effect {
                        effect_type: "color.exposure".into(),
                        version: "1.0.0".into(),
                        enabled: true,
                        params: BTreeMap::from([("stops".into(), serde_json::json!(1.0))]),
                        package_hash: None,
                    },
                )]),
                effect_order: vec!["exp".into()],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        seq.clips.insert(
            "clipB".into(),
            Clip {
                name: "B".into(),
                track_id: "v1".into(),
                source: ClipSource::Asset {
                    asset_id: "b".into(),
                    stream_id: "picture".into(),
                },
                start: 4,
                length: 4,
                source_in: ovp_time::WireRational::from_reduced(1, 6), // frame 4 of 8 -> 4 frames head handle!
                speed: ovp_time::WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        seq.transitions.insert(
            "dissolve1".into(),
            ovp_format::Transition {
                kind: TransitionKind::Dissolve,
                left: "clipA".into(),
                right: "clipB".into(),
                before: 4,
                after: 4,
            },
        );

        let metal_mov = tmp.path().join("metal-dissolve.mov");
        renderer
            .export_master(
                &proj,
                "main",
                &gdir,
                &metal_mov,
                ExportPreset::LosslessPngMov,
                true,
            )
            .unwrap();

        let reopened = ovp_media::probe_media_asset(&metal_mov, "golden.mov", None).unwrap();
        assert!(
            matches!(&reopened.asset.streams["picture"], Stream::Video { color, .. }
            if color == "srgb/rgb/full")
        );
        let verify = Command::new("python3")
            .args([
                kit.join("golden/check_dissolve.py").to_str().unwrap(),
                "--check",
                metal_mov.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            verify.status.success(),
            "golden/check_dissolve.py --check failed on Metal export!\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&verify.stdout),
            String::from_utf8_lossy(&verify.stderr)
        );

        // 3. Verify preflight blocks unresolved Placeholder clips with PLACEHOLDER_UNRESOLVED!
        let mut p_ph = p0.clone();
        let c = p_ph
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap();
        c.source = ClipSource::Placeholder {
            brief: "Shoot hero shot".into(),
            media_kind: PlaceholderKind::Video,
        };
        c.source_in = ovp_time::WireRational::from_reduced(0, 1);
        let err = preflight_export(&p_ph, "main", &fixture_dir).unwrap_err();
        assert_eq!(err.code, ErrorCode::PlaceholderUnresolved);
    }

    fn title_style() -> TextStyle {
        TextStyle {
            family: if cfg!(target_os = "macos") {
                "HelveticaNeue-Bold"
            } else {
                "OVP Manrope"
            }
            .into(),
            font_hash: "a".repeat(64),
            size_px: 140.0,
            rgba: "#FFFFFFFF".into(),
            align: TextAlign::Center,
        }
    }

    #[test]
    fn title_rendering_draws_an_upright_glyph() {
        let style = title_style();
        let check = |rgba: &[u8]| {
            assert_eq!(rgba.len(), 320 * 240 * 4);
            let (top, bottom) = rgba.split_at(320 * 120 * 4);
            let bright = |half: &[u8]| {
                half.chunks_exact(4)
                    .filter(|p| p[0] > 200 && p[3] > 200)
                    .count()
            };
            let (top, bottom) = (bright(top), bright(bottom));
            assert!(
                top > 200 && bottom > 0,
                "missing T crossbar or stem, top={top} bottom={bottom}"
            );
            assert!(
                top > bottom,
                "T crossbar must be in the upper half, top={top} bottom={bottom}"
            );
        };
        check(&rasterize_text_rgba(320, 240, "T", &style));
        // Exercise the portable outlines on Mac as well, even when CoreText succeeds.
        #[cfg(target_os = "macos")]
        check(&titles::draw(
            320,
            240,
            "T",
            &TextStyle {
                family: "OVP Manrope".into(),
                ..style
            },
            &titles::Motion::default(),
        ));
    }

    #[test]
    fn title_rendering_composites_over_video_and_updates_scopes() {
        let fixture_dir = kit_root().join("fixture");
        let p0: Project =
            parse_dto(&fs::read_to_string(fixture_dir.join("project.json")).unwrap()).unwrap();
        let mut proj = p0.clone();
        proj.styles.insert("st_title".into(), title_style());
        let seq = proj.sequences.get_mut("main").unwrap();
        seq.tracks.insert(
            "v2".into(),
            ovp_format::Track {
                name: "Titles".into(),
                kind: TrackKind::Video,
                locked: false,
                enabled: true,
                mix: None,
                extensions: None,
            },
        );
        seq.track_order.push("v2".into());
        seq.clips.insert(
            "title_1".into(),
            Clip {
                name: "Hero Title".into(),
                track_id: "v2".into(),
                source: ClipSource::Text {
                    text: "OVP STUDIO".into(),
                    style_id: "st_title".into(),
                },
                start: 0,
                length: 24,
                source_in: ovp_time::WireRational::from_reduced(0, 1),
                speed: ovp_time::WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        let style = proj.styles.get_mut("st_title").unwrap();
        style.family = "Unavailable OVP test font".into();
        style.font_hash = "b".repeat(64);
        let preflight = preflight_export(&proj, "main", &fixture_dir).unwrap();
        assert!(preflight.warnings.iter().any(|w| w.contains("OVP Manrope")));
        let style = proj.styles.get_mut("st_title").unwrap();
        style.family = "OVP Manrope".into();
        style.font_hash = font_fingerprint(&style.family);
        assert!(preflight_export(&proj, "main", &fixture_dir)
            .unwrap()
            .warnings
            .is_empty());
        validate_project(&proj).unwrap();

        let mut renderer = SceneRenderer::new(true).unwrap();
        let (base_frame, _) = renderer
            .render_frame_rgba(&p0, "main", 0, &fixture_dir, true, None)
            .unwrap();
        let (titled_frame, _) = renderer
            .render_frame_rgba(&proj, "main", 0, &fixture_dir, true, None)
            .unwrap();
        assert!(
            base_frame != titled_frame,
            "title on v2 must visibly modify the rendered frame"
        );

        let scopes = renderer
            .compute_frame_scopes(&proj, "main", 0, &fixture_dir)
            .unwrap();
        assert!(scopes.luma_wave.iter().any(|&v| v > 100));
        assert!(scopes.rgb_parade.iter().any(|&v| v > 100));
        assert!(scopes.vectorscope.iter().any(|&v| v > 100));
    }

    #[test]
    fn review_size_preserves_portrait_and_checks_encoded_dimensions() {
        assert_eq!(ExportPreset::Review720.dimensions(1080, 1920), (720, 1280));
        assert_eq!(ExportPreset::Share1080.dimensions(3840, 2160), (1920, 1080));
        assert_eq!(ExportPreset::Review720.dimensions(320, 180), (320, 180));
        let dir = kit_root().join("fixture");
        let mut p: Project =
            parse_dto(&fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
        let seq = p.sequences.get_mut("main").unwrap();
        seq.width = 1080;
        seq.height = 1920;
        let temp = TempDir::new().unwrap();
        let rep = SceneRenderer::new(false)
            .unwrap()
            .export_range(
                &p,
                "main",
                &dir,
                &temp.path().join("portrait.mp4"),
                ExportPreset::Review720,
                Some((0, 4)),
                |_, _| Ok(()),
            )
            .unwrap();
        assert_eq!(
            (rep.width, rep.height, rep.verified_decoded_frames),
            (720, 1280, 4)
        );
    }
    #[test]
    fn checked_range_preserves_frame_origin_and_duration() {
        let dir = kit_root().join("fixture");
        let p: Project = parse_dto(&fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("review.mov");
        let mut r = SceneRenderer::new(true).unwrap();
        r.set_use_proxies(true);
        let rep = r
            .export_range(
                &p,
                "main",
                &dir,
                &path,
                ExportPreset::LosslessPngMov,
                Some((17, 25)),
                |_, _| Ok(()),
            )
            .unwrap();
        assert_eq!(rep.verified_decoded_frames, 8);
        assert!(r.use_proxies());
        assert_ne!(
            rep.render_digest,
            render_dependency_digest(&p, "main").unwrap()
        );
        let data = fs::read(&path).unwrap();
        assert!(r
            .export_range(
                &p,
                "main",
                &dir,
                &path,
                ExportPreset::LosslessPngMov,
                Some((8, 8)),
                |_, _| Ok(())
            )
            .is_err());
        assert_eq!(data, fs::read(path).unwrap());
    }

    #[test]
    fn prores_proxy_preview_and_master_export_use_the_right_sources() {
        let fixture_dir = kit_root().join("fixture");
        let p0: Project =
            parse_dto(&fs::read_to_string(fixture_dir.join("project.json")).unwrap()).unwrap();
        let tmp = TempDir::new().unwrap();
        let mut renderer = SceneRenderer::new(true).unwrap();
        let asset_src = fixture_dir.join("media/numbered.mov");
        let sha = &p0.assets.values().next().unwrap().sha256;
        let proxy_dir = tmp.path().join("proj");
        fs::create_dir_all(proxy_dir.join("media")).unwrap();
        fs::copy(&asset_src, proxy_dir.join("media/numbered.mov")).unwrap();
        let pinfo =
            generate_prores_proxy(&proxy_dir, &proxy_dir.join("media/numbered.mov"), sha).unwrap();
        assert!(Path::new(&pinfo.proxy_path).exists());
        assert!(pinfo.size_bytes > 1024);

        renderer.set_use_proxies(true);
        assert!(renderer.use_proxies());
        let (proxy_preview, _) = renderer
            .render_frame_rgba(&p0, "main", 0, &proxy_dir, true, None)
            .unwrap();
        assert_eq!(renderer.decoder_telemetry()[0].codec_name, "prores");
        assert_eq!(
            proxy_preview.len(),
            (p0.sequences["main"].width * p0.sequences["main"].height * 4) as usize
        );

        // Checked master export MUST force original master and restore use_proxies=true afterward!
        let out_mov = tmp.path().join("master_from_proxy_mode.mov");
        let rep = renderer
            .export_master(
                &p0,
                "main",
                &proxy_dir,
                &out_mov,
                ExportPreset::LosslessPngMov,
                false,
            )
            .unwrap();
        assert_eq!(rep.verified_decoded_frames, 144);
        assert!(
            renderer.use_proxies(),
            "use_proxies flag must be restored after master export"
        );
    }

    #[test]
    fn unknown_effect_is_preserved_but_not_silently_exported() {
        let dir = kit_root().join("fixture");
        let mut p: Project =
            parse_dto(&fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
        let clip = p
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap();
        clip.effects.insert(
            "missing".into(),
            ovp_format::Effect {
                effect_type: "external.grain".into(),
                version: "2.0".into(),
                enabled: true,
                package_hash: Some("c".repeat(64)),
                params: BTreeMap::new(),
            },
        );
        clip.effect_order.push("missing".into());
        let mut editor = ProjectReducer::new(p, "main").unwrap();
        let tx: Transaction =
            parse_dto(&fs::read_to_string(dir.join("trim.json")).unwrap()).unwrap();
        editor.submit(&tx, "human", false, None).unwrap();
        assert_eq!(
            preflight_export(&editor.project, "main", &dir)
                .unwrap_err()
                .code,
            ErrorCode::EffectUnavailable
        );
        let mut renderer = SceneRenderer::new(true).unwrap();
        let (_, warnings) = renderer
            .render_frame_rgba(&editor.project, "main", 0, &dir, true, None)
            .unwrap();
        assert!(warnings.iter().any(|w| w.contains("external.grain")));
    }

    #[test]
    fn moving_before_cropping_changes_the_composited_pixels() {
        let dir = kit_root().join("fixture");
        let mut project: Project =
            parse_dto(&fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
        let mut renderer = SceneRenderer::new(true).unwrap();
        let clip = project
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap();
        for (id, typ, params) in [
            (
                "crop",
                "core.crop",
                serde_json::json!({"left":0.5,"right":0,"top":0,"bottom":0}),
            ),
            (
                "move",
                "core.transform",
                serde_json::json!({"x":0.25,"y":0,"scale":1,"rotation":0}),
            ),
        ] {
            clip.effects.insert(
                id.into(),
                ovp_format::Effect {
                    effect_type: typ.into(),
                    version: "1.0.0".into(),
                    enabled: true,
                    package_hash: None,
                    params: serde_json::from_value(params).unwrap(),
                },
            );
            clip.effect_order.push(id.into());
        }
        validate_project(&project).unwrap();
        let (a, _) = renderer
            .render_frame_rgba(&project, "main", 5, &dir, false, None)
            .unwrap();
        project
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .effect_order
            .reverse();
        let (b, _) = renderer
            .render_frame_rgba(&project, "main", 5, &dir, false, None)
            .unwrap();
        let solid = |v: &[u8]| v.chunks_exact(4).filter(|px| px[3] > 127).count();
        assert_ne!(
            solid(&a),
            solid(&b),
            "screen-space crop must see the previous pass"
        );
    }

    #[test]
    fn timewarp_variable_speed_and_live_ocio_view_lut_release_gate() {
        let kit = kit_root();
        let fixture_dir = kit.join("fixture");
        let p0: Project =
            parse_dto(&fs::read_to_string(fixture_dir.join("project.json")).unwrap()).unwrap();
        let mut renderer = SceneRenderer::new(true).unwrap();

        // 1. Keyframed core.timewarp (0.5x at frame 0 -> 2.0x at frame 40) advances source non-linearly
        let mut p_tw = p0.clone();
        let clip = p_tw
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap();
        clip.effects.insert(
            "tw1".into(),
            ovp_format::Effect {
                effect_type: "core.timewarp".into(),
                version: "1.0.0".into(),
                enabled: true,
                params: BTreeMap::from([(
                    "rate".into(),
                    serde_json::json!({
                        "keys": [
                            { "at": 0, "value": 0.5, "toNext": "linear" },
                            { "at": 40, "value": 2.0, "toNext": "hold" }
                        ]
                    }),
                )]),
                package_hash: None,
            },
        );
        clip.effect_order.push("tw1".into());
        assert_eq!(
            validate_project(&p_tw).unwrap_err().code,
            ErrorCode::SchemaInvalid
        );
        p_tw.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .effects
            .get_mut("tw1")
            .unwrap()
            .package_hash = ovp_domain::validate::studio_package("core.timewarp");
        assert_eq!(
            validate_project(&p_tw).unwrap_err().code,
            ErrorCode::SourceOutOfRange
        );
        p_tw.sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap()
            .length = 96;
        validate_project(&p_tw).unwrap();

        let (normal_f20, _) = renderer
            .render_frame_rgba(&p0, "main", 20, &fixture_dir, true, None)
            .unwrap();
        let (warped_f20, _) = renderer
            .render_frame_rgba(&p_tw, "main", 20, &fixture_dir, true, None)
            .unwrap();
        assert_ne!(
            normal_f20, warped_f20,
            "keyframed core.timewarp must sample a different source frame"
        );

        // 2. Live OCIO view 3D LUT pass on ColorConfig::Ocio visibly transforms rendered frame
        let cube_swap = "\
TITLE \"OCIO Swap\"
LUT_3D_SIZE 2
0.0 0.0 0.0
0.0 0.0 1.0
0.0 1.0 0.0
0.0 1.0 1.0
1.0 0.0 0.0
1.0 0.0 1.0
1.0 1.0 0.0
1.0 1.0 1.0
";
        let lut = CubeLut3D::parse_cube_str(cube_swap).unwrap();
        let mut p_ocio = p0.clone();
        p_ocio.color = ColorConfig::Ocio {
            config_hash: "a".repeat(64),
            working: "ACEScg".into(),
            display: "sRGB - Display".into(),
            view: "ACES 1.0 - SDR Video".into(),
        };
        let (without_lut, _) = renderer
            .render_frame_rgba(&p_ocio, "main", 5, &fixture_dir, true, None)
            .unwrap();
        renderer.set_ocio_view_lut("a".repeat(64), lut);
        let (with_lut, _) = renderer
            .render_frame_rgba(&p_ocio, "main", 5, &fixture_dir, true, None)
            .unwrap();
        renderer.clear_ocio_view_lut();
        assert_ne!(
            without_lut, with_lut,
            "live OCIO view 3D LUT must visibly transform OCIO-mode output"
        );
    }

    fn v4_text_style(rgba: &str, size_px: f64) -> TextStyle {
        TextStyle {
            family: "HelveticaNeue-Bold".into(),
            font_hash: "0".repeat(64),
            size_px,
            rgba: rgba.into(),
            align: TextAlign::Center,
        }
    }

    fn v4_text_clip(
        name: &str,
        track_id: &str,
        text: &str,
        style_id: &str,
        start: i64,
        length: i64,
    ) -> Clip {
        Clip {
            name: name.into(),
            track_id: track_id.into(),
            source: ClipSource::Text {
                text: text.into(),
                style_id: style_id.into(),
            },
            start,
            length,
            source_in: ovp_time::WireRational::from_reduced(0, 1),
            speed: ovp_time::WireRational::from_reduced(1, 1),
            enabled: true,
            effects: BTreeMap::new(),
            effect_order: vec![],
            link_group: None,
            extensions: None,
            fades: None,
        }
    }

    /// Opaque pixels of an overlay slate must survive a mid-dissolve composite untouched,
    /// and a disabled dissolve input must contribute transparent black (not its picture).
    #[test]
    fn overlay_track_survives_in_place_dissolve_and_disabled_inputs_stay_transparent() {
        let kit = kit_root();
        let fixture_dir = kit.join("fixture");
        let p0: Project =
            parse_dto(&fs::read_to_string(fixture_dir.join("project.json")).unwrap()).unwrap();
        let mut proj = p0;
        proj.color = ColorConfig::Sdr {
            working: "linear-rec709".into(),
            view: SdrView::Srgb,
        };
        proj.styles
            .insert("st_a".into(), v4_text_style("#FF0000FF", 48.0));
        proj.styles
            .insert("st_b".into(), v4_text_style("#0000FFFF", 48.0));
        // A short title leaves enough fully opaque glyph interiors at 64×36
        // even when the portable renderer scales the text to fit the frame.
        const OVERLAY: &str = "OVP";
        let style_over = v4_text_style("#FFFFFFFF", 48.0);
        proj.styles.insert("st_over".into(), style_over.clone());
        let seq = proj.sequences.get_mut("main").unwrap();
        seq.width = 64;
        seq.height = 36;
        seq.clips.clear();
        seq.transitions.clear();
        seq.tracks.insert(
            "v2".into(),
            ovp_format::Track {
                name: "Overlay".into(),
                kind: TrackKind::Video,
                locked: false,
                enabled: true,
                mix: None,
                extensions: None,
            },
        );
        seq.track_order.push("v2".into());
        seq.clips.insert(
            "clipA".into(),
            v4_text_clip("A", "v1", "BASE-A", "st_a", 0, 4),
        );
        seq.clips.insert(
            "clipB".into(),
            v4_text_clip("B", "v1", "BASE-B", "st_b", 4, 4),
        );
        seq.clips.insert(
            "over1".into(),
            v4_text_clip("Overlay", "v2", OVERLAY, "st_over", 0, 12),
        );
        seq.transitions.insert(
            "d1".into(),
            ovp_format::Transition {
                kind: TransitionKind::Dissolve,
                left: "clipA".into(),
                right: "clipB".into(),
                before: 4,
                after: 4,
            },
        );
        validate_project(&proj).unwrap();

        let mut renderer = SceneRenderer::new(true).unwrap();
        // Mid-dissolve frame with the overlay track present.
        let (mid_full, _) = renderer
            .render_frame_rgba(&proj, "main", 4, &fixture_dir, true, None)
            .unwrap();
        // Same frame with the overlay clip removed: the dissolve must still blend A/B.
        let mut proj_noover = proj.clone();
        proj_noover
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .remove("over1");
        let (mid_base, _) = renderer
            .render_frame_rgba(&proj_noover, "main", 4, &fixture_dir, true, None)
            .unwrap();
        assert_ne!(
            mid_full, mid_base,
            "overlay track must remain visible during an in-place dissolve"
        );

        // Every opaque overlay pixel must match the overlay slate exactly.
        let slate = rasterize_text_rgba(64, 36, OVERLAY, &style_over);
        let mut opaque = 0usize;
        for (i, px) in slate.chunks_exact(4).enumerate() {
            if px[3] == 255 {
                opaque += 1;
                assert_eq!(
                    &mid_full[i * 4..i * 4 + 4],
                    px,
                    "opaque overlay pixel {i} must survive the dissolve untouched"
                );
            }
        }
        assert!(
            opaque > 100,
            "overlay slate must cover a visible area (got {opaque})"
        );

        // After the dissolve the same overlay pixels must be byte-identical: the overlay
        // is preserved, not re-seated by the transition.
        let (late, _) = renderer
            .render_frame_rgba(&proj, "main", 9, &fixture_dir, true, None)
            .unwrap();
        for (i, px) in slate.chunks_exact(4).enumerate() {
            if px[3] == 255 {
                assert_eq!(
                    &late[i * 4..i * 4 + 4],
                    px,
                    "overlay pixel {i} must persist past the dissolve"
                );
            }
        }

        // A disabled dissolve input contributes transparent black: disabling B changes the blend.
        let mut proj_disabled = proj_noover.clone();
        proj_disabled
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("clipB")
            .unwrap()
            .enabled = false;
        let (mid_disabled, _) = renderer
            .render_frame_rgba(&proj_disabled, "main", 4, &fixture_dir, true, None)
            .unwrap();
        assert_ne!(
            mid_base, mid_disabled,
            "disabled dissolve input must render transparent, not as picture"
        );
    }

    /// Stills decode through the FFmpeg video decoder, nested sequences render at the mapped
    /// frame, and caption text composites above the picture independent of the layers below.
    #[test]
    fn still_nested_and_caption_tracks_composite_in_order() {
        let kit = kit_root();
        let fixture_dir = kit.join("fixture");
        let p0: Project =
            parse_dto(&fs::read_to_string(fixture_dir.join("project.json")).unwrap()).unwrap();
        let tmp = TempDir::new().unwrap();

        // Solid red still decoded through the existing FFmpeg video decoder (stream has no index).
        let (sw, sh) = (64u32, 36u32);
        let mut red = vec![0u8; (sw * sh * 4) as usize];
        for px in red.chunks_exact_mut(4) {
            px[0] = 255;
            px[3] = 255;
        }
        // Include a midtone. Saturated red alone cannot detect an unencoded linear output.
        red[4..8].copy_from_slice(&[128, 128, 128, 255]);
        let still_path = tmp.path().join("red.png");
        {
            let file = File::create(&still_path).unwrap();
            let mut enc = png::Encoder::new(file, sw, sh);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&red).unwrap();
        }
        let sha = sha256_file(&still_path).unwrap();

        let mut proj = p0;
        proj.color = ColorConfig::Sdr {
            working: "linear-rec709".into(),
            view: SdrView::Srgb,
        };
        proj.assets.insert(
            "still1".into(),
            ovp_format::Asset {
                name: "Red still".into(),
                uri: "red.png".into(),
                sha256: sha,
                streams: BTreeMap::from([(
                    "picture".into(),
                    Stream::Still {
                        width: 64,
                        height: 36,
                        color: "srgb/rgb/full".into(),
                    },
                )]),
                provenance: ovp_format::Provenance {
                    origin: ovp_format::ProvenanceOrigin::Import,
                    parents: Vec::new(),
                    recipe_hash: None,
                    provider: None,
                    model: None,
                    take: None,
                },
                extensions: None,
                reel: None,
                source_timecode: None,
                fingerprint: None,
                essence_hash: None,
            },
        );
        let style_cap = v4_text_style("#FFFFFFFF", 20.0);
        proj.styles.insert("st_cap".into(), style_cap.clone());
        let fps = proj.sequences["main"].fps.clone();
        proj.sequences.insert(
            "kid".into(),
            ovp_format::Sequence {
                name: "Kid".into(),
                fps: fps.clone(),
                width: 64,
                height: 36,
                track_order: vec!["kv1".into()],
                tracks: BTreeMap::from([(
                    "kv1".into(),
                    ovp_format::Track {
                        name: "KidVid".into(),
                        kind: TrackKind::Video,
                        locked: false,
                        enabled: true,
                        mix: None,
                        extensions: None,
                    },
                )]),
                clips: BTreeMap::from([(
                    "kid_text".into(),
                    v4_text_clip("Kid", "kv1", "KID", "st_cap", 0, 8),
                )]),
                markers: BTreeMap::new(),
                transitions: BTreeMap::new(),
                extensions: None,
            },
        );
        let seq = proj.sequences.get_mut("main").unwrap();
        seq.width = 64;
        seq.height = 36;
        seq.clips.clear();
        seq.transitions.clear();
        seq.tracks.insert(
            "cc1".into(),
            ovp_format::Track {
                name: "Captions".into(),
                kind: TrackKind::Caption,
                locked: false,
                enabled: true,
                mix: None,
                extensions: None,
            },
        );
        seq.track_order.push("cc1".into());
        seq.clips.insert(
            "still_c".into(),
            Clip {
                name: "Still".into(),
                track_id: "v1".into(),
                source: ClipSource::Asset {
                    asset_id: "still1".into(),
                    stream_id: "picture".into(),
                },
                start: 0,
                length: 4,
                source_in: ovp_time::WireRational::from_reduced(0, 1),
                speed: ovp_time::WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        seq.clips.insert(
            "nest_c".into(),
            Clip {
                name: "Nested".into(),
                track_id: "v1".into(),
                source: ClipSource::Sequence {
                    sequence_id: "kid".into(),
                },
                start: 4,
                length: 4,
                source_in: ovp_time::WireRational::from_reduced(0, 1),
                speed: ovp_time::WireRational::from_reduced(1, 1),
                enabled: true,
                effects: BTreeMap::new(),
                effect_order: vec![],
                link_group: None,
                extensions: None,
                fades: None,
            },
        );
        seq.clips.insert(
            "cap1".into(),
            v4_text_clip("Cap", "cc1", "CAPTION", "st_cap", 0, 8),
        );
        validate_project(&proj).unwrap();

        let project_dir = tmp.path();
        let mut renderer = SceneRenderer::new(true).unwrap();

        // Still frame: corner pixel outside the caption band stays exact sRGB red.
        let (still_frame, _) = renderer
            .render_frame_rgba(&proj, "main", 1, project_dir, true, None)
            .unwrap();
        assert_eq!(
            &still_frame[0..4],
            &[255, 0, 0, 255],
            "still must decode to its source color"
        );
        let export = project_dir.join("caption.mov");
        renderer
            .export_master(
                &proj,
                "main",
                project_dir,
                &export,
                ExportPreset::LosslessPngMov,
                false,
            )
            .unwrap();
        let decoded = ovp_media::media_tool("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&export)
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .output()
            .unwrap();
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        assert_eq!(decoded.stdout.len(), still_frame.len());
        assert_eq!(
            &decoded.stdout[4..8],
            &still_frame[4..8],
            "layered lossless output must match the encoded preview"
        );
        assert!(
            decoded.stdout[4].abs_diff(128) <= 2,
            "midgray must stay encoded"
        );
        let mut proj_nocap = proj.clone();
        proj_nocap
            .sequences
            .get_mut("main")
            .unwrap()
            .tracks
            .get_mut("cc1")
            .unwrap()
            .enabled = false;
        let (still_nocap, _) = renderer
            .render_frame_rgba(&proj_nocap, "main", 1, project_dir, true, None)
            .unwrap();
        assert_ne!(
            still_frame, still_nocap,
            "caption track must draw above the still picture"
        );

        // Nested picture: parent frame 5 maps to child frame 1 in linear working light.
        let (nested_frame, _) = renderer
            .render_frame_rgba(
                &proj_nocap,
                "main",
                5,
                project_dir,
                false,
                Some(TransferMode::Linear),
            )
            .unwrap();
        let mut repeated = proj_nocap.clone();
        let seq = repeated.sequences.get_mut("main").unwrap();
        seq.track_order.push("repeat".into());
        seq.tracks.insert("repeat".into(), seq.tracks["v1"].clone());
        let mut duplicate = seq.clips["nest_c"].clone();
        duplicate.track_id = "repeat".into();
        seq.clips.insert("second".into(), duplicate);
        preflight_export(&repeated, "main", project_dir).unwrap();
        renderer
            .render_frame_rgba(&repeated, "main", 5, project_dir, false, None)
            .unwrap();
        assert_eq!(renderer.nested_renders, 1);
        let (child_frame, _) = renderer
            .render_frame_rgba(
                &proj,
                "kid",
                1,
                project_dir,
                false,
                Some(TransferMode::Linear),
            )
            .unwrap();
        assert_eq!(
            nested_frame, child_frame,
            "nested sequence must render at the mapped child frame"
        );

        // Caption text is identical over the still and over the nested picture: it sits above both.
        let cap_slate = rasterize_text_rgba(64, 36, "CAPTION", &style_cap);
        let (nested_cap, _) = renderer
            .render_frame_rgba(&proj, "main", 5, project_dir, true, None)
            .unwrap();
        let mut opaque = 0usize;
        for (i, px) in cap_slate.chunks_exact(4).enumerate() {
            if px[3] == 255 {
                opaque += 1;
                assert_eq!(
                    &still_frame[i * 4..i * 4 + 4],
                    px,
                    "opaque caption pixel {i} must sit above the still"
                );
                assert_eq!(
                    &nested_cap[i * 4..i * 4 + 4],
                    &still_frame[i * 4..i * 4 + 4],
                    "caption pixel {i} must not depend on the picture below"
                );
            }
        }
        assert!(
            opaque > 50,
            "caption slate must cover a visible area (got {opaque})"
        );
    }
}

pub fn font_fingerprint(family: &str) -> String {
    titles::fingerprint(family)
}

fn font_changed(style: &TextStyle) -> bool {
    // Older demo titles carried all-zero or all-a placeholders.
    !style.font_hash.bytes().all(|c| c == b'0')
        && !style.font_hash.bytes().all(|c| c == b'a')
        && titles::fingerprint(&style.family) != style.font_hash
}
