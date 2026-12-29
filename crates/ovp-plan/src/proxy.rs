//! Per-camera ProRes preview media. Checked exports use original assets.

use ovp_format::{ErrorCode, OvpError, OvpResult};
use ovp_media::VideoDecoder;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyInfo {
    pub asset_sha256: String,
    pub proxy_path: String,
    pub codec: String,
    pub size_bytes: u64,
    pub elapsed_ms: u64,
}

fn proxy_uri(hash: &str) -> String {
    // Older proxies selected just one default video stream. Leave them alone.
    format!("cache/proxies/{hash}.v2.mov")
}

pub fn proxy_path_for(project_dir: &Path, asset_sha256: &str) -> PathBuf {
    project_dir.join(proxy_uri(asset_sha256))
}

fn proxy_track(hash: &str, index: i32) -> String {
    format!("ovp-{hash}-{index}")
}

#[derive(PartialEq)]
pub(super) struct ProxyStamp {
    project_dir: PathBuf,
    size: u64,
    modified: std::time::SystemTime,
}

impl ProxyStamp {
    pub(super) fn read(project_dir: &Path, hash: &str) -> Option<Self> {
        let path = proxy_path_for(project_dir, hash);
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        Some(Self {
            project_dir: project_dir.to_owned(),
            size: meta.len(),
            modified: meta.modified().ok()?,
        })
    }

    pub(super) fn open(&self, hash: &str, index: i32, hardware: bool) -> Option<VideoDecoder> {
        let path =
            ovp_format::media_path::resolve(&self.project_dir, &proxy_uri(hash), None).ok()?;
        VideoDecoder::open_proxy(&path, &proxy_track(hash, index), hardware).ok()
    }
}

/// Publish all timed cameras together. An audio or cover-art stream may
/// change container indices, so label every proxy by its original source.
pub fn generate_prores_proxy(
    project_dir: &Path,
    asset_path: &Path,
    asset_sha256: &str,
) -> OvpResult<ProxyInfo> {
    let t0 = std::time::Instant::now();
    if !ovp_format::is_valid_hash(asset_sha256) {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "Invalid proxy asset hash",
        ));
    }
    let indices = ovp_media::timed_video_indices(asset_path)?;
    let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
    let dst = proxy_path_for(project_dir, asset_sha256);
    let parent = dst.parent().unwrap();
    for folder in [project_dir.join("cache"), parent.to_owned()] {
        if folder.is_symlink() {
            return Err(OvpError::new(
                ErrorCode::PermissionDenied,
                "Use a project-local proxy cache.",
            ));
        }
        fs::create_dir_all(folder).map_err(io)?;
    }
    // Two imports can refer to the same source. Never share an encoder's
    // staging path, even when both requests come from one editor process.
    let tmp = tempfile::Builder::new()
        .suffix(".mov")
        .tempfile_in(parent)
        .map_err(io)?
        .into_temp_path();
    let encode = |encoder_args: &[&str], time_base: &str| {
        let mut cmd = ovp_media::media_tool("ffmpeg");
        cmd.args(["-nostdin", "-xerror", "-y", "-v", "error", "-i"])
            .arg(asset_path);
        for (nth, &index) in indices.iter().enumerate() {
            cmd.arg("-map")
                .arg(format!("0:{index}"))
                .arg(format!("-metadata:s:v:{nth}"))
                .arg(format!("handler_name={}", proxy_track(asset_sha256, index)));
        }
        cmd.args([
            "-vf",
            "scale='min(960,iw)':-2",
            "-fps_mode:v",
            "passthrough",
            "-enc_time_base:v",
            time_base,
        ]);
        cmd.args(encoder_args);
        cmd.arg("-an").arg(&tmp);
        cmd.output()
            .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, format!("ffmpeg proxy launch: {e}")))
    };
    let run_encode = |encoder_args: &[&str]| -> OvpResult<bool> {
        let mut out = encode(encoder_args, "demux")?;
        // FFmpeg 5 uses -1 for the input stream's time base. Retry only a
        // rejected option, never a failed encode or a broken source.
        if !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("Invalid time base: demux")
        {
            out = encode(encoder_args, "-1")?;
        }
        Ok(out.status.success()
            && indices.iter().all(|&index| {
                VideoDecoder::open_proxy(&tmp, &proxy_track(asset_sha256, index), false).is_ok()
            }))
    };

    let mut codec_used = "prores_videotoolbox (proxy)";
    let hw_ok = run_encode(&[
        "-c:v",
        "prores_videotoolbox",
        "-profile:v",
        "proxy",
        "-pix_fmt",
        "yuv422p10le",
    ])
    .unwrap_or(false);
    if !hw_ok {
        codec_used = "prores_ks (proxy)";
        let sw_ok = run_encode(&[
            "-c:v",
            "prores_ks",
            "-profile:v",
            "0",
            "-pix_fmt",
            "yuv422p10le",
        ])?;
        if !sw_ok {
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                "failed to transcode Apple ProRes 422 Proxy via ffmpeg",
            ));
        }
    }

    let size_bytes = fs::metadata(&tmp).map_err(io)?.len();
    // Rust's Windows rename can replace an open, delete-shared file on
    // supported volumes. Keep the previous proxy intact on publication failure.
    let staged = tmp.keep().map_err(|e| io(e.error))?;
    if let Err(error) = fs::rename(&staged, &dst) {
        let _ = fs::remove_file(&staged);
        return Err(io(error));
    }
    Ok(ProxyInfo {
        asset_sha256: asset_sha256.to_string(),
        proxy_path: dst.display().to_string(),
        codec: codec_used.to_string(),
        size_bytes,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

#[test]
fn prores_proxy_preview_tracks_camera_and_cache_changes_without_toggling() {
    use super::SceneRenderer;
    use ovp_format::{canonical_serialize, parse_dto, ClipSource, Project};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let source = dir.join("two angles.mov");
    // Audio comes first. The second camera is larger, marked as default
    // and on a different clock. The first camera skips a frame.
    let encoded = ovp_media::media_tool("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:d=1",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:size=160x90:rate=24:d=1",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=320x180:rate=30:d=1",
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-map",
            "2:v",
            "-c:a",
            "pcm_s16le",
            "-filter:v:0",
            "select='not(eq(n,3))'",
            "-fps_mode:v",
            "passthrough",
            "-c:v",
            "libx264",
            "-disposition:v:0",
            "0",
            "-disposition:v:1",
            "default",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(encoded.success());
    let mut p: Project = parse_dto(include_str!(
        "../../../OVP-Developer-Kit-v4/fixture/project.json"
    ))
    .unwrap();
    let input = ovp_media::probe_media_asset(&source, "two angles.mov", None).unwrap();
    let hash = input.asset.sha256.clone();
    let (digest, table) = &input.vfr_indices["picture"];
    fs::create_dir(dir.join("timing")).unwrap();
    fs::write(
        dir.join(format!("timing/{digest}.json")),
        canonical_serialize(table).unwrap(),
    )
    .unwrap();
    p.assets.insert("roll".into(), input.asset);
    let mut renderer = SceneRenderer::new(false).unwrap();
    renderer.set_use_proxies(true);
    let frame = |renderer: &mut SceneRenderer, project: &mut Project, id: &str| {
        let clip = project
            .sequences
            .get_mut("main")
            .unwrap()
            .clips
            .get_mut("opening")
            .unwrap();
        clip.length = 12;
        clip.source_in.n = 0;
        clip.source = ClipSource::Asset {
            asset_id: "roll".into(),
            stream_id: id.into(),
        };
        renderer
            .render_frame_rgba(project, "main", 3, dir, true, None)
            .unwrap()
    };
    let (original, _) = frame(&mut renderer, &mut p, "picture");
    let info = generate_prores_proxy(dir, &source, &hash).unwrap();
    let output = ovp_media::probe_media_asset(&info.proxy_path, "proxy.mov", None).unwrap();
    assert_eq!(output.vfr_indices["picture"].1.pts.len(), table.pts.len());
    for (id, channel) in [("picture", 0), ("picture_1", 2)] {
        let (pixels, _) = frame(&mut renderer, &mut p, id);
        let center = 4 * (90 * 320 + 160);
        assert!(
            pixels[center + channel] > 220 && pixels[center + 2 - channel] < 20,
            "{id}"
        );
        assert!(renderer
            .decoder_telemetry()
            .iter()
            .all(|d| d.codec_name == "prores"));
    }
    // Re-encode with both camera decoders open. The next seek follows the
    // newly published file, and deleting it must fall back without a toggle.
    let fresh = generate_prores_proxy(dir, &source, &hash).unwrap();
    assert_eq!(fresh.proxy_path, info.proxy_path);
    let (blue, _) = frame(&mut renderer, &mut p, "picture_1");
    assert!(blue[4 * (90 * 320 + 160) + 2] > 220);
    assert!(renderer
        .decoder_telemetry()
        .iter()
        .all(|d| d.codec_name == "prores"));
    fs::remove_file(&info.proxy_path).unwrap();
    assert!(frame(&mut renderer, &mut p, "picture").0 == original);
    // A different movie renamed to the cache path has no matching track.
    fs::copy(&source, &info.proxy_path).unwrap();
    let (fallback, warnings) = frame(&mut renderer, &mut p, "picture");
    assert!(fallback == original);
    assert!(warnings.iter().any(|s| s.contains("Proxy unavailable")));
}
