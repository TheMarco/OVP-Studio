//! FFmpeg software and hardware decoder bridge, SHA-256 & OVP-FP1 fast fingerprint,
//! ffprobe ingest (per-stream duration/startOffset/sampleCount), and VFR index generator.

mod audio_cursor;
mod playback;
use ovp_audio::{mix_sequence_interval_windowed, AudioBuffer48k, MixReport, WindowedSource};
use ovp_format::{
    digest_serialize, Asset, Cadence, ClipSource, ErrorCode, OvpError, OvpResult, Project,
    Provenance, ProvenanceOrigin, Stream, TrackKind, TransitionKind,
};
use ovp_time::{PresentationIndex, Rational, WireRational};
pub use playback::SequencePlayback;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::{c_void, CStr, CString};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;

/// Prefer the signed tools packaged with Studio, including when Finder supplies
/// only the system PATH. Development builds use the configured toolchain.
pub fn media_tool(name: &str) -> Command {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent().filter(|p| p.ends_with("Contents/MacOS")) {
            let bundled = dir.join(name);
            if bundled.is_file() {
                return Command::new(bundled);
            }
        }
    }
    Command::new(name)
}

#[repr(C)]
struct OvpVideoDecoderRaw {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct OvpDecoderInfoRaw {
    width: i32,
    height: i32,
    time_base_num: i32,
    time_base_den: i32,
    fps_num: i32,
    fps_den: i32,
    hw_videotoolbox_enabled: i32,
    yuv_full_range: i32,
    color_trc: i32,
    codec_name: [std::os::raw::c_char; 64],
    frames_decoded: u64,
    hw_frames: u64,
    sw_frames: u64,
    hw_to_cpu_transfers: u64,
    last_decode_ms: f64,
    hardware_backend: [std::os::raw::c_char; 24],
    software_retries: u64,
}

extern "C" {
    fn ovp_vdec_open_track(
        path: *const std::os::raw::c_char,
        stream_index: i32,
        proxy_track: *const std::os::raw::c_char,
        proxy_handle: isize,
        try_hardware: i32,
        info: *mut OvpDecoderInfoRaw,
    ) -> *mut OvpVideoDecoderRaw;
    fn ovp_vdec_close(dec: *mut OvpVideoDecoderRaw);
    fn ovp_vdec_orientation(dec: *const OvpVideoDecoderRaw, rotation: *mut i32, flip_y: *mut i32);
    fn ovp_vdec_get_info(dec: *mut OvpVideoDecoderRaw, info: *mut OvpDecoderInfoRaw);
    fn ovp_vdec_decode_rgba_at_pts(
        dec: *mut OvpVideoDecoderRaw,
        target_pts: i64,
        out_rgba: *mut u8,
        actual_pts_out: *mut i64,
    ) -> i32;
    fn ovp_vdec_decode_hw_or_rgba_at_pts(
        dec: *mut OvpVideoDecoderRaw,
        target_pts: i64,
        out_cv_buf: *mut *mut c_void,
        actual_pts_out: *mut i64,
    ) -> i32;
    fn ovp_vdec_copy_cached_rgba(v: *mut OvpVideoDecoderRaw, data: *mut u8, bpp: i32) -> i32;
    fn ovp_cv_release(cv_pixel_buffer: *mut c_void);
    fn ovp_decode_audio_48k_planar(
        path: *const std::os::raw::c_char,
        stream_index: i32,
        out_left: *mut *mut f32,
        out_right: *mut *mut f32,
        out_samples: *mut i64,
        out_was_mono: *mut i32,
    ) -> i32;
    fn ovp_free_audio_buf(buf: *mut f32);

}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecoderTelemetry {
    pub width: u32,
    pub height: u32,
    pub time_base: WireRational,
    pub fps: WireRational,
    pub codec_name: String,
    pub hw_videotoolbox_enabled: bool,
    pub yuv_full_range: bool,
    pub frames_decoded: u64,
    pub hw_frames: u64,
    pub sw_frames: u64,
    pub hw_to_cpu_transfers: u64,
    pub last_decode_ms: f64,
    #[serde(default)]
    pub hardware_backend: Option<String>,
    #[serde(default)]
    pub software_retries: u64,
}

impl From<OvpDecoderInfoRaw> for DecoderTelemetry {
    fn from(r: OvpDecoderInfoRaw) -> Self {
        let codec_name = unsafe { CStr::from_ptr(r.codec_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let tb = Rational::new(r.time_base_num as i128, r.time_base_den.max(1) as i128)
            .unwrap_or(Rational::new(1, 24000).unwrap())
            .to_wire_nonneg()
            .unwrap_or(WireRational::from_reduced(1, 24000));
        let fps = Rational::new(r.fps_num.max(1) as i128, r.fps_den.max(1) as i128)
            .unwrap_or(Rational::new(24, 1).unwrap())
            .to_wire_nonneg()
            .unwrap_or(WireRational::from_reduced(24, 1));
        Self {
            width: r.width.max(0) as u32,
            height: r.height.max(0) as u32,
            time_base: tb,
            fps,
            codec_name,
            hw_videotoolbox_enabled: r.hw_videotoolbox_enabled != 0,
            yuv_full_range: r.yuv_full_range != 0,
            frames_decoded: r.frames_decoded,
            hw_frames: r.hw_frames,
            sw_frames: r.sw_frames,
            hw_to_cpu_transfers: r.hw_to_cpu_transfers,
            last_decode_ms: r.last_decode_ms,
            hardware_backend: (r.hardware_backend[0] != 0).then(|| {
                r.hardware_backend
                    .iter()
                    .take_while(|&&b| b != 0)
                    .map(|&b| b as u8 as char)
                    .collect()
            }),
            software_retries: r.software_retries,
        }
    }
}

/// RAII handle for a retained CoreVideo `CVPixelBufferRef` returned by VideoToolbox.
pub struct CvPixelBufferHandle {
    raw: *mut c_void,
}

unsafe impl Send for CvPixelBufferHandle {}

impl CvPixelBufferHandle {
    pub fn as_ptr(&self) -> *mut c_void {
        self.raw
    }
}

impl Drop for CvPixelBufferHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { ovp_cv_release(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

pub enum DecodedVideoFrame {
    ZeroCopyCv {
        buffer: CvPixelBufferHandle,
        width: u32,
        height: u32,
        actual_pts: i64,
        yuv_full_range: bool,
    },
    CpuRgba {
        pixels: Vec<u8>,
        width: u32,
        height: u32,
        actual_pts: i64,
    },
}

pub struct VideoDecoder {
    raw: *mut OvpVideoDecoderRaw,
    // FFmpeg borrows this handle until ovp_vdec_close runs in Drop.
    _proxy_file: Option<File>,
    width: u32,
    height: u32,
    time_base: Rational,
    yuv_full_range: bool,
}

unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    pub fn open(path: impl AsRef<Path>, stream_index: i32, try_hardware: bool) -> OvpResult<Self> {
        Self::open_track(path.as_ref(), stream_index, None, try_hardware)
    }

    /// Match a specific camera in a ProRes proxy. A missing track is an
    /// error so the caller can fall back to the verified source.
    pub fn open_proxy(path: &Path, track: &str, try_hardware: bool) -> OvpResult<Self> {
        let track = CString::new(track)
            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "invalid proxy track"))?;
        Self::open_track(path, -1, Some(track), try_hardware)
    }

    fn open_track(
        path: &Path,
        stream_index: i32,
        proxy: Option<CString>,
        try_hardware: bool,
    ) -> OvpResult<Self> {
        let cpath = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "path contains NUL"))?;
        let mut info = std::mem::MaybeUninit::<OvpDecoderInfoRaw>::zeroed();
        let try_hardware = try_hardware
            && std::env::var_os("OVP_VIDEO_DECODE").as_deref()
                != Some(std::ffi::OsStr::new("software"));
        // File::open allows delete sharing on Windows. FFmpeg's regular file
        // protocol can otherwise keep an active camera cache from being replaced.
        let proxy_file = proxy
            .as_ref()
            .map(|_| File::open(path))
            .transpose()
            .map_err(|e| OvpError::new(ErrorCode::MediaMissing, e.to_string()))?;
        #[cfg(windows)]
        let handle = proxy_file.as_ref().map_or(-1, |f| {
            use std::os::windows::io::AsRawHandle;
            f.as_raw_handle() as isize
        });
        #[cfg(unix)]
        let handle = proxy_file.as_ref().map_or(-1, |f| {
            use std::os::fd::AsRawFd;
            f.as_raw_fd() as isize
        });
        let raw = unsafe {
            ovp_vdec_open_track(
                cpath.as_ptr(),
                stream_index,
                proxy.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                handle,
                i32::from(try_hardware),
                info.as_mut_ptr(),
            )
        };
        if raw.is_null() {
            return Err(OvpError::new(
                ErrorCode::MediaMissing,
                format!("failed to open video stream in {}", path.display()),
            ));
        }
        let info = unsafe { info.assume_init() };
        let tb = Rational::new(
            info.time_base_num as i128,
            info.time_base_den.max(1) as i128,
        )?;
        Ok(Self {
            raw,
            _proxy_file: proxy_file,
            width: info.width as u32,
            height: info.height as u32,
            time_base: tb,
            yuv_full_range: info.yuv_full_range != 0,
        })
    }

    fn orientation(&self) -> (i32, bool) {
        let (mut rotation, mut flip_y) = (0, 0);
        unsafe { ovp_vdec_orientation(self.raw, &mut rotation, &mut flip_y) };
        (rotation, flip_y != 0)
    }

    pub fn telemetry(&self) -> DecoderTelemetry {
        let mut info = std::mem::MaybeUninit::<OvpDecoderInfoRaw>::zeroed();
        unsafe { ovp_vdec_get_info(self.raw, info.as_mut_ptr()) };
        DecoderTelemetry::from(unsafe { info.assume_init() })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn start_pts(&self) -> i64 {
        extern "C" {
            fn ovp_vdec_start_pts(decoder: *mut OvpVideoDecoderRaw) -> i64;
        }
        unsafe { ovp_vdec_start_pts(self.raw) }
    }

    pub fn time_base(&self) -> Rational {
        self.time_base
    }

    pub fn decode_rgba_at_seconds(
        &mut self,
        source_seconds: Rational,
    ) -> OvpResult<(Vec<u8>, i64)> {
        let target_pts = source_seconds.checked_div(self.time_base)?.floor_i64()?;
        let pts = self
            .start_pts()
            .checked_add(target_pts)
            .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "Video timestamp overflow"))?;
        self.decode_rgba_at_pts(pts)
    }

    pub fn decode_rgba_at_pts(&mut self, target_pts: i64) -> OvpResult<(Vec<u8>, i64)> {
        let mut rgba = vec![0u8; (self.width as usize) * (self.height as usize) * 4];
        let mut actual_pts = 0i64;
        let rc = unsafe {
            ovp_vdec_decode_rgba_at_pts(self.raw, target_pts, rgba.as_mut_ptr(), &mut actual_pts)
        };
        if rc != 0 {
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                format!("video decode failed at pts {target_pts} (rc={rc})"),
            ));
        }
        Ok((rgba, actual_pts))
    }

    /// Prefer zero-copy VideoToolbox `CVPixelBuffer` for direct Metal `CVMetalTextureCache` import;
    /// Software frames retain source precision as straight RGBA8 or RGBA64LE.
    pub fn decode_hw_or_rgba_at_pts(&mut self, target_pts: i64) -> OvpResult<DecodedVideoFrame> {
        let mut cv_ptr: *mut c_void = std::ptr::null_mut();
        let mut actual_pts = 0i64;
        let rc = unsafe {
            ovp_vdec_decode_hw_or_rgba_at_pts(self.raw, target_pts, &mut cv_ptr, &mut actual_pts)
        };
        if !matches!((rc, cv_ptr.is_null()), (0, false) | (4 | 8, true)) {
            return Err(OvpError::new(
                ErrorCode::WorkerCrash,
                format!("hw/sw video decode failed at pts {target_pts} (rc={rc})"),
            ));
        }
        if !cv_ptr.is_null() {
            Ok(DecodedVideoFrame::ZeroCopyCv {
                buffer: CvPixelBufferHandle { raw: cv_ptr },
                width: self.width,
                height: self.height,
                actual_pts,
                yuv_full_range: self.yuv_full_range,
            })
        } else {
            let mut fallback = vec![0u8; self.width as usize * self.height as usize * rc as usize];
            if unsafe { ovp_vdec_copy_cached_rgba(self.raw, fallback.as_mut_ptr(), rc) } != 0 {
                return Err(OvpError::new(
                    ErrorCode::WorkerCrash,
                    "CPU frame conversion failed",
                ));
            }
            Ok(DecodedVideoFrame::CpuRgba {
                pixels: fallback,
                width: self.width,
                height: self.height,
                actual_pts,
            })
        }
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { ovp_vdec_close(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

/// Decode an audio stream into exact 48 kHz planar `f32` stereo samples via FFmpeg `libswresample`.
pub fn decode_audio_48k(path: impl AsRef<Path>, stream_index: i32) -> OvpResult<AudioBuffer48k> {
    let cpath = CString::new(path.as_ref().to_string_lossy().as_bytes())
        .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "path contains NUL"))?;
    let mut ptr_l: *mut f32 = std::ptr::null_mut();
    let mut ptr_r: *mut f32 = std::ptr::null_mut();
    let mut count: i64 = 0;
    let mut was_mono: i32 = 0;
    let rc = unsafe {
        ovp_decode_audio_48k_planar(
            cpath.as_ptr(),
            stream_index,
            &mut ptr_l,
            &mut ptr_r,
            &mut count,
            &mut was_mono,
        )
    };
    if rc != 0 {
        return Err(OvpError::new(
            ErrorCode::MediaMissing,
            format!(
                "failed to decode audio stream {stream_index} in {} (rc={rc})",
                path.as_ref().display()
            ),
        ));
    }
    let n = count.max(0) as usize;
    let left = if n > 0 && !ptr_l.is_null() {
        unsafe { std::slice::from_raw_parts(ptr_l, n) }.to_vec()
    } else {
        Vec::new()
    };
    let right = if n > 0 && !ptr_r.is_null() {
        unsafe { std::slice::from_raw_parts(ptr_r, n) }.to_vec()
    } else {
        Vec::new()
    };
    unsafe {
        if !ptr_l.is_null() {
            ovp_free_audio_buf(ptr_l);
        }
        if !ptr_r.is_null() {
            ovp_free_audio_buf(ptr_r);
        }
    }
    Ok(AudioBuffer48k {
        left,
        right,
        is_mono: was_mono != 0,
    })
}

/// Decode a bounded window of an audio stream into exact 48 kHz planar `f32`
/// stereo samples. `start_sample`/`num_samples` are 48 kHz output positions
/// from stream start; sample values are identical to [`decode_audio_48k`],
/// only peak memory is bounded. Returns a (possibly short) buffer starting
/// at `start_sample.max(0)`; positions past end-of-stream decode as a short
/// buffer and mix as silence.
pub fn decode_audio_48k_window(
    path: impl AsRef<Path>,
    stream_index: i32,
    start_sample: i64,
    num_samples: i64,
) -> OvpResult<AudioBuffer48k> {
    let start_sample = start_sample.max(0);
    if num_samples <= 0 {
        return Ok(AudioBuffer48k::silence(0));
    }
    audio_cursor::Windows::default().read(path.as_ref(), stream_index, start_sample, num_samples)
}

/// Maximum nested-sequence depth followed while collecting decode windows
/// (matches the mixer; deeper nests render silence there too).
const MAX_FILE_NEST_DEPTH: u32 = 16;

fn collect_audio_windows(
    project: &Project,
    sequence_id: &str,
    start_sample: i64,
    end_sample: i64,
    out: &mut BTreeMap<(String, String), Vec<(i64, i64)>>,
    visiting: &mut Vec<String>,
    depth: u32,
) -> OvpResult<()> {
    if depth > MAX_FILE_NEST_DEPTH || visiting.iter().any(|v| v == sequence_id) {
        return Ok(());
    }
    let seq = project.sequences.get(sequence_id).ok_or_else(|| {
        OvpError::new(
            ErrorCode::NotFound,
            format!("sequence {sequence_id} not found"),
        )
    })?;
    visiting.push(sequence_id.to_string());
    for track_id in &seq.track_order {
        match seq.tracks.get(track_id) {
            Some(t) if t.kind == TrackKind::Audio && t.enabled => {}
            _ => continue,
        };
        let transitions: Vec<_> = seq
            .transitions
            .values()
            .filter(|t| {
                t.kind == TransitionKind::EqualPower
                    && seq
                        .clips
                        .get(&t.left)
                        .is_some_and(|c| &c.track_id == track_id)
            })
            .collect();
        for (clip_id, clip) in seq
            .clips
            .iter()
            .filter(|(_, c)| &c.track_id == track_id && c.enabled)
        {
            let clip_lo = start_sample.max(clip.start);
            let clip_hi = end_sample.min(clip.start + clip.length);
            // Transition windows overlapping the interval also read this
            // clip (when it is the left or right side of the transition).
            let mut lo = if clip_lo < clip_hi {
                clip_lo - clip.start
            } else {
                i64::MAX
            };
            let mut hi = if clip_lo < clip_hi {
                clip_hi - clip.start
            } else {
                i64::MIN
            };
            for trn in &transitions {
                if trn.left != *clip_id && trn.right != *clip_id {
                    continue;
                }
                // Like the mixer, the transition window may read this clip
                // past its own end (crossfade handles): do not clamp the
                // transition-extended range to the clip length here.
                let cut = seq.clips[&trn.left].start + seq.clips[&trn.left].length;
                let w_lo = start_sample.max(cut - trn.before);
                let w_hi = end_sample.min(cut + trn.after);
                if w_lo < w_hi {
                    lo = lo.min(w_lo - clip.start);
                    hi = hi.max(w_hi - clip.start);
                }
            }
            if lo >= hi {
                continue;
            }
            match &clip.source {
                ClipSource::Asset {
                    asset_id,
                    stream_id,
                } => {
                    let stream = project
                        .assets
                        .get(asset_id)
                        .and_then(|a| a.streams.get(stream_id));
                    let (off_sec, speed) = match stream {
                        Some(Stream::Audio { start_offset, .. }) => (
                            start_offset
                                .and_then(|w| Rational::from_wire_nonneg(w).ok())
                                .map(|r| r.to_f64())
                                .unwrap_or(0.0),
                            Rational::from_wire_positive(clip.speed)
                                .unwrap_or(Rational::ONE)
                                .to_f64(),
                        ),
                        _ => continue,
                    };
                    let origin = Rational::from_wire_nonneg(clip.source_in)
                        .unwrap_or(Rational::ZERO)
                        .to_f64();
                    let base = (origin - off_sec) * (ovp_time::AUDIO_RATE as f64);
                    // +2 samples covers the fractional lerp neighbour.
                    let halo = if speed == 1.0 {
                        0
                    } else {
                        ovp_audio::halo_for_speed(speed)
                    };
                    let w_lo = ((base + (lo as f64) * speed).floor() as i64).saturating_sub(halo);
                    let w_hi = ((base + ((hi - 1).max(lo) as f64) * speed).ceil() as i64)
                        .saturating_add(halo + 2);
                    if w_hi > 0 {
                        out.entry((asset_id.clone(), stream_id.clone()))
                            .or_default()
                            .push((w_lo.max(0), w_hi));
                    }
                }
                ClipSource::Sequence {
                    sequence_id: nested,
                } => {
                    let origin = Rational::from_wire_nonneg(clip.source_in)
                        .unwrap_or(Rational::ZERO)
                        .to_f64();
                    let speed = Rational::from_wire_positive(clip.speed)
                        .unwrap_or(Rational::ONE)
                        .to_f64();
                    let base = origin * (ovp_time::AUDIO_RATE as f64);
                    let halo = if speed == 1.0 {
                        0
                    } else {
                        ovp_audio::halo_for_speed(speed)
                    };
                    let n_lo = ((base + lo as f64 * speed).floor() as i64)
                        .saturating_sub(halo)
                        .max(0);
                    let n_hi = ((base + hi as f64 * speed).ceil() as i64)
                        .saturating_add(2 + halo)
                        .max(0);
                    if n_lo < n_hi {
                        collect_audio_windows(
                            project,
                            nested,
                            n_lo,
                            n_hi,
                            out,
                            visiting,
                            depth + 1,
                        )?;
                    }
                }
                _ => {}
            }
        }
    }
    visiting.pop();
    Ok(())
}

/// Run the shared mixer in bounded windows for delivery and analysis.
pub fn mix_chunks<'a>(
    project: &'a Project,
    sequence_id: &'a str,
    start: i64,
    end: i64,
    dir: &'a Path,
) -> OvpResult<impl Iterator<Item = OvpResult<(AudioBuffer48k, MixReport)>> + 'a> {
    if start < 0 || end < start || !project.sequences.contains_key(sequence_id) {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "invalid mix range or sequence",
        ));
    }
    const BLOCK: i64 = 48000 * 30;
    let mut windows = audio_cursor::Windows::default();
    Ok((start..end).step_by(BLOCK as usize).map(move |pos| {
        mix_with_windows(
            project,
            sequence_id,
            pos,
            pos.saturating_add(BLOCK).min(end),
            dir,
            &mut windows,
        )
    }))
}

pub fn analyze_sequence(
    project: &Project,
    sequence_id: &str,
    start: i64,
    end: i64,
    dir: &Path,
) -> OvpResult<ovp_audio::AudioAnalysis> {
    analyze_sequence_controlled(project, sequence_id, start, end, dir, || true)
}

pub fn analyze_sequence_controlled(
    project: &Project,
    sequence_id: &str,
    start: i64,
    end: i64,
    dir: &Path,
    keep_running: impl Fn() -> bool,
) -> OvpResult<ovp_audio::AudioAnalysis> {
    if start < 0 || end < start || !project.sequences.contains_key(sequence_id) {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "invalid analysis range or sequence",
        ));
    }
    let mut meter = ovp_audio::AudioAnalyzer::new(start);
    let mut windows = audio_cursor::Windows::default();
    const BLOCK: i64 = 48000;
    for pos in (start..end).step_by(BLOCK as usize) {
        if !keep_running() {
            return Err(OvpError::new(ErrorCode::Cancelled, "Analysis cancelled"));
        }
        let (part, _) = mix_with_windows(
            project,
            sequence_id,
            pos,
            pos.saturating_add(BLOCK).min(end),
            dir,
            &mut windows,
        )?;
        meter.push(&part);
    }
    Ok(meter.finish())
}

pub mod print_audio;

/// Publish only a complete bounce. The caller receives the peak over all windows.
pub fn bounce_sequence(
    project: &Project,
    sequence_id: &str,
    start: i64,
    end: i64,
    dir: &Path,
    output: &Path,
) -> OvpResult<f32> {
    bounce_checked(project, sequence_id, start, end, dir, output, || Ok(()))
}

pub fn bounce_checked(
    project: &Project,
    sequence_id: &str,
    start: i64,
    end: i64,
    dir: &Path,
    output: &Path,
    check: impl FnMut() -> OvpResult<()>,
) -> OvpResult<f32> {
    bounce_guarded(project, sequence_id, start, end, dir, output, check, || {
        Ok(())
    })
}

/// Keep cancellation cheap per chunk. Check the export destination against
/// the live journal only at the start and just before publication.
#[allow(clippy::too_many_arguments)]
pub fn bounce_guarded(
    project: &Project,
    sequence_id: &str,
    start: i64,
    end: i64,
    dir: &Path,
    output: &Path,
    mut check: impl FnMut() -> OvpResult<()>,
    mut protect: impl FnMut() -> OvpResult<()>,
) -> OvpResult<f32> {
    protect()?;
    ovp_format::media_path::check_output(dir, project, output)?;
    let mut peak = 0.0f32;
    let chunks = mix_chunks(project, sequence_id, start, end, dir)?.map(|part| {
        check()?;
        let (samples, report) = part?;
        peak = peak.max(report.peak_linear);
        Ok(samples)
    });
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
    let staged = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
    ovp_audio::write_wav_chunks(staged.path(), (end - start) as usize, chunks)?;
    staged.as_file().sync_all().map_err(io)?;
    protect()?;
    ovp_format::media_path::check_output(dir, project, output)?;
    staged.persist(output).map_err(|e| io(e.error))?;
    Ok(peak)
}

/// Mix `[start_sample, end_sample)` of `sequence_id`, decoding only the
/// source windows it needs from approved, hash-verified files. Samples match
/// [`ovp_audio::mix_sequence_interval`] with fully-decoded sources.
pub fn mix_sequence_from_files(
    project: &Project,
    sequence_id: &str,
    start_sample: i64,
    end_sample: i64,
    project_dir: &Path,
) -> OvpResult<(AudioBuffer48k, MixReport)> {
    mix_with_windows(
        project,
        sequence_id,
        start_sample,
        end_sample,
        project_dir,
        &mut audio_cursor::Windows::default(),
    )
}

fn mix_with_windows(
    project: &Project,
    sequence_id: &str,
    start_sample: i64,
    end_sample: i64,
    project_dir: &Path,
    cache: &mut audio_cursor::Windows,
) -> OvpResult<(AudioBuffer48k, MixReport)> {
    if start_sample < 0 || end_sample < start_sample {
        return Err(OvpError::new(
            ErrorCode::InvalidInput,
            "invalid audio mix interval",
        ));
    }
    let mut windows: BTreeMap<(String, String), Vec<(i64, i64)>> = BTreeMap::new();
    let mut visiting = Vec::new();
    collect_audio_windows(
        project,
        sequence_id,
        start_sample,
        end_sample,
        &mut windows,
        &mut visiting,
        0,
    )?;
    let mut sources = BTreeMap::new();
    for ((asset_id, stream_id), spans) in &mut windows {
        let asset = match project.assets.get(asset_id) {
            Some(a) => a,
            None => continue,
        };
        let index = match asset.streams.get(stream_id) {
            Some(Stream::Audio { index, .. }) => *index,
            _ => continue,
        };
        let path = ovp_format::media_path::verified(project_dir, &asset.uri, &asset.sha256)?;
        // Adjacent edits may reference opposite ends of a long take. Never
        // allocate the gap between non-contiguous source intervals.
        spans.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::new();
        for &(lo, hi) in spans.iter() {
            if let Some(last) = merged.last_mut().filter(|p| p.1 >= lo) {
                last.1 = last.1.max(hi);
            } else {
                merged.push((lo, hi));
            }
        }
        let mut decoded = Vec::with_capacity(merged.len());
        for (lo, hi) in merged {
            let buffer = cache.read(&path, index as i32, lo, hi - lo)?;
            decoded.push(WindowedSource {
                buffer,
                base_sample: lo,
            });
        }
        sources.insert((asset_id.clone(), stream_id.clone()), decoded);
    }
    mix_sequence_interval_windowed(project, sequence_id, start_sample, end_sample, &sources)
}

// ---- Media identity: full SHA-256 + exact OVP-FP1 fast candidate fingerprint ----

pub fn sha256_file(path: impl AsRef<Path>) -> OvpResult<String> {
    ovp_format::media_path::content_hash(path.as_ref(), false, |_, _| {})
}

/// Exact V4 §4.8 #1 `OVP-FP1` fast candidate fingerprint (never authorizes relink without full SHA-256).
pub fn fingerprint_ovp_fp1(path: impl AsRef<Path>) -> OvpResult<String> {
    let mut f = File::open(path.as_ref()).map_err(|e| {
        OvpError::new(
            ErrorCode::MediaMissing,
            format!("{}: {e}", path.as_ref().display()),
        )
    })?;
    let size = f
        .metadata()
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?
        .len();
    let win = size.min(1_048_576);
    let offsets = [0u64, (size - win) / 2, size - win];

    let mut hasher = Sha256::new();
    hasher.update(b"OVP-FP1");
    hasher.update(size.to_be_bytes());
    let mut buf = vec![0u8; win as usize];
    for off in offsets {
        f.seek(SeekFrom::Start(off))
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        f.read_exact(&mut buf)
            .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
        hasher.update(off.to_be_bytes());
        hasher.update(win.to_be_bytes());
        hasher.update(&buf);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn parse_ffprobe_rat(s: &str) -> OvpResult<WireRational> {
    let (a, b) = s
        .split_once('/')
        .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, format!("invalid rational {s}")))?;
    let n: i128 = a
        .parse()
        .map_err(|_| OvpError::new(ErrorCode::InvalidInput, format!("bad num {s}")))?;
    let d: i128 = b
        .parse()
        .map_err(|_| OvpError::new(ErrorCode::InvalidInput, format!("bad den {s}")))?;
    Ok(Rational::new(n, d)?.to_wire_nonneg()?)
}

// Treat timecode as metadata. Unrecognized rates, labels and missing clocks
// leave the asset importable and allow waveform or manual alignment instead.
fn camera_clock(meta: &serde_json::Value) -> Option<ovp_format::SourceTimecode> {
    let stream = meta["streams"]
        .as_array()?
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)?;
    let text = stream["tags"]["timecode"]
        .as_str()
        .or_else(|| meta["format"]["tags"]["timecode"].as_str())?;
    let rate = parse_ffprobe_rat(stream["r_frame_rate"].as_str()?).ok()?;
    let nominal = match (rate.n, rate.d) {
        (n @ 1..=120, 1) => n,
        (24000 | 30000 | 60000, 1001) => rate.n / 1000,
        _ => return None,
    };
    let b = text.as_bytes();
    if b.len() != 11 || b[2] != b':' || b[5] != b':' || !matches!(b[8], b':' | b';') {
        return None;
    }
    let pair = |i: usize| -> Option<i64> {
        let digits = &b[i..i + 2];
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        Some(i64::from(digits[0] - b'0') * 10 + i64::from(digits[1] - b'0'))
    };
    let (hh, mm, ss, ff) = (pair(0)?, pair(3)?, pair(6)?, pair(9)?);
    if hh >= 24 || mm >= 60 || ss >= 60 || ff >= nominal {
        return None;
    }
    let minutes = hh * 60 + mm;
    let drop_frame = b[8] == b';';
    let mut start_frame = (minutes * 60 + ss) * nominal + ff;
    if drop_frame {
        let skip = match (rate.n, rate.d) {
            (30000, 1001) => 2,
            (60000, 1001) => 4,
            _ => return None,
        };
        if minutes % 10 != 0 && ss == 0 && ff < skip {
            return None;
        }
        start_frame -= skip * (minutes - minutes / 10);
    }
    Some(ovp_format::SourceTimecode {
        start_frame,
        rate,
        drop_frame,
    })
}

// Broadcast WAV stores the sample count since midnight at the recorded rate.
// Keep it exact rather than rounding a sample clock onto a video timebase.
fn recorder_clock(meta: &serde_json::Value) -> Option<WireRational> {
    if meta["format"]["format_name"] != "wav" {
        return None;
    }
    let sample = meta["format"]["tags"]["time_reference"]
        .as_str()?
        .parse::<u64>()
        .ok()?;
    let stream = meta["streams"]
        .as_array()?
        .iter()
        .find(|s| s["codec_type"] == "audio")?;
    let rate = stream["sample_rate"].as_str()?.parse::<u32>().ok()?;
    if rate == 0 || sample >= 86_400 * u64::from(rate) {
        return None;
    }
    Rational::new(sample.into(), rate.into())
        .ok()?
        .to_wire_nonneg()
        .ok()
}

#[test]
fn recording_clocks_reject_invalid_labels_and_preserve_drop_frame_and_samples() {
    use serde_json::json;
    let tc = |v: &str| {
        camera_clock(
            &json!({"streams":[{"codec_type":"video","tags":{"timecode":v},"r_frame_rate":"30000/1001"}]}),
        )
    };
    assert_eq!(tc("01:00:00;00").unwrap().start_frame, 107892);
    assert_eq!(tc("00:01:00;02").unwrap().start_frame, 1800);
    assert_eq!(tc("00:01:00:00").unwrap().start_frame, 1800);
    for bad in ["00:01:00;01", "00:00:00:30", "bad", "25:00:00:00"] {
        assert!(tc(bad).is_none())
    }
    let wav = json!({"streams":[{"codec_type":"audio","sample_rate":"44100"}],"format":{"format_name":"wav","tags":{"time_reference":"44101"}}});
    assert_eq!(
        recorder_clock(&wav),
        Some(WireRational { n: 44101, d: 44100 })
    );
}

#[derive(Debug, Clone)]
pub struct ProbedAsset {
    pub asset: Asset,
    pub vfr_indices: BTreeMap<String, (String, PresentationIndex)>,
}

/// ffprobe stream tags that force an explicit actionable refusal instead of a
/// silently wrong decode. Transfer/matrix/primary IDs follow FFmpeg names.
const HDR_TRANSFERS: &[&str] = &[
    "smpte2084",
    "smpte2084_1",
    "arib-std-b67",
    "smpte428",
    "smpte428_1",
];
const STILL_FORMATS: &[&str] = &[
    "png_pipe",
    "image2",
    "image2pipe",
    "mjpeg",
    "jpeg_pipe",
    "bmp_pipe",
    "tiff_pipe",
    "webp_pipe",
    "gif_pipe",
    "dpx_pipe",
    "exr_pipe",
];
const STILL_CODECS: &[&str] = &[
    "png",
    "mjpeg",
    "jpeg",
    "bmp",
    "tiff",
    "webp",
    "gif",
    "dpx",
    "exr",
    "photomjpeg",
];

/// Signed container-relative start of one stream in rational seconds, plus a
/// short raw-origin label preserved separately in probe metadata (V4 §4.1).
fn raw_stream_start_seconds(
    st: &serde_json::Value,
    tb_rat: Rational,
) -> OvpResult<(Rational, String)> {
    if let Some(pts) = st.get("start_pts").and_then(|v| v.as_i64()) {
        return Ok((
            Rational::from_i64(pts).checked_mul(tb_rat)?,
            pts.to_string(),
        ));
    }
    if let Some(s) = st
        .get("start_time")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
    {
        let r = Rational::new((s * 1_000_000.0).round() as i128, 1_000_000)?;
        return Ok((r, s.to_string()));
    }
    Ok((Rational::ZERO, "0".into()))
}

/// Nonnegative `startOffset` of one stream from the container zero; `None`
/// means exactly zero. Negative raw starts (edit lists, priming) are already
/// absorbed into the zero by the caller, never clamped here.
fn offset_from_zero(raw: Rational, zero: Rational) -> OvpResult<Option<WireRational>> {
    let off = raw.checked_sub(zero)?;
    if off.is_zero() {
        return Ok(None);
    }
    if off.is_negative() {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            "start below container zero",
        ));
    }
    Ok(Some(off.to_wire_nonneg()?))
}

/// True when every frame interval is identical (and the tail matches): the
/// avg/r mismatch that suggested VFR was a ffprobe estimate artifact, so the
/// stream stays CFR and no sidecar is written.
fn pts_is_uniform(pts: &[i64], end_exclusive: i64) -> bool {
    if pts.len() < 2 {
        return true;
    }
    let step = pts[1] - pts[0];
    step > 0
        && pts.windows(2).all(|w| w[1] - w[0] == step)
        && end_exclusive - pts[pts.len() - 1] == step
}

fn is_matroska(format_name: &str) -> bool {
    format_name
        .split(',')
        .any(|f| matches!(f.trim(), "matroska" | "webm"))
}

/// True for single-image inputs (png/jpeg stills, attached pictures): they
/// become `Stream::Still` with no duration/startOffset rather than a timed
/// video stream whose synthetic duration would break clip bounds (V4 §4.1).
fn is_still_stream(st: &serde_json::Value, format_name: &str) -> bool {
    if st
        .get("disposition")
        .and_then(|d| d.get("attached_pic"))
        .and_then(|v| v.as_i64())
        == Some(1)
    {
        return true;
    }
    let codec = st.get("codec_name").and_then(|v| v.as_str()).unwrap_or("");
    let frames = st
        .get("nb_frames")
        .and_then(|v| v.as_str())
        .or_else(|| st.get("nb_read_frames").and_then(|v| v.as_str()));
    let timeless = st.get("duration").is_none() && st.get("duration_ts").is_none();
    if STILL_FORMATS
        .iter()
        .any(|f| format_name.split(',').any(|g| g.trim() == *f))
    {
        return true;
    }
    // Matroska omits both fields even for long tracks of JPEG or PNG frames.
    // Treat those as timed video and let the presentation scan find the end.
    STILL_CODECS.contains(&codec)
        && (frames == Some("1") || (timeless && frames.is_none() && !is_matroska(format_name)))
}

/// Counter-clockwise display rotation bucket (0/90/180/270) from the
/// ffprobe Display Matrix side data, or the legacy clockwise `rotate` /
/// `rotation` stream tag. Only multiples of 90 degrees auto-apply.
fn display_rotation_ccw(st: &serde_json::Value, label: &str) -> OvpResult<i32> {
    let unsupported = |detail: String| {
        OvpError::new(
            ErrorCode::UnsupportedFeature,
            format!(
                "Stream {label}: {detail}. Please transcode to the correct orientation before importing."
            ),
        )
    };
    let mut ccw: Option<f64> = None;
    if let Some(side) = st.get("side_data_list").and_then(|v| v.as_array()) {
        for entry in side {
            if let Some(rot) = entry.get("rotation").and_then(|v| v.as_f64()) {
                ccw = Some(rot);
            }
        }
    }
    if ccw.is_none() {
        for tag in ["rotate", "rotation"] {
            let v = st
                .get("tags")
                .and_then(|t| t.get(tag))
                .and_then(|v| v.as_str().or_else(|| v.as_i64().map(|_| "")))
                .unwrap_or("0");
            let t = v.parse::<f64>().unwrap_or(0.0);
            if t != 0.0 {
                ccw = Some(-t); // legacy tag is clockwise
                break;
            }
        }
    }
    let rot = ccw.unwrap_or(0.0);
    let mut r = rot % 360.0;
    if r < 0.0 {
        r += 360.0;
    }
    for o in [0, 90, 180, 270] {
        if (r - o as f64).abs() < 0.01 {
            return Ok(o);
        }
    }
    Err(unsupported(format!(
        "rotation {rot}° is not a multiple of 90° and cannot be auto-applied"
    )))
}

/// FFprobe reports the angle of the first axis even for a reflection.
/// Read the 2×2 basis so a vertical flip with a zero angle is recorded too.
fn display_reflected(st: &serde_json::Value) -> bool {
    fn axis(row: &str) -> Option<(i64, i64)> {
        let mut values = row.split_once(':')?.1.split_whitespace();
        let x = values.next()?.parse::<i32>().ok()?;
        let y = values.next()?.parse::<i32>().ok()?;
        Some((i64::from(x), i64::from(y)))
    }
    let Some(side) = st["side_data_list"].as_array() else {
        return false;
    };
    side.iter()
        .filter_map(|entry| entry["displaymatrix"].as_str())
        .any(|matrix| {
            let mut axes = matrix.lines().filter_map(axis);
            matches!((axes.next(), axes.next()), (Some((a, b)), Some((c, d))) if a * d < b * c)
        })
}

/// Square-pixel display dimensions: resample by SAR, then swap for 90/270°.
/// Matches the decoder's display raster exactly (same rounding).
fn display_dimensions(
    st: &serde_json::Value,
    w: i64,
    h: i64,
    ccw: i32,
    label: &str,
) -> OvpResult<(i64, i64)> {
    let unsupported = |detail: String| {
        OvpError::new(
            ErrorCode::UnsupportedFeature,
            format!(
                "Stream {label}: {detail}. Please transcode to square-pixel SDR BT.709 with the correct orientation before importing."
            ),
        )
    };
    let mut dw = w;
    if let Some(sar) = st.get("sample_aspect_ratio").and_then(|v| v.as_str()) {
        if !matches!(sar, "1:1" | "0:1" | "") {
            let (a, b) = sar
                .split_once(':')
                .ok_or_else(|| unsupported(format!("unparsable SAR {sar:?}")))?;
            let num: i64 = a
                .parse()
                .map_err(|_| unsupported(format!("unparsable SAR {sar:?}")))?;
            let den: i64 = b
                .parse()
                .map_err(|_| unsupported(format!("unparsable SAR {sar:?}")))?;
            if num <= 0 || den <= 0 {
                return Err(unsupported(format!("unparsable SAR {sar:?}")));
            }
            if num != den {
                let r = (w as i128 * num as i128 + (den as i128) / 2) / den as i128;
                if r <= 0 || r > 32768 {
                    return Err(unsupported(format!(
                        "unsupported display width from SAR {sar}"
                    )));
                }
                dw = r as i64;
            }
        }
    }
    if dw <= 0 || dw > 32768 || h <= 0 || h > 32768 {
        return Err(unsupported(format!("unsupported coded dimensions {w}x{h}")));
    }
    Ok(if ccw == 90 || ccw == 270 {
        (h, dw)
    } else {
        (dw, h)
    })
}

fn probed_raster(
    st: &serde_json::Value,
    w: i64,
    h: i64,
    id: &str,
    notes: &mut Vec<(String, String)>,
    still: Option<(&Path, i32)>,
) -> OvpResult<(i64, i64)> {
    let (rotation, reflected) = if let Some((file, index)) = still {
        // A photo's display matrix may only exist on the decoded frame.
        // Ask the same decoder used for project playback and export.
        VideoDecoder::open(file, index, false)?.orientation()
    } else {
        (display_rotation_ccw(st, id)?, display_reflected(st))
    };
    let (dw, dh) = display_dimensions(st, w, h, rotation, id)?;
    let color = color_source_note(st);
    if reflected || rotation != 0 || (dw, dh) != (w, h) || color.is_some() {
        let flip = if reflected { "vflip " } else { "" };
        let mut note = format!("coded {w}x{h} {flip}rot{rotation} -> {dw}x{dh}");
        if let Some(src) = color {
            note.push_str(&format!(" {src}"));
        }
        notes.push((id.to_owned(), note));
    }
    Ok((dw, dh))
}

/// Original NCLC triple when a common SDR BT.601/BT.2020 source converts to
/// a supported profile; `None` for native BT.709/unset tags.
fn color_source_note(st: &serde_json::Value) -> Option<String> {
    let field = |k: &str| st.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let space = field("color_space");
    let prim = field("color_primaries");
    let remapped = matches!(space, "smpte170m" | "bt470bg" | "bt2020nc")
        || matches!(prim, "bt470bg" | "smpte170m" | "smpte240m" | "bt2020");
    remapped.then(|| format!("color {}:{}:{}", field("color_transfer"), space, prim))
}

/// Cadence from actual timestamp intervals: non-uniform spacing is VFR even
/// when the container average and max rates agree; uniform spacing is CFR.
fn cadence_from_intervals(pts: &[i64], end_exclusive: i64) -> Cadence {
    if pts_is_uniform(pts, end_exclusive) {
        Cadence::Cfr
    } else {
        Cadence::Vfr
    }
}

/// Resolve the versioned SDR profile ID (V4 §4.1 color registry) or refuse
/// with an actionable `UnsupportedFeature` error when the decoder cannot
/// reproduce the source: HDR transfers/metadata, unsupported transfer,
/// matrix, or primaries, or a non-90° rotation. Common SDR BT.601 and
/// BT.2020 (SDR transfer) sources convert in the decoder and map to the
/// matching SDR profile; display rotation and non-square pixels auto-apply
/// through [`display_dimensions`]. Never guess across HDR.
fn sdr_color_profile(st: &serde_json::Value, label: &str) -> OvpResult<String> {
    let field = |k: &str| st.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let trc = field("color_transfer");
    let space = field("color_space");
    let prim = field("color_primaries");
    let pix = field("pix_fmt");
    let range = field("color_range");
    let unsupported = |detail: String| {
        OvpError::new(
            ErrorCode::UnsupportedFeature,
            format!(
                "Stream {label}: {detail}. Please transcode to square-pixel SDR BT.709 with the correct orientation before importing."
            ),
        )
    };
    if HDR_TRANSFERS.contains(&trc.as_str()) {
        return Err(unsupported(format!("HDR transfer {trc:?} is not decoded")));
    }
    if !matches!(
        trc.as_str(),
        "" | "unspecified"
            | "bt709"
            | "iec61966-2-1"
            | "linear"
            | "gamma22"
            | "smpte170m"
            | "bt2020-10"
            | "bt2020-12"
    ) {
        return Err(unsupported(format!("unsupported transfer {trc:?}")));
    }
    // Common SDR BT.601 and BT.2020 matrices convert in the decoder.
    if !matches!(
        space.as_str(),
        "" | "unspecified" | "bt709" | "rgb" | "gbr" | "smpte170m" | "bt470bg" | "bt2020nc"
    ) {
        return Err(unsupported(format!("unsupported matrix {space:?}")));
    }
    if !matches!(
        prim.as_str(),
        "" | "unspecified" | "bt709" | "bt470bg" | "smpte170m" | "smpte240m" | "bt2020"
    ) {
        return Err(unsupported(format!("unsupported primaries {prim:?}")));
    }
    if let Some(side) = st.get("side_data_list").and_then(|v| v.as_array()) {
        for entry in side {
            let kind = entry
                .get("side_data_type")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if kind.contains("Mastering")
                || kind.contains("Content Light")
                || kind.contains("Dolby")
                || kind.contains("DOVI")
            {
                return Err(unsupported(format!(
                    "HDR side data {kind:?} is not decoded"
                )));
            }
        }
    }
    if trc == "iec61966-2-1" || (label.starts_with("still") && trc.is_empty()) {
        return Ok("srgb/rgb/full".into());
    }
    if pix.starts_with("rgb") || pix.starts_with("gbr") || pix == "rgba" {
        return Ok("bt709/rgb/full".into());
    }
    // Full-range camera YUV is expanded to RGB by the decoder. V4 has
    // no full-range YUV profile. Keep the original range in probe metadata.
    if range == "pc" {
        return Ok("bt709/rgb/full".into());
    }
    Ok("bt709/yuv/limited".into())
}

/// Read a portable VFR sidecar (`timing/<indexHash>.json`) from disk.
pub fn read_vfr_sidecar(path: impl AsRef<Path>) -> OvpResult<PresentationIndex> {
    let bytes = std::fs::read(path.as_ref())
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, format!("vfr sidecar unreadable: {e}")))?;
    ovp_format::parse_dto(
        std::str::from_utf8(&bytes)
            .map_err(|_| OvpError::new(ErrorCode::SchemaInvalid, "VFR sidecar is not UTF-8"))?,
    )
}

/// Check a decoded sidecar against the render contract (V4 §4.8¶5): canonical
/// digest equals the stream's `index_hash`, plus asset/stream identity. The
/// monotonicity and coverage checks themselves run inside `lookup_verified`.
pub fn check_vfr_sidecar(
    index: &PresentationIndex,
    asset_hash: &str,
    stream_id: &str,
    expected_index_hash: &str,
) -> OvpResult<()> {
    let digest = digest_serialize(index)?;
    if digest != expected_index_hash {
        return Err(OvpError::new(
            ErrorCode::HashMismatch,
            format!(
                "vfr sidecar digest {digest} != stream index_hash {expected_index_hash}; re-probe or re-import the sidecar"
            ),
        ));
    }
    if index.asset_hash != asset_hash || index.stream_id != stream_id {
        return Err(OvpError::new(
            ErrorCode::HashMismatch,
            "vfr sidecar assetHash/streamId mismatch; sidecar belongs to another stream",
        ));
    }
    if index.pts.is_empty() {
        return Err(OvpError::new(
            ErrorCode::MissingIndex,
            "vfr sidecar has empty pts table",
        ));
    }
    Ok(())
}

/// Exact presentation tick for normalized source seconds `t` (V4 §4.8¶5):
/// the largest PTS ≤ `origin + t / timeBase`; fails outside coverage.
/// Feed the returned tick to `decode_rgba_at_pts` / `decode_hw_or_rgba_at_pts`.
pub fn vfr_frame_pts(
    index: &PresentationIndex,
    asset_hash: &str,
    stream_id: &str,
    source_seconds: Rational,
) -> OvpResult<i64> {
    let pos = index.lookup_verified(asset_hash, stream_id, source_seconds)?;
    index.pts.get(pos).copied().ok_or_else(|| {
        OvpError::new(
            ErrorCode::SourceOutOfRange,
            "vfr lookup position outside pts table",
        )
    })
}

/// Probe a local media file via `ffprobe` + SHA-256 + `OVP-FP1` into a schema-valid V4 `Asset`
/// with exact per-stream `duration`, optional `startOffset`, audio `sampleCount`, and VFR index.
pub fn probe_media_asset(
    path: impl AsRef<Path>,
    relative_uri: &str,
    display_name: Option<&str>,
) -> OvpResult<ProbedAsset> {
    let path = path.as_ref();
    probe_media_asset_with_progress(path, relative_uri, display_name, |_| {})
}

/// Original container indices, excluding cover art and still images, exactly
/// as at import. A single asset may carry several selectable camera angles.
pub fn timed_video_indices(path: &Path) -> OvpResult<Vec<i32>> {
    let meta = probe_metadata(path)?;
    let format = meta["format"]["format_name"].as_str().unwrap_or("");
    let indices: Vec<_> = meta["streams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["codec_type"] == "video" && !is_still_stream(s, format))
        .filter_map(|s| i32::try_from(s["index"].as_u64()?).ok())
        .collect();
    if indices.is_empty() {
        return Err(OvpError::new(
            ErrorCode::StreamType,
            "Select a video asset to generate a proxy.",
        ));
    }
    Ok(indices)
}

fn probe_metadata(path: &Path) -> OvpResult<serde_json::Value> {
    let out = media_tool("ffprobe")
        .args([
            "-v",
            "error",
            "-of",
            "json",
            "-show_format",
            "-show_streams",
            path.to_str()
                .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "non-utf8 path"))?,
        ])
        .output()
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, format!("ffprobe failed: {e}")))?;
    if !out.status.success() {
        return Err(OvpError::new(
            ErrorCode::MediaMissing,
            format!("ffprobe error: {}", String::from_utf8_lossy(&out.stderr)),
        ));
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| OvpError::new(ErrorCode::IoFailure, format!("ffprobe json error: {e}")))?;
    Ok(meta)
}

/// Progress 0..79 hashes bytes, 80..99 probes metadata and presentation timing.
pub fn probe_media_asset_with_progress(
    path: &Path,
    relative_uri: &str,
    display_name: Option<&str>,
    mut progress: impl FnMut(i32),
) -> OvpResult<ProbedAsset> {
    let mut last = -1;
    let sha = ovp_format::media_path::content_hash(path, false, |n, total| {
        let pct = (n as u128 * 79 / total.max(1) as u128) as i32;
        if pct != last {
            progress(pct);
            last = pct;
        }
    })?;
    progress(80);
    let fp = fingerprint_ovp_fp1(path)?;

    let meta = probe_metadata(path)?;
    let raw_streams = meta["streams"]
        .as_array()
        .ok_or_else(|| OvpError::new(ErrorCode::MediaMissing, "no streams in media"))?;

    let format_name = meta["format"]["format_name"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let mut streams = BTreeMap::new();
    let mut vfr_indices = BTreeMap::new();
    let mut raw_origins: Vec<(String, Rational, String)> = Vec::new();
    let mut display_notes: Vec<(String, String)> = Vec::new();
    let mut vid_n = 0usize;
    let mut aud_n = 0usize;
    let mut still_n = 0usize;

    for (pos, st) in raw_streams.iter().enumerate() {
        progress(84 + (pos * 14 / raw_streams.len()) as i32);
        let ctype = st["codec_type"].as_str().unwrap_or("");
        let idx = st["index"].as_i64().unwrap_or(0);
        let tb = st["time_base"]
            .as_str()
            .and_then(|s| parse_ffprobe_rat(s).ok());
        let dur_ts = st["duration_ts"].as_i64();

        if ctype == "video" {
            if st["disposition"]["attached_pic"] == 1 {
                continue;
            }
            let w = st["width"].as_i64().unwrap_or(0);
            let h = st["height"].as_i64().unwrap_or(0);
            if w <= 0 || h <= 0 {
                continue;
            }
            if is_still_stream(st, &format_name) {
                let stream_id = if still_n == 0 {
                    "still".into()
                } else {
                    format!("still_{still_n}")
                };
                still_n += 1;
                let color = sdr_color_profile(st, &stream_id)?;
                let (dw, dh) = probed_raster(
                    st,
                    w,
                    h,
                    &stream_id,
                    &mut display_notes,
                    Some((path, idx as i32)),
                )?;
                streams.insert(
                    stream_id,
                    Stream::Still {
                        width: dw,
                        height: dh,
                        color,
                    },
                );
                continue;
            }
            let stream_id = if vid_n == 0 {
                "picture".into()
            } else {
                format!("picture_{vid_n}")
            };
            vid_n += 1;

            let tb = tb.unwrap_or(WireRational::from_reduced(1, 24000));
            let tb_rat = Rational::from_wire_positive(tb)?;
            let fps_str = st["avg_frame_rate"]
                .as_str()
                .filter(|s| *s != "0/0")
                .or_else(|| st["r_frame_rate"].as_str())
                .unwrap_or("24/1");
            let nom_fps = parse_ffprobe_rat(fps_str)?;
            let color = sdr_color_profile(st, &stream_id)?;
            let (dw, dh) = probed_raster(st, w, h, &stream_id, &mut display_notes, None)?;

            // Use one timestamp walk for all streams, irrespective of rate estimates.
            // Missing or ambiguous timestamps must not silently become CFR.
            let idx_doc = build_vfr_index(path, idx, &sha, &stream_id, tb, |percent| {
                progress(84 + ((pos * 100 + percent) * 14 / (raw_streams.len() * 100)) as i32);
            })?;
            // Matroska/WebM may omit stream timing or substitute the
            // audio start and whole file duration for a short video track.
            // The packet walk already measured both picture boundaries.
            let matroska = is_matroska(&format_name);
            let (raw, label) = if matroska {
                (
                    Rational::from_i64(idx_doc.origin).checked_mul(tb_rat)?,
                    idx_doc.origin.to_string(),
                )
            } else {
                raw_stream_start_seconds(st, tb_rat)?
            };
            raw_origins.push((stream_id.clone(), raw, label));
            let seconds = st["duration"].as_str().and_then(|s| s.parse::<f64>().ok());
            let duration = match (matroska, dur_ts.filter(|&d| d > 0), seconds) {
                (false, Some(dts), _) => Rational::from_i64(dts)
                    .checked_mul(tb_rat)?
                    .to_wire_nonneg()?,
                (false, None, Some(ds)) => {
                    Rational::new((ds * 1_000_000.0).round() as i128, 1_000_000)?
                        .to_wire_nonneg()?
                }
                _ => {
                    let ticks = idx_doc
                        .end_exclusive
                        .checked_sub(idx_doc.origin)
                        .ok_or_else(|| {
                            OvpError::new(ErrorCode::NumberRange, "Video duration overflow")
                        })?;
                    Rational::from_i64(ticks)
                        .checked_mul(tb_rat)?
                        .to_wire_nonneg()?
                }
            };
            let cadence = cadence_from_intervals(&idx_doc.pts, idx_doc.end_exclusive);
            let index_hash = if cadence == Cadence::Vfr {
                let hash = digest_serialize(&idx_doc)?;
                vfr_indices.insert(stream_id.clone(), (hash.clone(), idx_doc));
                Some(hash)
            } else {
                None
            };

            streams.insert(
                stream_id,
                Stream::Video {
                    index: idx,
                    time_base: tb,
                    duration,
                    width: dw,
                    height: dh,
                    nominal_fps: nom_fps,
                    cadence,
                    color,
                    start_offset: None,
                    index_hash,
                    conform: None,
                },
            );
        } else if ctype == "audio" {
            let sr = st["sample_rate"]
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(48000);
            let ch = st["channels"].as_i64().unwrap_or(2);
            let layout = st["channel_layout"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(if ch == 1 { "mono" } else { "stereo" })
                .to_string();
            let stream_id = if aud_n == 0 {
                "sound".into()
            } else {
                format!("sound_{aud_n}")
            };
            aud_n += 1;

            let tb = tb.unwrap_or(WireRational::from_reduced(1, sr));
            let tb_rat = Rational::from_wire_positive(tb)?;
            let (raw, label) = raw_stream_start_seconds(st, tb_rat)?;
            raw_origins.push((stream_id.clone(), raw, label));
            let (duration, sample_count) = if let Some(dts) = dur_ts.filter(|&d| d > 0) {
                let d_rat = Rational::from_i64(dts).checked_mul(tb_rat)?;
                let sc = if tb.n == 1 && tb.d == sr {
                    Some(dts)
                } else {
                    None
                };
                (d_rat.to_wire_nonneg()?, sc)
            } else if let Some(ds) = st["duration"].as_str().and_then(|s| s.parse::<f64>().ok()) {
                let sc = (ds * sr as f64).round().max(1.0) as i64;
                (
                    Rational::new(sc as i128, sr as i128)?.to_wire_nonneg()?,
                    Some(sc),
                )
            } else {
                // A container can outlast this track. Count the decoded
                // samples at their native rate, excluding codec padding.
                let count = count_audio_samples(path, idx, |percent| {
                    progress(84 + ((pos * 100 + percent) * 14 / (raw_streams.len() * 100)) as i32);
                })?;
                (
                    Rational::new(count.into(), sr.into())?.to_wire_nonneg()?,
                    Some(count),
                )
            };

            streams.insert(
                stream_id,
                Stream::Audio {
                    index: idx,
                    time_base: tb,
                    duration,
                    sample_rate: sr,
                    channels: ch,
                    layout,
                    start_offset: None,
                    sample_count,
                },
            );
        }
    }

    if streams.is_empty() {
        return Err(OvpError::new(
            ErrorCode::MediaMissing,
            "no video or audio streams found",
        ));
    }

    let name = display_name
        .map(|s| s.to_string())
        .or_else(|| path.file_name().map(|f| f.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Media".into());

    // Signed raw container-relative origins preserved separately in probe
    // metadata, keyed by stream (V4 §4.1); startOffset on each stream stays
    // the normalized nonnegative distance from the container zero.
    let mut probe_meta: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    probe_meta.insert("tool".into(), serde_json::Value::String("ffprobe".into()));
    // Normalize after all timestamp scans so track order cannot affect
    // the common zero. This also preserves offsets from negative starts.
    let zero = raw_origins
        .iter()
        .map(|(_, raw, _)| *raw)
        .min()
        .unwrap_or(Rational::ZERO);
    for (sid, raw, label) in &raw_origins {
        if let Some(Stream::Video { start_offset, .. } | Stream::Audio { start_offset, .. }) =
            streams.get_mut(sid)
        {
            *start_offset = offset_from_zero(*raw, zero)?;
        }
        probe_meta.insert(
            format!("rawStart.{sid}"),
            serde_json::Value::String(label.clone()),
        );
    }
    for (sid, note) in &display_notes {
        probe_meta.insert(
            format!("display.{sid}"),
            serde_json::Value::String(note.clone()),
        );
    }
    for (pos, st) in raw_streams.iter().enumerate() {
        if st["codec_type"] == "video" {
            if st["color_transfer"].as_str().is_none() || st["color_primaries"].as_str().is_none() {
                probe_meta.insert("assumedColor".into(), serde_json::Value::Bool(true));
            }
            if let Some(range) = st["color_range"].as_str() {
                probe_meta.insert(format!("range.{pos}"), serde_json::json!(range));
            }
        }
    }
    if let Some(clock) = recorder_clock(&meta) {
        probe_meta.insert("sampleClock".into(), serde_json::json!(clock));
    }
    let extensions = Some(BTreeMap::from([("ovp.probe".to_string(), probe_meta)]));

    let asset = Asset {
        name,
        uri: relative_uri.to_string(),
        sha256: sha,
        streams,
        provenance: Provenance {
            origin: ProvenanceOrigin::Import,
            parents: vec![],
            recipe_hash: None,
            provider: None,
            model: None,
            take: None,
        },
        extensions,
        reel: None,
        source_timecode: camera_clock(&meta),
        fingerprint: Some(fp),
        essence_hash: None,
    };

    progress(99);
    Ok(ProbedAsset { asset, vfr_indices })
}

fn probe_number(line: &str, field: &str) -> Option<i64> {
    line.split('|')
        .find_map(|part| part.strip_prefix(field)?.parse().ok())
}

// Consume ffprobe incrementally for both video timestamps and audio counts.
// Keep only the data needed by the caller, even on long recordings.
fn scan_stream(
    path: &Path,
    stream_idx: i64,
    entries: &str,
    mut progress: impl FnMut(usize),
    mut consume: impl FnMut(&str) -> OvpResult<()>,
) -> OvpResult<()> {
    use std::io::BufRead;
    let io = |e: std::io::Error| OvpError::new(ErrorCode::IoFailure, e.to_string());
    let total = path.metadata().map_err(io)?.len().max(1);
    let mut child = media_tool("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            &stream_idx.to_string(),
            "-show_entries",
            entries,
            "-of",
            "compact=p=0:nk=0",
        ])
        .arg(path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(io)?;
    let mut last_percent = 0;
    let result = (|| {
        let reader = std::io::BufReader::new(child.stdout.take().unwrap());
        for line in reader.lines() {
            let line = line.map_err(io)?;
            if line.is_empty() {
                continue;
            }
            consume(&line)?;
            if let Some(pos) =
                probe_number(&line, "pos=").or_else(|| probe_number(&line, "pkt_pos="))
            {
                let pct = (pos.max(0) as u64).saturating_mul(100) / total;
                if pct > last_percent {
                    last_percent = pct;
                    progress(pct.min(100) as usize);
                }
            }
        }
        Ok::<_, OvpError>(())
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(io)?;
    result?;
    if !status.success() {
        return Err(OvpError::new(
            if entries.starts_with("packet=") {
                ErrorCode::MissingIndex
            } else {
                ErrorCode::MissingDuration
            },
            format!("Stream {stream_idx} timing scan failed"),
        ));
    }
    Ok(())
}

fn count_audio_samples(path: &Path, index: i64, progress: impl FnMut(usize)) -> OvpResult<i64> {
    let mut count = 0i64;
    scan_stream(path, index, "frame=nb_samples,pkt_pos", progress, |line| {
        if let Some(n) = probe_number(line, "nb_samples=") {
            count = count.checked_add(n).ok_or_else(|| {
                OvpError::new(ErrorCode::NumberRange, "Audio sample count overflow")
            })?;
        }
        Ok(())
    })?;
    if count <= 0 {
        return Err(OvpError::new(
            ErrorCode::MissingDuration,
            format!("audio stream {index} missing duration"),
        ));
    }
    Ok(count)
}

fn build_vfr_index(
    path: &Path,
    stream_idx: i64,
    asset_hash: &str,
    stream_id: &str,
    time_base: WireRational,
    progress: impl FnMut(usize),
) -> OvpResult<PresentationIndex> {
    let mut pts = Vec::new();
    let mut last_dur = 1i64;
    let mut last_pts = i64::MIN;
    scan_stream(
        path,
        stream_idx,
        "packet=pts,duration,pos",
        progress,
        |line| {
            let p = probe_number(line, "pts=").ok_or_else(|| {
                OvpError::new(ErrorCode::MissingIndex, "Missing packet timestamp")
            })?;
            pts.push(p);
            if p > last_pts {
                last_dur = probe_number(line, "duration=").unwrap_or(1).max(1);
                last_pts = p;
            }
            Ok(())
        },
    )?;
    if pts.is_empty() {
        return Err(OvpError::new(ErrorCode::MissingIndex, "empty PTS list"));
    }
    pts.sort_unstable();
    if pts.windows(2).any(|p| p[0] == p[1]) {
        return Err(OvpError::new(
            ErrorCode::MissingIndex,
            "Duplicate presentation timestamps",
        ));
    }
    let origin = pts[0];
    let end_exclusive = last_pts
        .checked_add(last_dur)
        .ok_or_else(|| OvpError::new(ErrorCode::MissingIndex, "VFR end overflow"))?;
    Ok(PresentationIndex {
        version: 1,
        asset_hash: asset_hash.into(),
        stream_id: stream_id.into(),
        time_base,
        origin,
        end_exclusive,
        pts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ovp_audio::{mix_sequence_interval, write_wav_f32};
    use ovp_format::{
        BlendSpace, Clip, ClipFades, ClipSource, ColorConfig, Effect, Project, SdrView, Sequence,
        Track, TrackKind, TrackMix, SCHEMA_VERSION,
    };
    use std::path::PathBuf;

    fn numbered_mov() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../OVP-Developer-Kit-v4/fixture/media/numbered.mov")
    }

    #[test]
    fn audio_format_change_reconfigures_before_resampling() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = Vec::new();
        for channels in ["2", "1"] {
            let audio = media_tool("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=sample_rate=48000:duration=1",
                    "-ac",
                    channels,
                    "-c:a",
                    "aac",
                    "-f",
                    "adts",
                    "-",
                ])
                .output()
                .unwrap();
            assert!(audio.status.success());
            bytes.extend(audio.stdout);
        }
        let path = dir.path().join("changed.aac");
        std::fs::write(&path, bytes).unwrap();
        let full = decode_audio_48k(&path, 0).unwrap();
        let window = decode_audio_48k_window(&path, 0, 0, 96000).unwrap();
        assert_eq!(window.left, &full.left[..96000]);
        assert_eq!(window.right, &full.right[..96000]);
        assert!(window.right[60000..].iter().any(|s| s.abs() > 0.01));
    }

    #[test]
    fn isolated_bad_aac_packet_does_not_abort_the_rest_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let audio = media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=sample_rate=48000:duration=2",
                "-c:a",
                "aac",
                "-f",
                "adts",
                "-",
            ])
            .output()
            .unwrap();
        assert!(audio.status.success());
        let mut packets = audio.stdout;
        let path = dir.path().join("damaged.aac");
        // FFmpeg 6.1 can return success even with -xerror after dropping a
        // packet. Verify the actual decode loss against the pristine stream.
        let decode = |data: &[u8]| {
            std::fs::write(&path, data).unwrap();
            let out = media_tool("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args(["-ac", "1", "-f", "s16le", "pipe:1"])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            (out.stdout.len() / 2, out.stderr)
        };
        let (intact, errors) = decode(&packets);
        assert!(errors.is_empty(), "{}", String::from_utf8_lossy(&errors));
        // Walk intact ADTS headers to the middle of the stream. Keep the
        // packet boundary but reference an unallocated LFE element (tag 15).
        let mut offset = 0;
        for _ in 0..46 {
            let h = &packets[offset..offset + 7];
            assert_eq!(h[0], 0xff);
            offset += ((h[3] as usize & 3) << 11) | ((h[4] as usize) << 3) | (h[5] as usize >> 5);
        }
        packets[offset + 7] = 0x7e;
        let (damaged, errors) = decode(&packets);
        assert!(!errors.is_empty(), "fixture must trigger a decoder error");
        assert_eq!(intact, damaged + 1024, "expected a single lost AAC frame");
        let full = decode_audio_48k(&path, 0).unwrap();
        assert_eq!(full.len(), damaged);
        assert!(full.left[90_000..].iter().any(|s| s.abs() > 0.01));
        let window = decode_audio_48k_window(&path, 0, 44_000, 48_000).unwrap();
        assert_eq!(window.left, full.left[44_000..92_000]);
    }

    #[test]
    fn indexed_aac_seek_matches_continuous_bounce_across_anchor() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("long.m4a");
        assert!(media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=sample_rate=44100:seed=82:duration=33",
                "-c:a",
                "aac"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let full = decode_audio_48k(&path, 0).unwrap();
        assert!((full.len() as i64 - 33 * 48000).abs() < 2048);
        for pos in [30 * 48000 - 150, 31 * 48000, full.len() - 225] {
            let window = decode_audio_48k_window(&path, 0, pos as i64, 4096).unwrap();
            assert_eq!(window.left, full.left[pos..(pos + 4096).min(full.len())]);
        }
    }

    #[test]
    fn indexed_aac_noise_joins_follow_uninterrupted_playback() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pink.m4a");
        let encoded = media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=sample_rate=48000:seed=82:amplitude=0.3:duration=61:color=pink",
                "-c:a",
                "aac",
                "-aac_pns",
                "1",
                "-b:a",
                "48k",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            encoded.status.success(),
            "{}",
            String::from_utf8_lossy(&encoded.stderr)
        );

        // Playback starting at zero keeps one decoder alive. A full offline
        // bounce also reopens at the anchors, so it cannot be its own control.
        let continuous = audio_cursor::Windows::playback()
            .read(&path, 0, 0, 61 * 48000)
            .unwrap();
        let bounce = decode_audio_48k(&path, 0).unwrap();
        for at in [30 * 48000, 60 * 48000] {
            let window = decode_audio_48k_window(&path, 0, at as i64, 2400).unwrap();
            assert_eq!(window.left, bounce.left[at..at + 2400]);
            // PNS may synthesize different noise. Check for an isolated
            // step at the join and loss of signal alignment over the next 50 ms.
            let reference = &continuous.left[at - 2400..at + 2400];
            let peak_step = reference
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0_f32, f32::max);
            let step = (bounce.left[at] - bounce.left[at - 1]).abs();
            assert!(
                step <= 1.5 * peak_step,
                "join {at}: step {step}, reference peak {peak_step}"
            );
            let after = &reference[2400..];
            let energy: f32 = after.iter().map(|s| s * s).sum();
            let error: f32 = after
                .iter()
                .zip(&window.left)
                .map(|(a, b)| (a - b).powi(2))
                .sum();
            assert!(
                error < 0.25 * energy,
                "join {at}: error {error}, energy {energy}"
            );
        }
    }

    #[test]
    fn matroska_streams_with_no_duration_fields_keep_their_own_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unequal.mkv");
        let output = media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x48:rate=25:d=1",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=mono:d=1.25",
                "-c:v",
                "mjpeg",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let asset = probe_media_asset(&path, "unequal.mkv", None).unwrap().asset;
        let Stream::Video { duration, .. } = asset.streams["picture"] else {
            panic!("missing video")
        };
        assert_eq!(duration, WireRational::from_reduced(1, 1));
        let Stream::Audio {
            duration,
            sample_count,
            ..
        } = asset.streams["sound"]
        else {
            panic!("missing audio")
        };
        assert_eq!(duration, WireRational::from_reduced(5, 4));
        assert_eq!(sample_count, Some(60000));
    }

    #[test]
    fn matroska_short_reordered_picture_keeps_its_start_and_audio_delay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("delayed.mkv");
        // All three pictures fit in the reorder buffer. ffprobe can then
        // copy the audio start and the container duration onto the video.
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=96x64:rate=30000/1001:d=0.1",
            "-itsoffset",
            "0.32",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=mono:d=0.5",
            "-threads",
            "1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-bf",
            "3",
            "-c:a",
            "pcm_s16le",
            path.to_str().unwrap(),
        ]);
        let asset = probe_media_asset(&path, "delayed.mkv", None).unwrap().asset;
        let Stream::Video {
            duration,
            start_offset,
            ..
        } = asset.streams["picture"]
        else {
            panic!("missing picture")
        };
        assert_eq!(duration, WireRational::from_reduced(1, 10));
        assert_eq!(start_offset, None);
        let Stream::Audio { start_offset, .. } = asset.streams["sound"] else {
            panic!("missing audio")
        };
        assert_eq!(start_offset, Some(WireRational::from_reduced(8, 25)));
        assert_eq!(
            asset.extensions.unwrap()["ovp.probe"]["rawStart.picture"],
            "0"
        );
        // Thumbnails and filmstrips seek relative to the decoder's origin.
        let mut decoder = VideoDecoder::open(&path, 0, false).unwrap();
        for (millis, expected) in [(0, 0), (50, 33), (99, 67), (0, 0)] {
            let at = Rational::new(millis, 1000).unwrap();
            assert_eq!(decoder.decode_rgba_at_seconds(at).unwrap().1, expected);
        }
    }

    #[test]
    fn compressed_seek_and_resampled_tail_match_full_decode() {
        let tmp = tempfile::tempdir().unwrap();
        let encoders = media_tool("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .unwrap();
        let supported = String::from_utf8_lossy(&encoders.stdout);
        for (file, codec, rate) in [
            ("voice.m4a", "aac", 48000),
            ("voice.flac", "flac", 48000),
            ("resampled.flac", "flac", 44100),
            ("resampled.m4a", "alac", 44100),
            ("lossless.m4a", "alac", 48000),
            ("rate.wav", "pcm_s16le", 44100),
            ("voice.mp3", "libmp3lame", 44100),
            ("voice.opus", "libopus", 48000),
        ] {
            if codec.starts_with("lib") && !supported.split_whitespace().any(|s| s == codec) {
                eprintln!("Skipping optional {codec} fixture (encoder unavailable)");
                continue;
            }
            let path = tmp.path().join(file);
            let source = format!("anoisesrc=sample_rate={rate}:seed=71:duration=8:amplitude=0.25");
            assert!(media_tool("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", &source, "-c:a", codec])
                .arg(&path)
                .status()
                .unwrap()
                .success());
            let full = decode_audio_48k(&path, 0).unwrap();
            let mut cache = audio_cursor::Windows::default();
            let mut pos = 0;
            while pos < full.len() {
                let start = pos.saturating_sub(300);
                let window = cache.read(&path, 0, start as i64, 24300).unwrap();
                let end = (start + 24300).min(full.len());
                assert_eq!(window.len(), end - start);
                assert_eq!(
                    window.left,
                    full.left[start..end],
                    "sequential {file} at {start}"
                );
                assert_eq!(
                    window.right,
                    full.right[start..end],
                    "sequential {file} at {start}"
                );
                pos += 24000;
            }
            assert_eq!(cache.opens, 1, "one decoder per sequential {file} mix");
            if matches!(codec, "aac" | "libmp3lame" | "libopus") {
                let start = 259129;
                let live = audio_cursor::Windows::playback()
                    .read(&path, 0, start, 4096)
                    .unwrap();
                let reference = &full.left[start as usize..start as usize + 4096];
                assert_eq!(live.len(), reference.len());
                let corr = reference
                    .iter()
                    .zip(&live.left)
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
                    / reference.iter().map(|a| a * a).sum::<f32>();
                assert!(
                    corr > 0.80,
                    "live seek at {start} misaligned in {file}, correlation {corr}"
                );
            }
            // The first seek after two seconds of preroll can still land
            // on the initial page, where Opus has already removed pre-skip.
            for start in [0, 100189, 259129, full.len() - 37] {
                let win = decode_audio_48k_window(&path, 0, start as i64, 2047).unwrap();
                let extent = (full.len() - start).min(2047);
                assert_eq!(win.len(), extent, "{file} {start}");
                let error = full.left[start..start + extent]
                    .iter()
                    .zip(&win.left)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0f32, f32::max);
                assert!(error < 0.00001, "{file} {start}: {error}");
            }
        }
    }

    #[test]
    fn media_resolution_rechecks_content_and_project_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let inside = root.join("media one.wav");
        let outside = tmp.path().join("two.wav");
        std::fs::write(&inside, b"original").unwrap();
        std::fs::write(&outside, b"original").unwrap();
        let hash = sha256_file(&inside).unwrap();
        let read = |uri: &str| ovp_format::media_path::verified(&root, uri, &hash);
        assert_eq!(
            read("media%20one.wav").unwrap(),
            inside.canonicalize().unwrap()
        );
        assert!(read("%2e%2e/two.wav").is_err());
        assert!(read(outside.to_str().unwrap()).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("link.wav")).unwrap();
            assert!(read("link.wav").is_err());
        }
        std::fs::write(&inside, b"modified").unwrap();
        assert_eq!(
            read("media%20one.wav").unwrap_err().code,
            ErrorCode::HashMismatch
        );
    }

    #[test]
    fn video_nonzero_origin_and_transport_seek_match_sequential_frames() {
        let dir = tempfile::tempdir().unwrap();
        let encoders = media_tool("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .unwrap();
        for (name, codec) in [
            ("mpeg.ts", "mpeg2video"),
            ("h264.ts", "libx264"),
            ("offset.mkv", "ffv1"),
        ] {
            if codec == "libx264"
                && !String::from_utf8_lossy(&encoders.stdout)
                    .split_whitespace()
                    .any(|v| v == codec)
            {
                continue;
            }
            let path = dir.path().join(name);
            let output = media_tool("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=96x64:rate=25:duration=4",
                    "-g",
                    "20",
                    "-c:v",
                    codec,
                    "-output_ts_offset",
                    "2",
                ])
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let mut linear = VideoDecoder::open(&path, 0, false).unwrap();
            let first = linear.start_pts();
            let delta = Rational::new(1, 25)
                .unwrap()
                .checked_div(linear.time_base())
                .unwrap()
                .floor_i64()
                .unwrap();
            assert!(first > 0 && delta > 1);
            let mut frames = Vec::new();
            for i in 0..100 {
                let pts = first + i * delta;
                let (pixels, actual) = linear.decode_rgba_at_pts(pts).unwrap();
                assert_eq!(actual, pts, "{name} at frame {i}");
                frames.push(pixels);
            }
            let mut seek = VideoDecoder::open(&path, 0, false).unwrap();
            for i in [0, 85, 15, 1, 99, 40, 0] {
                let pts = first + i * delta;
                let (pixels, actual) = seek.decode_rgba_at_pts(pts + delta / 2).unwrap();
                assert_eq!(actual, pts, "{name} at frame {i}");
                assert!(
                    pixels == frames[i as usize],
                    "{name} wrong image at frame {i}"
                );
            }
            let (poster, pts) = seek.decode_rgba_at_pts(0).unwrap();
            assert!(pts == first && poster == frames[0], "{name} wrong poster");
        }
    }

    #[test]
    fn hevc_rewind_from_penultimate_frame_discards_delayed_picture() {
        let encoders = media_tool("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .unwrap();
        if !String::from_utf8_lossy(&encoders.stdout)
            .split_whitespace()
            .any(|v| v == "libx265")
        {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("delayed.mp4");
        let result = media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=128x72:rate=30000/1001",
                "-frames:v",
                "141",
                "-c:v",
                "libx265",
                "-g",
                "7",
                "-threads",
                "1",
                "-preset",
                "ultrafast",
                "-x265-params",
                "log-level=error:pools=none:frame-threads=1:scenecut=0",
                "-output_ts_offset",
                "1.27",
                "-video_track_timescale",
                "30000",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let mut dec = VideoDecoder::open(&path, 0, false).unwrap();
        let first = dec.start_pts();
        let (expected, _) = dec.decode_rgba_at_pts(first + 13 * 1001).unwrap();
        let penultimate = first + 139 * 1001;
        assert_eq!(dec.decode_rgba_at_pts(penultimate).unwrap().1, penultimate);
        let (rewound, stamp) = dec.decode_rgba_at_pts(first + 14 * 1001 - 1).unwrap();
        assert_eq!(stamp, first + 13 * 1001);
        assert!(rewound == expected);
    }

    #[test]
    fn long_gop_transport_seek_matches_linear_without_decoding_from_zero() {
        let encoders = media_tool("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .unwrap();
        if !String::from_utf8_lossy(&encoders.stdout)
            .split_whitespace()
            .any(|v| v == "libx264")
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long-gop.ts");
        let result = media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=96x64:rate=25:duration=40",
                "-c:v",
                "libx264",
                "-g",
                "250",
                "-sc_threshold",
                "0",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let mut linear = VideoDecoder::open(&path, 0, false).unwrap();
        let mut seek = VideoDecoder::open(&path, 0, false).unwrap();
        let first = linear.start_pts();
        let step = Rational::new(1, 25)
            .unwrap()
            .checked_div(linear.time_base())
            .unwrap()
            .floor_i64()
            .unwrap();
        // The preceding keyframe is at 750, well beyond the first 2s retry.
        for i in 0..935 {
            linear.decode_rgba_at_pts(first + i * step).unwrap();
        }
        let target = first + 935 * step;
        let (expected, _) = linear.decode_rgba_at_pts(target).unwrap();
        let (actual, pts) = seek.decode_rgba_at_pts(target + step / 2).unwrap();
        assert_eq!(pts, target);
        assert!(actual == expected);
        assert!(seek.telemetry().frames_decoded < 500);
    }

    #[test]
    fn untagged_yuv_matches_explicit_709_without_overriding_601() {
        let dir = tempfile::tempdir().unwrap();
        let decode = |space: &str| {
            let path = dir.path().join(format!("{space}.mkv"));
            let result = media_tool("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=64x48:rate=24",
                    "-frames:v",
                    "1",
                    "-c:v",
                    "ffv1",
                    "-vf",
                    &format!("setparams=colorspace={space}"),
                ])
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            VideoDecoder::open(path, 0, false)
                .unwrap()
                .decode_rgba_at_pts(0)
                .unwrap()
                .0
        };
        let untagged = decode("unknown");
        assert!(untagged == decode("bt709"));
        assert!(untagged != decode("smpte170m"));
    }

    #[test]
    fn high_depth_software_decode_preserves_sub_byte_levels() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("patch.ppm");
        let mut data = b"P6\n32 16\n65535\n".to_vec();
        for x in 0..512u16 {
            for value in [0x1234 + (x % 2) * 20, 0x3333, 0x7777] {
                data.extend_from_slice(&value.to_be_bytes());
            }
        }
        std::fs::write(&path, data).unwrap();
        let mut decoder = VideoDecoder::open(path, 0, false).unwrap();
        let DecodedVideoFrame::CpuRgba { pixels, .. } =
            decoder.decode_hw_or_rgba_at_pts(0).unwrap()
        else {
            panic!()
        };
        assert_eq!(pixels.len(), 32 * 16 * 8);
        let r0 = u16::from_le_bytes([pixels[0], pixels[1]]);
        let r1 = u16::from_le_bytes([pixels[8], pixels[9]]);
        assert!(r1 > r0 && r1 - r0 < 257, "{r0} {r1}");
    }

    #[test]
    fn probes_fixture_and_decodes_exact_source_frame_23() {
        let mov = numbered_mov();
        let probed =
            probe_media_asset(&mov, "media/numbered.mov", Some("Numbered frames")).unwrap();
        assert_eq!(
            probed.asset.sha256,
            "1cf298cebc3f55de73df10af03c8dea1c16941c63aa375fb352670f8f53aa9f5"
        );
        assert!(probed.asset.fingerprint.as_ref().unwrap().len() == 64);

        let mut dec = VideoDecoder::open(&mov, 0, true).unwrap();
        assert_eq!((dec.width(), dec.height()), (320, 180));
        // Decode at sourceIn = 1/1 s -> must select source frame 23!
        let (rgba, actual_pts) = dec.decode_rgba_at_seconds(Rational::ONE).unwrap();
        assert_eq!(actual_pts, 23 * 1001);
        // Read the 8 binary ID cells at row y=151, x = 32 + 36*cell
        let mut id = 0u32;
        for cell in 0..8usize {
            let off = ((151 * 320) + (32 + 36 * cell)) * 4;
            let gray = (rgba[off] as u32 + rgba[off + 1] as u32 + rgba[off + 2] as u32) / 3;
            id = (id << 1) | u32::from(gray > 128);
        }
        assert_eq!(id, 23, "decoded frame at 1.000s must carry binary ID 23");
    }

    fn file_clip(track: &str, asset: &str, start: i64, length: i64, source_in_num: i64) -> Clip {
        Clip {
            name: "c".into(),
            track_id: track.into(),
            source: ClipSource::Asset {
                asset_id: asset.into(),
                stream_id: "sound".into(),
            },
            start,
            length,
            source_in: if source_in_num == 0 {
                WireRational::from_reduced(0, 1)
            } else {
                WireRational::from_reduced(source_in_num, 2)
            },
            speed: WireRational::from_reduced(1, 1),
            enabled: true,
            effects: BTreeMap::new(),
            effect_order: vec![],
            link_group: None,
            extensions: None,
            fades: None,
        }
    }

    /// Bounded-window file mix must match the full-decode in-memory mix
    /// (gain curve, crossfade, delayed stream, nested sequence included),
    /// and project-relative containment must reject escapes.
    #[test]
    fn mix_from_files_matches_in_memory_interval() {
        use tempfile::TempDir;
        let dir = TempDir::new().unwrap();
        // 1 s ramps: A rises, B falls.
        let mut buf_a = AudioBuffer48k::silence(48_000);
        let mut buf_b = AudioBuffer48k::silence(48_000);
        for i in 0..48_000 {
            buf_a.left[i] = i as f32 / 48_000.0;
            buf_a.right[i] = i as f32 / 48_000.0;
            buf_b.left[i] = 0.5 - i as f32 / 96_000.0;
            buf_b.right[i] = 0.5 - i as f32 / 96_000.0;
        }
        write_wav_f32(&dir.path().join("a.wav"), &buf_a).unwrap();
        write_wav_f32(&dir.path().join("b.wav"), &buf_b).unwrap();

        let mut c1 = file_clip("a1", "a", 0, 30_000, 0);
        c1.effects.insert(
            "g1".into(),
            Effect {
                effect_type: "audio.gain".into(),
                version: "1.0.0".into(),
                enabled: true,
                params: BTreeMap::from([(
                    "db".into(),
                    serde_json::json!({
                        "keys": [
                            {"at": 0, "value": 0.0, "toNext": "linear"},
                            {"at": 29999, "value": -6.0, "toNext": "hold"}
                        ]
                    }),
                )]),
                package_hash: None,
            },
        );
        c1.effect_order.push("g1".into());
        c1.fades = Some(ClipFades {
            head: Some(480),
            tail: None,
        });
        let mk_seq = |clips: BTreeMap<String, Clip>| Sequence {
            name: "S".into(),
            fps: WireRational::from_reduced(24, 1),
            width: 320,
            height: 180,
            track_order: vec!["a1".into()],
            tracks: BTreeMap::from([(
                "a1".into(),
                Track {
                    name: "A".into(),
                    kind: TrackKind::Audio,
                    locked: false,
                    enabled: true,
                    mix: Some(TrackMix {
                        gain_db: 0.0,
                        pan: 0.0,
                    }),
                    extensions: None,
                },
            )]),
            clips,
            markers: BTreeMap::new(),
            transitions: BTreeMap::new(),
            extensions: None,
        };
        let mut main_clips = BTreeMap::new();
        main_clips.insert("c1".into(), c1);
        main_clips.insert("c2".into(), file_clip("a1", "b", 30_000, 30_000, 0));
        main_clips.insert(
            "c3".into(),
            Clip {
                source: ClipSource::Sequence {
                    sequence_id: "sub".into(),
                },
                start: 60_000,
                length: 12_000,
                ..file_clip("a1", "a", 0, 0, 0)
            },
        );
        let mut main = mk_seq(main_clips);
        main.transitions.insert(
            "t1".into(),
            ovp_format::Transition {
                kind: TransitionKind::EqualPower,
                left: "c1".into(),
                right: "c2".into(),
                before: 6_000,
                after: 6_000,
            },
        );
        let mut sub_clips = BTreeMap::new();
        sub_clips.insert("n1".into(), file_clip("a1", "a", 0, 12_000, 1));
        let mk_asset = |uri: &str, off: Option<WireRational>| Asset {
            name: uri.into(),
            uri: uri.into(),
            sha256: sha256_file(dir.path().join(uri)).unwrap(),
            streams: BTreeMap::from([(
                "sound".into(),
                Stream::Audio {
                    index: 0,
                    time_base: WireRational::from_reduced(1, 48_000),
                    duration: WireRational::from_reduced(1, 1),
                    sample_rate: 48_000,
                    channels: 2,
                    layout: "stereo".into(),
                    start_offset: off,
                    sample_count: Some(48_000),
                },
            )]),
            provenance: Provenance {
                origin: ProvenanceOrigin::Import,
                parents: vec![],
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
        };
        let project = Project {
            format: "ovp".into(),
            schema_version: SCHEMA_VERSION.into(),
            project_id: "a".into(),
            revision: 0,
            name: "File mix".into(),
            blend_space: BlendSpace::Linear,
            audio_rate: 48_000,
            color: ColorConfig::Sdr {
                working: "linear-rec709".into(),
                view: SdrView::Rec709Bt1886,
            },
            main_sequence_id: "main".into(),
            assets: BTreeMap::from([
                ("a".into(), mk_asset("a.wav", None)),
                // B starts 0.05 s late in its container.
                (
                    "b".into(),
                    mk_asset("b.wav", Some(WireRational::from_reduced(1, 20))),
                ),
            ]),
            sequences: BTreeMap::from([("main".into(), main), ("sub".into(), mk_seq(sub_clips))]),
            styles: BTreeMap::new(),
            required_features: vec![],
            extensions: None,
        };

        // A stem bounce may replace an old delivery, never one of its inputs.
        let source = dir.path().join("a.wav");
        let original = std::fs::read(&source).unwrap();
        let bounce = |out: &Path| bounce_sequence(&project, "main", 0, 24_000, dir.path(), out);
        assert_eq!(bounce(&source).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(std::fs::read(&source).unwrap(), original);
        let delivery = dir.path().join("earlier.wav");
        std::fs::write(&delivery, b"previous mix").unwrap();
        bounce(&delivery).unwrap();
        assert_eq!(decode_audio_48k(&delivery, 0).unwrap().len(), 24_000);

        // In-memory reference with fully-decoded sources.
        let full_a = decode_audio_48k(&dir.path().join("a.wav"), 0).unwrap();
        let full_b = decode_audio_48k(&dir.path().join("b.wav"), 0).unwrap();
        assert_eq!(full_a.len(), 48_000);
        assert_eq!(full_b.len(), 48_000);
        let sources = BTreeMap::from([
            (("a".into(), "sound".into()), full_a),
            (("b".into(), "sound".into()), full_b),
        ]);
        let (expected, _) = mix_sequence_interval(&project, "main", 0, 72_000, &sources).unwrap();

        for (s, e) in [(0, 72_000), (20_000, 40_000), (60_000, 72_000)] {
            let (got, rep) = mix_sequence_from_files(&project, "main", s, e, dir.path()).unwrap();
            assert_eq!((rep.start_sample, rep.end_sample), (s, e));
            assert_eq!(got.len(), (e - s) as usize);
            let mut max_diff = 0.0f32;
            for i in 0..got.len() {
                max_diff = max_diff
                    .max((got.left[i] - expected.left[s as usize + i]).abs())
                    .max((got.right[i] - expected.right[s as usize + i]).abs());
            }
            assert!(max_diff < 1e-6, "file mix [{s},{e}) differs by {max_diff}");
        }

        // Path containment: absolute and escaping uris are rejected.
        let mut evil = project.clone();
        evil.assets.get_mut("a").unwrap().uri = "../evil.wav".into();
        assert!(mix_sequence_from_files(&evil, "main", 0, 1_000, dir.path()).is_err());
        evil.assets.get_mut("a").unwrap().uri = "/tmp/evil.wav".into();
        assert!(mix_sequence_from_files(&evil, "main", 0, 1_000, dir.path()).is_err());
        evil.assets.get_mut("a").unwrap().uri = "sub/../../evil.wav".into();
        assert!(mix_sequence_from_files(&evil, "main", 0, 1_000, dir.path()).is_err());
    }

    #[test]
    fn negative_starts_normalize_against_container_zero() {
        // Edit-list style negative video start: the zero moves to the
        // minimum and every offset stays nonnegative.
        let tb = Rational::new(1, 24000).unwrap();
        let neg = Rational::from_i64(-1024).checked_mul(tb).unwrap();
        let zero = Rational::ZERO;
        assert!(neg.is_negative());
        assert_eq!(offset_from_zero(neg, neg).unwrap(), None);
        let off = offset_from_zero(zero, neg).unwrap().unwrap();
        assert_eq!((off.n, off.d), (16, 375)); // 1024/24000 reduced
                                               // At the zero itself there is no offset.
        assert_eq!(offset_from_zero(neg, neg).unwrap(), None);
    }

    #[test]
    fn uniform_pts_avoids_false_vfr_sidecar() {
        assert!(pts_is_uniform(&[], 100));
        assert!(pts_is_uniform(&[0], 1001));
        assert!(pts_is_uniform(&[0, 1001, 2002, 3003], 4004));
        assert!(!pts_is_uniform(&[0, 1001, 2002, 3500], 4501));
        assert!(!pts_is_uniform(&[0, 1001, 1001, 2002], 3003));
        // Tail short of one step is a genuine discontinuity, not CFR.
        assert!(!pts_is_uniform(&[0, 1001, 2002], 2500));
    }

    #[test]
    fn sdr_registry_accepts_sdr_and_refuses_hdr_geometry() {
        let yuv = serde_json::json!({
            "pix_fmt": "yuv420p", "color_range": "tv",
            "color_transfer": "bt709", "color_space": "bt709", "color_primaries": "bt709"
        });
        assert_eq!(
            sdr_color_profile(&yuv, "picture").unwrap(),
            "bt709/yuv/limited"
        );
        let full = serde_json::json!({
            "pix_fmt": "yuv420p", "color_range": "pc",
            "color_transfer": "bt709", "color_space": "bt709"
        });
        assert_eq!(
            sdr_color_profile(&full, "picture").unwrap(),
            "bt709/rgb/full"
        );
        let rgb = serde_json::json!({"pix_fmt": "rgb24", "color_range": "pc"});
        assert_eq!(
            sdr_color_profile(&rgb, "picture").unwrap(),
            "bt709/rgb/full"
        );
        let srgb = serde_json::json!({"pix_fmt": "rgba", "color_transfer": "iec61966-2-1"});
        assert_eq!(sdr_color_profile(&srgb, "still").unwrap(), "srgb/rgb/full");

        // Common SDR BT.601 / BT.2020 sources convert in the decoder.
        for (good, profile) in [
            (
                serde_json::json!({"pix_fmt": "yuv420p", "color_transfer": "smpte170m", "color_space": "smpte170m", "color_primaries": "smpte170m"}),
                "bt709/yuv/limited",
            ),
            (
                serde_json::json!({"pix_fmt": "yuv420p", "color_transfer": "bt709", "color_space": "bt2020nc", "color_primaries": "bt2020"}),
                "bt709/yuv/limited",
            ),
        ] {
            assert_eq!(
                sdr_color_profile(&good, "picture").unwrap(),
                profile,
                "{good}"
            );
            assert!(color_source_note(&good).is_some(), "{good}");
        }
        assert!(color_source_note(&yuv).is_none());

        // Display rotation and SAR auto-apply instead of refusing.
        let rot = serde_json::json!({"pix_fmt": "yuv420p", "side_data_list": [{"side_data_type": "Display Matrix", "rotation": 90.0}]});
        assert_eq!(display_rotation_ccw(&rot, "picture").unwrap(), 90);
        assert_eq!(
            display_dimensions(&rot, 64, 48, 90, "picture").unwrap(),
            (48, 64)
        );
        let tag = serde_json::json!({"pix_fmt": "yuv420p", "tags": {"rotate": "270"}});
        assert_eq!(display_rotation_ccw(&tag, "picture").unwrap(), 90); // clockwise tag
        let sar = serde_json::json!({"pix_fmt": "yuv420p", "sample_aspect_ratio": "4:3"});
        assert_eq!(display_rotation_ccw(&sar, "picture").unwrap(), 0);
        assert_eq!(
            display_dimensions(&sar, 64, 64, 0, "picture").unwrap(),
            (85, 64)
        );
        assert!(
            display_rotation_ccw(&serde_json::json!({"tags": {"rotate": "45"}}), "picture")
                .is_err()
        );
        assert!(display_dimensions(
            &serde_json::json!({"sample_aspect_ratio": "0:0"}),
            64,
            64,
            0,
            "picture"
        )
        .is_err());

        for (bad, code) in [
            (
                serde_json::json!({"pix_fmt": "yuv420p10le", "color_transfer": "smpte2084", "color_space": "bt2020nc"}),
                "HDR transfer",
            ),
            (
                serde_json::json!({"pix_fmt": "yuv420p", "color_transfer": "arib-std-b67"}),
                "HDR transfer",
            ),
            (
                serde_json::json!({"pix_fmt": "yuv420p", "color_space": "xyz", "color_transfer": "bt709"}),
                "matrix",
            ),
            (
                serde_json::json!({"pix_fmt": "yuv420p", "color_primaries": "smpte428"}),
                "primaries",
            ),
            (
                serde_json::json!({"pix_fmt": "yuv420p", "side_data_list": [{"side_data_type": "Mastering display metadata"}]}),
                "HDR side data",
            ),
        ] {
            let err = sdr_color_profile(&bad, "picture").unwrap_err();
            assert_eq!(err.code, ErrorCode::UnsupportedFeature, "{bad}");
            assert!(err.message.contains("transcode"), "{bad}: {}", err.message);
            let _ = code;
        }
    }

    #[test]
    fn vfr_sidecar_helpers_check_identity_and_exact_pts() {
        // V4 §4.8¶5 vector shape: negative raw origin, strict ticks, edges.
        let hash = "a".repeat(64);
        let index = PresentationIndex {
            version: 1,
            asset_hash: hash.clone(),
            stream_id: "picture".into(),
            time_base: WireRational::from_reduced(1, 1000),
            origin: -50,
            end_exclusive: 101,
            pts: vec![-50, -8, 41, 67],
        };
        let digest = digest_serialize(&index).unwrap();
        check_vfr_sidecar(&index, &hash, "picture", &digest).unwrap();
        assert_eq!(
            check_vfr_sidecar(&index, &hash, "picture", &"0".repeat(64))
                .unwrap_err()
                .code,
            ErrorCode::HashMismatch
        );
        assert_eq!(
            check_vfr_sidecar(&index, &"b".repeat(64), "picture", &digest)
                .unwrap_err()
                .code,
            ErrorCode::HashMismatch
        );

        let at = |ms: i128| {
            vfr_frame_pts(&index, &hash, "picture", Rational::new(ms, 1000).unwrap()).unwrap()
        };
        assert_eq!(
            [at(0), at(41), at(42), at(90), at(91), at(150)],
            [-50, -50, -8, -8, 41, 67]
        );
        assert!(
            vfr_frame_pts(&index, &hash, "picture", Rational::new(151, 1000).unwrap()).is_err()
        );
        assert!(
            vfr_frame_pts(&index, &hash, "picture", Rational::new(-51, 1000).unwrap()).is_err()
        );

        // Disk roundtrip through timing/<indexHash>.json.
        let dir = tempfile::tempdir().unwrap();
        let sidecar = dir.path().join(format!("{digest}.json"));
        std::fs::write(&sidecar, ovp_format::to_pretty_json(&index).unwrap()).unwrap();
        let loaded = read_vfr_sidecar(&sidecar).unwrap();
        assert_eq!(loaded, index);
        check_vfr_sidecar(&loaded, &hash, "picture", &digest).unwrap();
    }

    #[test]
    fn jpeg_exif_orientation_matches_import_dimensions_and_cached_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("camera.jpg");
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x96",
            "-frames:v",
            "1",
            "-pix_fmt",
            "yuvj444p",
            "-q:v",
            "3",
            photo.to_str().unwrap(),
        ]);
        let src = VideoDecoder::open(&photo, 0, false)
            .unwrap()
            .decode_rgba_at_pts(0)
            .unwrap()
            .0;
        let jpeg = std::fs::read(&photo).unwrap();
        assert_eq!(&jpeg[..2], b"\xff\xd8");
        for orientation in 1..=8u8 {
            // Insert one little-endian EXIF Orientation entry in a JPEG
            // APP1 segment. The compressed pixels stay identical.
            let mut tagged = jpeg[..2].to_vec();
            tagged.extend_from_slice(b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0");
            tagged.extend_from_slice(b"\x01\0\x12\x01\x03\0\x01\0\0\0");
            tagged.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0, 0]);
            tagged.extend_from_slice(&jpeg[2..]);
            let path = dir.path().join(format!("photo-{orientation}.jpg"));
            std::fs::write(&path, tagged).unwrap();
            let (w, h) = if orientation < 5 {
                (160usize, 96usize)
            } else {
                (96, 160)
            };
            let asset = probe_media_asset(&path, "photo.jpg", None).unwrap().asset;
            assert!(
                matches!(&asset.streams["still"], Stream::Still{width,height,..}
                if (*width as usize,*height as usize)==(w,h)),
                "EXIF {orientation}"
            );
            let mut dec = VideoDecoder::open(&path, 0, false).unwrap();
            assert_eq!((dec.width() as usize, dec.height() as usize), (w, h));
            let (pixels, _) = dec.decode_rgba_at_pts(0).unwrap();
            assert_eq!(dec.telemetry().frames_decoded, 1, "Reuse the initial still");
            for (i, pixel) in pixels.chunks_exact(4).enumerate() {
                let (x, y) = (i % w, i / w);
                let (sx, sy) = match orientation {
                    1 => (x, y),
                    2 => (159 - x, y),
                    3 => (159 - x, 95 - y),
                    4 => (x, 95 - y),
                    5 => (y, x),
                    6 => (y, 95 - x),
                    7 => (159 - y, 95 - x),
                    8 => (159 - y, x),
                    _ => unreachable!(),
                };
                let off = (sy * 160 + sx) * 4;
                assert_eq!(
                    pixel,
                    &src[off..off + 4],
                    "EXIF {orientation} at ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn still_png_probes_as_still_stream() {
        let dir = tempfile::tempdir().unwrap();
        let still = dir.path().join("plate.png");
        assert!(media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=64x48:d=1",
                "-frames:v",
                "1"
            ])
            .arg(&still)
            .status()
            .unwrap()
            .success());
        let probed = probe_media_asset(&still, "media/plate.png", Some("Plate")).unwrap();
        assert!(probed.vfr_indices.is_empty());
        let (id, stream) = probed.asset.streams.iter().next().unwrap();
        assert_eq!(id, "still");
        match stream {
            Stream::Still {
                width,
                height,
                color,
            } => {
                assert_eq!((*width, *height), (64, 48));
                assert!(
                    color == "bt709/rgb/full" || color == "srgb/rgb/full",
                    "{color}"
                );
            }
            other => panic!("expected still stream, got {other:?}"),
        }
    }

    #[test]
    fn delayed_audio_normalizes_against_container_zero() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("av.mov");
        // Audio input delayed 0.5 s behind video via per-input -itsoffset.
        assert!(media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x64:rate=24:duration=1",
                "-itsoffset",
                "0.5",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "mpeg4",
                "-c:a",
                "pcm_s16le",
                "-shortest",
            ])
            .arg(&out)
            .status()
            .unwrap()
            .success());
        let probed = probe_media_asset(&out, "media/av.mov", None).unwrap();
        let picture = probed.asset.streams.get("picture").expect("picture stream");
        let sound = probed.asset.streams.get("sound").expect("sound stream");
        match (picture, sound) {
            (
                Stream::Video {
                    start_offset: vo, ..
                },
                Stream::Audio {
                    start_offset: ao, ..
                },
            ) => {
                assert_eq!(*vo, None, "earliest stream defines the zero");
                assert_eq!(
                    *ao,
                    Some(WireRational::from_reduced(1, 2)),
                    "0.5 s delay survives"
                );
            }
            _ => panic!("expected video+audio streams"),
        }
        // Signed raw origins are preserved separately in probe metadata.
        let meta = probed
            .asset
            .extensions
            .as_ref()
            .unwrap()
            .get("ovp.probe")
            .unwrap();
        assert!(meta.contains_key("rawStart.picture"));
        assert!(meta.contains_key("rawStart.sound"));
    }

    fn run_ffmpeg(args: &[&str]) {
        assert!(
            media_tool("ffmpeg")
                .args(["-v", "error"])
                .args(args)
                .status()
                .unwrap()
                .success(),
            "{args:?}"
        );
    }

    fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| (*x as f64 - *y as f64).abs())
            .sum::<f64>()
            / a.len() as f64
    }

    #[test]
    fn rotated_stream_probes_upright_and_decodes_upright() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base.mp4");
        let base_s = base.to_str().unwrap().to_string();
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=24:duration=1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-chroma_sample_location",
            "center",
            "-crf",
            "18",
            &base_s,
        ]);
        // Stored 64x48 plus a 90° CCW display matrix, no re-encode.
        let rot = dir.path().join("rot.mp4");
        let rot_s = rot.to_str().unwrap().to_string();
        run_ffmpeg(&[
            "-display_rotation:v:0",
            "90",
            "-i",
            &base_s,
            "-c",
            "copy",
            &rot_s,
        ]);

        let probed = probe_media_asset(&rot, "media/rot.mp4", None).unwrap();
        match probed.asset.streams.get("picture").expect("picture stream") {
            Stream::Video {
                width,
                height,
                cadence,
                ..
            } => {
                assert_eq!((*width, *height), (48, 64));
                assert_eq!(*cadence, Cadence::Cfr);
            }
            other => panic!("expected video stream, got {other:?}"),
        }
        let meta = probed
            .asset
            .extensions
            .as_ref()
            .unwrap()
            .get("ovp.probe")
            .unwrap();
        assert!(
            meta.contains_key("display.picture"),
            "orientation must be recorded"
        );

        // FFmpeg 6.1 autorotates the subsampled YUV planes before upsampling.
        // Compare the known 90° matrix against FFmpeg's independent transpose
        // filter after conversion to RGBA, matching the editor's sampling order.
        // Pin centered 4:2:0 samples for both axes. FFmpeg versions differ
        // in whether they infer left chroma siting from H.264 by default.
        let out = media_tool("ffmpeg")
            .args(["-v", "error", "-noautorotate", "-i", &rot_s, "-vf",
                concat!("scale=64:48:flags=bilinear+accurate_rnd+full_chroma_int",
                        ":in_h_chr_pos=128:in_v_chr_pos=128:in_color_matrix=bt709,format=rgba,transpose=cclock"),
                "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), 48 * 64 * 4);

        let mut sw = VideoDecoder::open(&rot, 0, false).unwrap();
        assert_eq!((sw.width(), sw.height()), (48, 64));
        let (rgba_sw, _) = sw.decode_rgba_at_pts(0).unwrap();
        assert_eq!(rgba_sw.len(), 48 * 64 * 4);
        assert!(
            mean_abs_diff(&rgba_sw, &out.stdout) < 4.0,
            "software rotation must match ffmpeg transpose, MAE {}",
            mean_abs_diff(&rgba_sw, &out.stdout)
        );

        // Hardware decode of the same file converts through the CPU with the
        // same display raster (no zero-copy for oriented frames).
        let mut hw = VideoDecoder::open(&rot, 0, true).unwrap();
        match hw.decode_hw_or_rgba_at_pts(0).unwrap() {
            DecodedVideoFrame::CpuRgba {
                pixels,
                width,
                height,
                ..
            } => {
                assert_eq!((width, height), (48, 64));
                let bytes = if pixels.len() == 2 * out.stdout.len() {
                    pixels.chunks_exact(2).map(|c| c[1]).collect()
                } else {
                    pixels
                };
                assert_eq!(bytes.len(), out.stdout.len());
                assert!(
                    mean_abs_diff(&bytes, &out.stdout) < 4.0,
                    "hw decode must match ffmpeg transpose, MAE {}",
                    mean_abs_diff(&bytes, &out.stdout)
                );
            }
            DecodedVideoFrame::ZeroCopyCv { .. } => panic!("oriented frame must not zero-copy"),
        }
    }

    #[test]
    fn mirrored_camera_matrix_survives_decode_and_hardware_readback() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("camera.mp4");
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x96:rate=24:duration=1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-colorspace",
            "bt709",
            "-chroma_sample_location",
            "center",
            base.to_str().unwrap(),
        ]);
        let (src, _) = VideoDecoder::open(&base, 0, false)
            .unwrap()
            .decode_rgba_at_pts(0)
            .unwrap();
        // A vertical mirror alone reports an angle of zero. A mirror after
        // a quarter turn has the same dimensions as the unmirrored rotation.
        for (angle, flag, w, h) in [
            ("0", "-display_vflip:v:0", 160usize, 96usize),
            ("90", "-display_hflip:v:0", 96, 160),
        ] {
            let path = dir.path().join(format!("mirror{angle}.mp4"));
            run_ffmpeg(&[
                "-display_rotation:v:0",
                angle,
                flag,
                "-i",
                base.to_str().unwrap(),
                "-c",
                "copy",
                path.to_str().unwrap(),
            ]);
            let asset = probe_media_asset(&path, "camera.mp4", None).unwrap().asset;
            let note = &asset.extensions.as_ref().unwrap()["ovp.probe"]["display.picture"];
            assert!(note.as_str().unwrap().contains("vflip"), "{note}");
            let mut expected = vec![0; src.len()];
            for (i, pixel) in expected.chunks_exact_mut(4).enumerate() {
                let (x, y) = (i % w, i / w);
                let (sx, sy) = if angle == "0" {
                    (x, 95 - y)
                } else {
                    (159 - y, 95 - x)
                };
                let start = 4 * (sy * 160 + sx);
                pixel.copy_from_slice(&src[start..start + 4]);
            }
            let mut sw = VideoDecoder::open(&path, 0, false).unwrap();
            let (rgba, _) = sw.decode_rgba_at_pts(0).unwrap();
            assert_eq!(mean_abs_diff(&rgba, &expected), 0.0);
            let mut hw = VideoDecoder::open(&path, 0, true).unwrap();
            let DecodedVideoFrame::CpuRgba {
                pixels,
                width,
                height,
                ..
            } = hw.decode_hw_or_rgba_at_pts(0).unwrap()
            else {
                panic!("A reflected frame must not bypass orientation")
            };
            assert_eq!((width as usize, height as usize), (w, h));
            let bytes = if pixels.len() == expected.len() * 2 {
                pixels.chunks_exact(2).map(|c| c[1]).collect()
            } else {
                pixels
            };
            assert!(mean_abs_diff(&bytes, &expected) < 4.0);
        }
    }

    #[test]
    fn normal_stream_still_zero_copies_under_hardware() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base.mp4");
        let base_s = base.to_str().unwrap().to_string();
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x360:rate=24:duration=1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-crf",
            "18",
            &base_s,
        ]);
        let mut dec = VideoDecoder::open(&base, 0, true).unwrap();
        assert_eq!((dec.width(), dec.height()), (640, 360));
        match dec.decode_hw_or_rgba_at_pts(0).unwrap() {
            DecodedVideoFrame::ZeroCopyCv { width, height, .. } => {
                assert_eq!((width, height), (640, 360))
            }
            // Non-Apple platforms have no VideoToolbox: CPU raster matches.
            #[cfg(not(target_os = "macos"))]
            DecodedVideoFrame::CpuRgba {
                pixels,
                width,
                height,
                ..
            } => {
                assert_eq!((width, height), (640, 360));
                assert_eq!(pixels.len(), 640 * 360 * 4);
            }
            #[cfg(target_os = "macos")]
            DecodedVideoFrame::CpuRgba { .. } => panic!("normal hw decode must zero-copy on macOS"),
        }
        // Cover consecutive B-frames, a jump, reverse seek and the final frame.
        let mut software = VideoDecoder::open(&base, 0, false).unwrap();
        for n in [0, 1, 2, 19, 4, 5, 23] {
            let target = Rational::new(n, 24).unwrap();
            let (auto, pts) = dec.decode_rgba_at_seconds(target).unwrap();
            let (reference, sw_pts) = software.decode_rgba_at_seconds(target).unwrap();
            assert_eq!(pts, sw_pts, "different presentation time at frame {n}");
            assert!(
                mean_abs_diff(&auto, &reference) < 4.0,
                "different pixels at frame {n}"
            );
        }
        assert_eq!(software.telemetry().hw_frames, 0);
        if dec.telemetry().hw_frames > 0 {
            assert!(dec.telemetry().hardware_backend.is_some());
        }
    }

    #[test]
    fn nonsquare_pixels_probe_square_raster_and_decode() {
        let dir = tempfile::tempdir().unwrap();
        let sar = dir.path().join("sar.mp4");
        let sar_s = sar.to_str().unwrap().to_string();
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x64:rate=24:duration=1",
            "-vf",
            "setsar=4/3",
            "-c:v",
            "mpeg4",
            &sar_s,
        ]);
        let probed = probe_media_asset(&sar, "media/sar.mp4", None).unwrap();
        match probed.asset.streams.get("picture").expect("picture stream") {
            Stream::Video { width, height, .. } => assert_eq!((*width, *height), (85, 64)),
            other => panic!("expected video stream, got {other:?}"),
        }
        let mut dec = VideoDecoder::open(&sar, 0, false).unwrap();
        assert_eq!((dec.width(), dec.height()), (85, 64));
        let (rgba, _) = dec.decode_rgba_at_pts(0).unwrap();
        assert_eq!(rgba.len(), 85 * 64 * 4);
        let out = media_tool("ffmpeg")
            .args([
                "-v",
                "error",
                "-i",
                &sar_s,
                "-vf",
                // Match the editor's BT.709 fallback for untagged input and
                // centered chroma. FFmpeg CLI defaults vary by build.
                concat!(
                    "scale=85:64:flags=bilinear+accurate_rnd+full_chroma_int",
                    ":in_h_chr_pos=128:in_v_chr_pos=128:in_color_matrix=bt709"
                ),
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(out.status.success() && out.stdout.len() == 85 * 64 * 4);
        let difference = mean_abs_diff(&rgba, &out.stdout);
        assert!(
            difference < 4.0,
            "SAR resampling must match bilinear scale, MAE {difference}"
        );
    }

    #[test]
    fn sdr_601_and_2020_matrices_import_as_sdr() {
        let dir = tempfile::tempdir().unwrap();
        for (name, space, prim, trc) in [
            ("c601.mp4", "smpte170m", "smpte170m", "smpte170m"),
            ("c2020.mp4", "bt2020nc", "bt2020", "bt709"),
        ] {
            let path = dir.path().join(name);
            let ps = path.to_str().unwrap().to_string();
            run_ffmpeg(&[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:size=64x64:rate=24:duration=1",
                "-colorspace",
                space,
                "-color_primaries",
                prim,
                "-color_trc",
                trc,
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                &ps,
            ]);
            let probed = probe_media_asset(&path, &format!("media/{name}"), None).unwrap();
            match probed.asset.streams.get("picture").expect("picture stream") {
                Stream::Video {
                    color,
                    width,
                    height,
                    ..
                } => {
                    assert_eq!(color, "bt709/yuv/limited", "{name}");
                    assert_eq!((*width, *height), (64, 64));
                }
                other => panic!("expected video stream, got {other:?}"),
            }
            let mut dec = VideoDecoder::open(&path, 0, false).unwrap();
            let (rgba, _) = dec.decode_rgba_at_pts(0).unwrap();
            assert_eq!(rgba.len(), 64 * 64 * 4);
            let (r, g, b) = (rgba[0] as u16, rgba[1] as u16, rgba[2] as u16);
            assert!(r > 150 && g < 120 && b < 120, "{name}: {r} {g} {b}");
        }
    }

    #[test]
    fn vfr_detected_from_intervals_and_sidecar_roundtrips() {
        // Non-uniform spacing is VFR even when the container rates agree.
        assert_eq!(
            cadence_from_intervals(&[0, 1001, 2002, 3003], 4004),
            Cadence::Cfr
        );
        assert_eq!(
            cadence_from_intervals(&[0, 1001, 2002, 3500], 4501),
            Cadence::Vfr
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vfr.mp4");
        let ps = path.to_str().unwrap().to_string();
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x64:rate=30:duration=2",
            "-vf",
            "select='not(eq(mod(n\\,13)\\,0)+eq(mod(n\\,29)\\,5))'",
            "-fps_mode:v",
            "vfr",
            "-c:v",
            "mpeg4",
            &ps,
        ]);
        let probed = probe_media_asset(&path, "media/vfr.mp4", None).unwrap();
        let (hash, asset_hash) = match probed.asset.streams.get("picture").expect("picture stream")
        {
            Stream::Video {
                cadence,
                index_hash,
                ..
            } => {
                assert_eq!(*cadence, Cadence::Vfr);
                (
                    index_hash.clone().expect("vfr sidecar"),
                    probed.asset.sha256.clone(),
                )
            }
            other => panic!("expected video stream, got {other:?}"),
        };
        let (side_hash, index) = probed
            .vfr_indices
            .get("picture")
            .expect("vfr index")
            .clone();
        assert_eq!(side_hash, hash);
        check_vfr_sidecar(&index, &asset_hash, "picture", &hash).unwrap();
        let t0 = Rational::ZERO;
        assert_eq!(
            vfr_frame_pts(&index, &asset_hash, "picture", t0).unwrap(),
            index.pts[0]
        );
    }
}

/// Scan sequentially with a bounded decoder window and one accumulator per bin.
pub fn waveform_file(
    path: &Path,
    idx: i32,
    duration: ovp_time::WireRational,
    bins: usize,
) -> OvpResult<ovp_audio::WaveformTile> {
    let bins = bins.clamp(1, 4096);
    let samples = (Rational::from_wire_nonneg(duration)?.to_f64() * 48000.).ceil() as usize;
    let width = samples.div_ceil(bins).max(1);
    let mut peaks = vec![0f32; bins];
    let mut sums = vec![0f64; bins];
    let mut counts = vec![0usize; bins];
    let mut windows = audio_cursor::Windows::default();
    let mut pos = 0usize;
    loop {
        let buf = windows.read(path, idx, pos as i64, 48000)?;
        for (&l, &r) in buf.left.iter().zip(&buf.right) {
            let b = (pos / width).min(bins - 1);
            peaks[b] = peaks[b].max(l.abs()).max(r.abs()).min(1.);
            sums[b] += 0.5 * (f64::from(l).powi(2) + f64::from(r).powi(2));
            counts[b] += 1;
            pos += 1;
        }
        if buf.len() < 48000 {
            break;
        }
    }
    let used = pos.div_ceil(width).min(bins);
    peaks.truncate(used);
    let rms = sums
        .into_iter()
        .zip(counts)
        .take(used)
        .map(|(sq, n)| (sq / n as f64).sqrt().min(1.) as f32)
        .collect();
    Ok(ovp_audio::WaveformTile {
        samples_per_bin: width,
        peaks,
        rms,
    })
}

/// Trim returned stems without allocating the complete handoff or source.
pub fn trim_audio_to_wav(path: &Path, start: i64, len: i64, dest: &Path) -> OvpResult<()> {
    let end = start
        .checked_add(len)
        .filter(|_| start >= 0 && len > 0)
        .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "Invalid stem range"))?;
    // Check the input before the decoder quietly converts everything to
    // 48 kHz stereo. A channel or rate mismatch needs an explicit conform.
    let meta = probe_metadata(path)?;
    let stream = &meta["streams"][0];
    let rate = stream["sample_rate"].as_str().unwrap_or("unknown");
    let channels = stream["channels"].as_u64().unwrap_or(0);
    if stream["codec_type"] != "audio"
        || rate != "48000"
        || channels != 2
        || !matches!(
            stream["channel_layout"].as_str(),
            None | Some("stereo" | "unknown" | "")
        )
    {
        return Err(OvpError::new(
            ErrorCode::StreamType,
            format!("Expected a 48 kHz stereo stem. The return has {channels} channels at {rate} Hz. Export the edit as 48 kHz stereo WAV and try again."),
        ));
    }
    let mut windows = audio_cursor::Windows::default();
    let mut exhausted = false;
    let chunks = (start..end).step_by(48000).map(|pos| {
        let n = (end - pos).min(48000);
        if exhausted {
            return Ok(AudioBuffer48k::silence(n as usize));
        }
        let mut buf = windows.read(path, 0, pos, n)?;
        if !buf.left.iter().chain(&buf.right).all(|sample| sample.is_finite()) {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "The returned stem contains invalid audio samples. Check it in the audio editor and export it again.",
            ));
        }
        if buf.len() == 0 && pos == start {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "No audio remains after the handoff pre-roll",
            ));
        }
        if buf.len() != n as usize {
            exhausted = true;
            buf.left.resize(n as usize, 0.);
            buf.right.resize(n as usize, 0.);
        }
        Ok(buf)
    });
    ovp_audio::write_wav_chunks(dest, len as usize, chunks)
}
