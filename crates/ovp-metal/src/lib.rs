//! Native Apple Silicon Metal linear-light RGBA16F compositor (`ovp-metal`) with
//! 3-way color grading, `.cube` 3D LUT sampling, real-time GPU video scopes, and a
//! portable wgpu compositor with a CPU fallback on Windows and Linux.

pub mod motion;

use ovp_format::{ErrorCode, OvpError, OvpResult};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::path::Path;

#[cfg(feature = "wgpu-gpu")]
pub mod wgpu_backend;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u32)]
pub enum TransferMode {
    Srgb = 0,
    Rec709Scene = 1,
    Bt1886Display = 2,
    Linear = 3,
    Pq2084 = 4,
    Hlg = 5,
}

/// Embedded portable WGSL shader source for cross-platform `wgpu` GPU backends (Windows/Linux).
pub const PORTABLE_WGSL_SOURCE: &str = include_str!("../native/ovp_portable.wgsl");

impl TransferMode {
    pub fn from_color_profile(profile: &str) -> Self {
        if profile.starts_with("srgb/") {
            Self::Srgb
        } else if profile.contains("pq") || profile.contains("2084") {
            Self::Pq2084
        } else if profile.contains("hlg") || profile.contains("std-b67") {
            Self::Hlg
        } else if profile.starts_with("bt709/") {
            Self::Rec709Scene
        } else if profile.contains("bt1886") {
            Self::Bt1886Display
        } else {
            Self::Srgb
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorGradeParams {
    pub lift_r: f32,
    pub lift_g: f32,
    pub lift_b: f32,
    pub gamma_r: f32,
    pub gamma_g: f32,
    pub gamma_b: f32,
    pub gain_r: f32,
    pub gain_g: f32,
    pub gain_b: f32,
    pub temp: f32,
    pub tint: f32,
    pub saturation: f32,
    pub contrast: f32,
}

impl Default for ColorGradeParams {
    fn default() -> Self {
        Self {
            lift_r: 0.0,
            lift_g: 0.0,
            lift_b: 0.0,
            gamma_r: 1.0,
            gamma_g: 1.0,
            gamma_b: 1.0,
            gain_r: 1.0,
            gain_g: 1.0,
            gain_b: 1.0,
            temp: 0.0,
            tint: 0.0,
            saturation: 1.0,
            contrast: 1.0,
        }
    }
}

/// Parsed Adobe/Resolve `.cube` 3D LUT ready for `MTLTextureType3D` (`MTLPixelFormatRGBA32Float`).
#[derive(Debug, Clone)]
pub struct CubeLut3D {
    pub title: String,
    pub size: u32,
    /// `size * size * size * 4` floats in RGBA order (R varies fastest, matching Metal 3D X/Y/Z).
    pub rgba32f: Vec<f32>,
}

impl CubeLut3D {
    pub fn parse_cube_file(path: impl AsRef<Path>) -> OvpResult<Self> {
        let raw = std::fs::read_to_string(path.as_ref()).map_err(|e| {
            OvpError::new(
                ErrorCode::IoFailure,
                format!("failed to read .cube LUT {}: {e}", path.as_ref().display()),
            )
        })?;
        Self::parse_cube_str(&raw)
    }

    pub fn parse_cube_str(text: &str) -> OvpResult<Self> {
        let mut title = String::from("Untitled LUT");
        let mut size: Option<u32> = None;
        let mut domain_min = [0.0f32; 3];
        let mut domain_max = [1.0f32; 3];
        let mut rgba32f: Vec<f32> = Vec::new();

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("TITLE") {
                title = rest.trim().trim_matches('"').to_string();
                continue;
            }
            if let Some(rest) = line.strip_prefix("LUT_3D_SIZE") {
                let n: u32 = rest.trim().parse().map_err(|_| {
                    OvpError::new(ErrorCode::SchemaInvalid, "invalid LUT_3D_SIZE in .cube")
                })?;
                if !(2..=65).contains(&n) {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        format!("unsupported LUT_3D_SIZE {n} (expected 2..=65)"),
                    ));
                }
                size = Some(n);
                rgba32f.reserve((n as usize).pow(3) * 4);
                continue;
            }
            if let Some(rest) = line.strip_prefix("DOMAIN_MIN") {
                let vals: Vec<f32> = rest
                    .split_whitespace()
                    .filter_map(|t| t.parse::<f32>().ok())
                    .collect();
                if vals.len() == 3 {
                    domain_min = [vals[0], vals[1], vals[2]];
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("DOMAIN_MAX") {
                let vals: Vec<f32> = rest
                    .split_whitespace()
                    .filter_map(|t| t.parse::<f32>().ok())
                    .collect();
                if vals.len() == 3 {
                    domain_max = [vals[0], vals[1], vals[2]];
                }
                continue;
            }
            if line.starts_with("LUT_1D_SIZE") || line.starts_with("LUT_1D_INPUT_RANGE") {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 {
                if let (Ok(r), Ok(g), Ok(b)) = (
                    parts[0].parse::<f32>(),
                    parts[1].parse::<f32>(),
                    parts[2].parse::<f32>(),
                ) {
                    let norm = |v: f32, lo: f32, hi: f32| {
                        let span = (hi - lo).max(1e-6);
                        ((v - lo) / span).clamp(0.0, 1.0)
                    };
                    rgba32f.push(norm(r, domain_min[0], domain_max[0]));
                    rgba32f.push(norm(g, domain_min[1], domain_max[1]));
                    rgba32f.push(norm(b, domain_min[2], domain_max[2]));
                    rgba32f.push(1.0);
                }
            }
        }

        let sz = size.ok_or_else(|| {
            OvpError::new(
                ErrorCode::SchemaInvalid,
                "missing LUT_3D_SIZE in .cube file",
            )
        })?;
        let expected_floats = (sz as usize).pow(3) * 4;
        if rgba32f.len() != expected_floats {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                format!(
                    ".cube LUT entry count mismatch: got {} triples, expected {}",
                    rgba32f.len() / 4,
                    expected_floats / 4
                ),
            ));
        }
        Ok(Self {
            title,
            size: sz,
            rgba32f,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoScopes {
    pub wave_width: u32,
    pub wave_height: u32,
    pub parade_width: u32,
    pub parade_height: u32,
    pub vector_size: u32,
    /// `128 * 64` log-normalized Luma Waveform densities `[0..255]`.
    pub luma_wave: Vec<u8>,
    /// `3 * 64 * 64` log-normalized RGB Parade densities `[0..255]`.
    pub rgb_parade: Vec<u8>,
    /// `64 * 64` log-normalized Cb/Cr Vectorscope densities `[0..255]`.
    pub vectorscope: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct MetalLayer<'a> {
    #[cfg(target_os = "macos")]
    pub passes: Vec<MetalLayer<'a>>,
    pub src_w: u32,
    pub src_h: u32,
    pub transfer_in: TransferMode,
    pub yuv_full_range: bool,
    pub exposure_stops: f32,
    pub opacity: f32,
    pub fade_gain: f32,
    pub tx: f32,
    pub ty: f32,
    pub scale: f32,
    pub rotation_deg: f32,
    pub crop_left: f32,
    pub crop_right: f32,
    pub crop_top: f32,
    pub crop_bottom: f32,
    pub grade: ColorGradeParams,
    pub lut_intensity: f32,
    pub lut_3d: Option<&'a CubeLut3D>,
    pub rgba_pixels: Option<&'a [u8]>,
    pub cv_pixel_buffer: *mut c_void,
}

impl<'a> MetalLayer<'a> {
    pub fn from_rgba(w: u32, h: u32, pixels: &'a [u8], transfer_in: TransferMode) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            passes: Vec::new(),
            src_w: w,
            src_h: h,
            transfer_in,
            yuv_full_range: true,
            exposure_stops: 0.0,
            opacity: 1.0,
            fade_gain: 1.0,
            tx: 0.0,
            ty: 0.0,
            scale: 1.0,
            rotation_deg: 0.0,
            crop_left: 0.0,
            crop_right: 0.0,
            crop_top: 0.0,
            crop_bottom: 0.0,
            grade: ColorGradeParams::default(),
            lut_intensity: 0.0,
            lut_3d: None,
            rgba_pixels: Some(pixels),
            cv_pixel_buffer: std::ptr::null_mut(),
        }
    }

    /// Construct a zero-copy layer referencing a retained VideoToolbox `CVPixelBufferRef`.
    /// # Safety
    /// Caller must ensure `cv_pixel_buffer` stays alive through the synchronous composite call.
    pub unsafe fn from_cv_pixel_buffer(
        w: u32,
        h: u32,
        cv_pixel_buffer: *mut c_void,
        transfer_in: TransferMode,
        yuv_full_range: bool,
    ) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            passes: Vec::new(),
            src_w: w,
            src_h: h,
            transfer_in,
            yuv_full_range,
            exposure_stops: 0.0,
            opacity: 1.0,
            fade_gain: 1.0,
            tx: 0.0,
            ty: 0.0,
            scale: 1.0,
            rotation_deg: 0.0,
            crop_left: 0.0,
            crop_right: 0.0,
            crop_top: 0.0,
            crop_bottom: 0.0,
            grade: ColorGradeParams::default(),
            lut_intensity: 0.0,
            lut_3d: None,
            rgba_pixels: None,
            cv_pixel_buffer,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetalStats {
    pub device_name: String,
    pub frames_rendered: u64,
    pub zero_copy_cv_frames: u64,
    pub cpu_upload_frames: u64,
    pub pooled_textures: u32,
    pub last_gpu_ms: f64,
}

// ============================================================================
// macOS Apple Silicon Metal Backend
// ============================================================================

#[cfg(target_os = "macos")]
mod macos_metal {
    use super::*;
    use std::ffi::CStr;

    static METALLIB_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ovp_metal.metallib"));

    #[repr(C)]
    struct OvpMetalContext {
        _private: [u8; 0],
    }

    #[repr(C)]
    struct OvpMetalLayerInput {
        src_w: u32,
        src_h: u32,
        transfer_in: u32,
        yuv_full_range: u32,
        exposure_stops: f32,
        opacity: f32,
        fade_gain: f32,
        tx: f32,
        ty: f32,
        scale: f32,
        rotation_deg: f32,
        crop_left: f32,
        crop_right: f32,
        crop_top: f32,
        crop_bottom: f32,
        lift_r: f32,
        lift_g: f32,
        lift_b: f32,
        gamma_r: f32,
        gamma_g: f32,
        gamma_b: f32,
        gain_r: f32,
        gain_g: f32,
        gain_b: f32,
        temp: f32,
        tint: f32,
        saturation: f32,
        contrast: f32,
        lut_intensity: f32,
        lut_size: u32,
        lut_rgba32f: *const f32,
        rgba16: u32,
        rgba_pixels: *const u8,
        cv_pixel_buffer: *mut c_void,
        passes: *const OvpMetalLayerInput,
        pass_count: u32,
    }

    #[repr(C)]
    struct OvpMetalScopesRaw {
        luma_wave: [u8; 128 * 64],
        rgb_parade: [u8; 3 * 64 * 64],
        vectorscope: [u8; 64 * 64],
    }

    #[repr(C)]
    struct OvpMetalStatsRaw {
        device_name: [std::os::raw::c_char; 128],
        frames_rendered: u64,
        zero_copy_cv_frames: u64,
        cpu_upload_frames: u64,
        pooled_textures: u32,
        last_gpu_ms: f64,
    }

    extern "C" {
        fn ovp_metal_create(metallib_bytes: *const u8, metallib_len: usize)
            -> *mut OvpMetalContext;
        fn ovp_metal_destroy(ctx: *mut OvpMetalContext);
        fn ovp_metal_get_stats(ctx: *mut OvpMetalContext, out_stats: *mut OvpMetalStatsRaw);
        fn ovp_metal_transfer_probe(
            ctx: *mut OvpMetalContext,
            linear_in: *const f32,
            out_codes: *mut u32,
            count: u32,
        ) -> i32;
        fn ovp_metal_composite(
            ctx: *mut OvpMetalContext,
            width: u32,
            height: u32,
            layers: *const OvpMetalLayerInput,
            layer_count: u32,
            dissolve_weight: f32,
            transfer_out: u32,
            opaque_black_bg: u32,
            wide: u32,
            out_rgba: *mut u8,
            ca_metal_layer: *mut c_void,
        ) -> i32;
        fn ovp_metal_compute_scopes(
            ctx: *mut OvpMetalContext,
            width: u32,
            height: u32,
            layers: *const OvpMetalLayerInput,
            layer_count: u32,
            dissolve_weight: f32,
            transfer_out: u32,
            out_scopes: *mut OvpMetalScopesRaw,
        ) -> i32;
    }

    pub struct MetalCompositor {
        raw: *mut OvpMetalContext,
    }

    // Serialized behind Mutex by callers (single render owner thread per V4 §7).
    unsafe impl Send for MetalCompositor {}

    impl MetalCompositor {
        pub fn new() -> OvpResult<Self> {
            let raw = unsafe { ovp_metal_create(METALLIB_BYTES.as_ptr(), METALLIB_BYTES.len()) };
            if raw.is_null() {
                return Err(OvpError::new(
                    ErrorCode::WorkerCrash,
                    "failed to initialize Apple Metal device or compile pipeline states",
                ));
            }
            Ok(Self { raw })
        }

        pub fn stats(&self) -> MetalStats {
            let mut s = OvpMetalStatsRaw {
                device_name: [0; 128],
                frames_rendered: 0,
                zero_copy_cv_frames: 0,
                cpu_upload_frames: 0,
                pooled_textures: 0,
                last_gpu_ms: 0.0,
            };
            unsafe { ovp_metal_get_stats(self.raw, &mut s) };
            let name = unsafe { CStr::from_ptr(s.device_name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            MetalStats {
                device_name: name,
                frames_rendered: s.frames_rendered,
                zero_copy_cv_frames: s.zero_copy_cv_frames,
                cpu_upload_frames: s.cpu_upload_frames,
                pooled_textures: s.pooled_textures,
                last_gpu_ms: s.last_gpu_ms,
            }
        }

        pub fn transfer_probe(
            &mut self,
            linear_samples: &[f32],
        ) -> OvpResult<Vec<(u32, u32, u32)>> {
            let mut codes = vec![0u32; linear_samples.len() * 3];
            let rc = unsafe {
                ovp_metal_transfer_probe(
                    self.raw,
                    linear_samples.as_ptr(),
                    codes.as_mut_ptr(),
                    linear_samples.len() as u32,
                )
            };
            if rc != 0 {
                return Err(OvpError::new(
                    ErrorCode::WorkerCrash,
                    format!("metal transfer probe failed ({rc})"),
                ));
            }
            Ok(codes.chunks_exact(3).map(|c| (c[0], c[1], c[2])).collect())
        }

        fn build_inputs(
            layers: &[MetalLayer<'_>],
            storage: &mut Vec<Vec<OvpMetalLayerInput>>,
        ) -> OvpResult<Vec<OvpMetalLayerInput>> {
            let mut out = Vec::with_capacity(layers.len());
            for l in layers {
                let ptr = match l.rgba_pixels {
                    Some(slice) => {
                        let expected = (l.src_w as usize) * (l.src_h as usize) * 4;
                        if slice.len() != expected && slice.len() != expected * 2 {
                            return Err(OvpError::new(
                                ErrorCode::InvalidInput,
                                format!("layer rgba len {} != expected {}", slice.len(), expected),
                            ));
                        }
                        slice.as_ptr()
                    }
                    None => std::ptr::null(),
                };
                let (lut_size, lut_ptr) = match l.lut_3d {
                    Some(lut) => (lut.size, lut.rgba32f.as_ptr()),
                    None => (0, std::ptr::null()),
                };
                let passes = if l.passes.is_empty() {
                    std::ptr::null()
                } else {
                    let next = Self::build_inputs(&l.passes, storage)?;
                    let ptr = next.as_ptr();
                    storage.push(next);
                    ptr
                };
                out.push(OvpMetalLayerInput {
                    passes,
                    pass_count: l.passes.len() as u32,
                    src_w: l.src_w,
                    src_h: l.src_h,
                    transfer_in: l.transfer_in as u32,
                    yuv_full_range: u32::from(l.yuv_full_range),
                    exposure_stops: l.exposure_stops,
                    opacity: l.opacity,
                    fade_gain: l.fade_gain,
                    tx: l.tx,
                    ty: l.ty,
                    scale: l.scale,
                    rotation_deg: l.rotation_deg,
                    crop_left: l.crop_left,
                    crop_right: l.crop_right,
                    crop_top: l.crop_top,
                    crop_bottom: l.crop_bottom,
                    lift_r: l.grade.lift_r,
                    lift_g: l.grade.lift_g,
                    lift_b: l.grade.lift_b,
                    gamma_r: l.grade.gamma_r,
                    gamma_g: l.grade.gamma_g,
                    gamma_b: l.grade.gamma_b,
                    gain_r: l.grade.gain_r,
                    gain_g: l.grade.gain_g,
                    gain_b: l.grade.gain_b,
                    temp: l.grade.temp,
                    tint: l.grade.tint,
                    saturation: l.grade.saturation,
                    contrast: l.grade.contrast,
                    lut_intensity: l.lut_intensity,
                    lut_size,
                    lut_rgba32f: lut_ptr,
                    rgba16: u32::from(
                        l.rgba_pixels
                            .is_some_and(|p| p.len() == l.src_w as usize * l.src_h as usize * 8),
                    ),
                    rgba_pixels: ptr,
                    cv_pixel_buffer: l.cv_pixel_buffer,
                });
            }
            Ok(out)
        }

        pub fn composite_to_rgba(
            &mut self,
            width: u32,
            height: u32,
            layers: &[MetalLayer<'_>],
            dissolve_weight: Option<f32>,
            transfer_out: TransferMode,
            opaque_black_bg: bool,
        ) -> OvpResult<Vec<u8>> {
            self.composite_encoded(
                width,
                height,
                layers,
                dissolve_weight,
                transfer_out,
                opaque_black_bg,
                false,
            )
        }

        pub fn composite_encoded(
            &mut self,
            width: u32,
            height: u32,
            layers: &[MetalLayer<'_>],
            dissolve_weight: Option<f32>,
            transfer_out: TransferMode,
            opaque_black_bg: bool,
            wide: bool,
        ) -> OvpResult<Vec<u8>> {
            let mut storage = Vec::new();
            let inputs = Self::build_inputs(layers, &mut storage)?;
            let mut out =
                vec![0u8; (width as usize) * (height as usize) * if wide { 8 } else { 4 }];
            let w = dissolve_weight.unwrap_or(-1.0);
            let rc = unsafe {
                ovp_metal_composite(
                    self.raw,
                    width,
                    height,
                    inputs.as_ptr(),
                    inputs.len() as u32,
                    w,
                    transfer_out as u32,
                    u32::from(opaque_black_bg),
                    u32::from(wide),
                    out.as_mut_ptr(),
                    std::ptr::null_mut(),
                )
            };
            if rc != 0 {
                return Err(OvpError::new(
                    ErrorCode::WorkerCrash,
                    format!("metal composite failed ({rc})"),
                ));
            }
            Ok(out)
        }

        /// Present directly to an Apple `CAMetalLayer*` drawable without CPU readback.
        /// # Safety
        /// `ca_metal_layer` must be a valid `CAMetalLayer*` pointer.
        pub unsafe fn present_to_layer(
            &mut self,
            width: u32,
            height: u32,
            layers: &[MetalLayer<'_>],
            dissolve_weight: Option<f32>,
            transfer_out: TransferMode,
            ca_metal_layer: *mut c_void,
        ) -> OvpResult<()> {
            let mut storage = Vec::new();
            let inputs = Self::build_inputs(layers, &mut storage)?;
            let w = dissolve_weight.unwrap_or(-1.0);
            let rc = ovp_metal_composite(
                self.raw,
                width,
                height,
                inputs.as_ptr(),
                inputs.len() as u32,
                w,
                transfer_out as u32,
                1,
                0,
                std::ptr::null_mut(),
                ca_metal_layer,
            );
            if rc != 0 {
                return Err(OvpError::new(
                    ErrorCode::WorkerCrash,
                    format!("metal present failed ({rc})"),
                ));
            }
            Ok(())
        }

        /// Compute real-time Luma Waveform, RGB Parade, and Vectorscope directly on Metal GPU.
        pub fn compute_scopes(
            &mut self,
            width: u32,
            height: u32,
            layers: &[MetalLayer<'_>],
            dissolve_weight: Option<f32>,
            transfer_out: TransferMode,
        ) -> OvpResult<VideoScopes> {
            let mut storage = Vec::new();
            let inputs = Self::build_inputs(layers, &mut storage)?;
            let mut raw = Box::new(OvpMetalScopesRaw {
                luma_wave: [0u8; 128 * 64],
                rgb_parade: [0u8; 3 * 64 * 64],
                vectorscope: [0u8; 64 * 64],
            });
            let w = dissolve_weight.unwrap_or(-1.0);
            let rc = unsafe {
                ovp_metal_compute_scopes(
                    self.raw,
                    width,
                    height,
                    inputs.as_ptr(),
                    inputs.len() as u32,
                    w,
                    transfer_out as u32,
                    raw.as_mut(),
                )
            };
            if rc != 0 {
                return Err(OvpError::new(
                    ErrorCode::WorkerCrash,
                    format!("metal compute scopes failed ({rc})"),
                ));
            }
            Ok(VideoScopes {
                wave_width: 128,
                wave_height: 64,
                parade_width: 64,
                parade_height: 64,
                vector_size: 64,
                luma_wave: raw.luma_wave.to_vec(),
                rgb_parade: raw.rgb_parade.to_vec(),
                vectorscope: raw.vectorscope.to_vec(),
            })
        }
    }

    impl Drop for MetalCompositor {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe { ovp_metal_destroy(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos_metal::MetalCompositor;

// ============================================================================
// Portable CPU Linear-Light Fallback for Linux & Windows Targets (Track #4)
// ============================================================================

#[cfg(any(test, not(target_os = "macos")))]
mod sdr;

#[cfg(any(test, not(target_os = "macos")))]
#[cfg_attr(test, allow(dead_code))]
mod cpu_fallback {
    use super::*;

    fn srgb_to_linear(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }
    fn linear_to_srgb(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    }
    fn rec709_to_linear(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if x < 0.081 {
            x / 4.5
        } else {
            ((x + 0.099) / 1.099).powf(1.0 / 0.45)
        }
    }
    fn linear_to_rec709(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if x < 0.018 {
            4.5 * x
        } else {
            1.099 * x.powf(0.45) - 0.099
        }
    }
    fn bt1886_to_linear(x: f32) -> f32 {
        x.clamp(0.0, 1.0).powf(2.4)
    }
    fn linear_to_bt1886(x: f32) -> f32 {
        x.clamp(0.0, 1.0).powf(1.0 / 2.4)
    }
    fn pq_to_linear(e: f32) -> f32 {
        let e = e.clamp(0.0, 1.0);
        let (m1, m2, c1, c2, c3) = (
            2610.0 / 16384.0,
            2523.0 / 32.0,
            3424.0 / 4096.0,
            2413.0 / 128.0,
            2392.0 / 128.0,
        );
        let p = e.powf(1.0 / m2);
        ((p - c1).max(0.0) / (c2 - c3 * p).max(1e-6)).powf(1.0 / m1) * 100.0
    }
    fn linear_to_pq(y: f32) -> f32 {
        let l = (y / 100.0).clamp(0.0, 1.0);
        let (m1, m2, c1, c2, c3) = (
            2610.0 / 16384.0,
            2523.0 / 32.0,
            3424.0 / 4096.0,
            2413.0 / 128.0,
            2392.0 / 128.0,
        );
        let ym1 = l.powf(m1);
        ((c1 + c2 * ym1) / (1.0 + c3 * ym1)).powf(m2)
    }
    fn hlg_to_linear(e: f32) -> f32 {
        let e = e.clamp(0.0, 1.0);
        if e <= 0.5 {
            (e * e) / 3.0
        } else {
            (((e - 0.55991073) / 0.17883277).exp() + 0.28466892) / 12.0
        }
    }
    fn linear_to_hlg(y: f32) -> f32 {
        let l = y.clamp(0.0, 1.0);
        if l <= 1.0 / 12.0 {
            (3.0 * l).sqrt()
        } else {
            0.17883277 * (12.0 * l - 0.28466892).ln() + 0.55991073
        }
    }

    // Linear D65 primaries conversion between the working space and HDR masters.
    fn to_bt2020(c: [f32; 3]) -> [f32; 3] {
        [
            0.627404 * c[0] + (0.329283) * c[1] + (0.043313) * c[2],
            0.069097 * c[0] + (0.919540) * c[1] + (0.011363) * c[2],
            0.016391 * c[0] + (0.088013) * c[1] + (0.895596) * c[2],
        ]
    }
    fn to_bt709(c: [f32; 3]) -> [f32; 3] {
        [
            1.660491 * c[0] + (-0.587641) * c[1] + (-0.072850) * c[2],
            -0.124550 * c[0] + (1.132900) * c[1] + (-0.008350) * c[2],
            -0.018151 * c[0] + (-0.100579) * c[1] + (1.118730) * c[2],
        ]
    }
    pub(super) fn decode_tr(c: [f32; 3], mode: TransferMode) -> [f32; 3] {
        match mode {
            TransferMode::Srgb => [
                srgb_to_linear(c[0]),
                srgb_to_linear(c[1]),
                srgb_to_linear(c[2]),
            ],
            TransferMode::Rec709Scene => [
                rec709_to_linear(c[0]),
                rec709_to_linear(c[1]),
                rec709_to_linear(c[2]),
            ],
            TransferMode::Bt1886Display => [
                bt1886_to_linear(c[0]),
                bt1886_to_linear(c[1]),
                bt1886_to_linear(c[2]),
            ],
            TransferMode::Pq2084 => {
                to_bt709([pq_to_linear(c[0]), pq_to_linear(c[1]), pq_to_linear(c[2])])
            }
            TransferMode::Hlg => to_bt709([
                hlg_to_linear(c[0]),
                hlg_to_linear(c[1]),
                hlg_to_linear(c[2]),
            ]),
            TransferMode::Linear => c,
        }
    }
    pub(super) fn encode_tr(c: [f32; 3], mode: TransferMode) -> [f32; 3] {
        match mode {
            TransferMode::Srgb => [
                linear_to_srgb(c[0]),
                linear_to_srgb(c[1]),
                linear_to_srgb(c[2]),
            ],
            TransferMode::Rec709Scene => [
                linear_to_rec709(c[0]),
                linear_to_rec709(c[1]),
                linear_to_rec709(c[2]),
            ],
            TransferMode::Bt1886Display => [
                linear_to_bt1886(c[0]),
                linear_to_bt1886(c[1]),
                linear_to_bt1886(c[2]),
            ],
            TransferMode::Pq2084 => {
                let c = to_bt2020(c);
                [linear_to_pq(c[0]), linear_to_pq(c[1]), linear_to_pq(c[2])]
            }
            TransferMode::Hlg => {
                let c = to_bt2020(c);
                [
                    linear_to_hlg(c[0]),
                    linear_to_hlg(c[1]),
                    linear_to_hlg(c[2]),
                ]
            }
            TransferMode::Linear => [
                c[0].clamp(0.0, 1.0),
                c[1].clamp(0.0, 1.0),
                c[2].clamp(0.0, 1.0),
            ],
        }
    }

    fn grade(mut rgb: [f32; 3], layer: &MetalLayer<'_>) -> [f32; 3] {
        let g = layer.grade;
        if g != ColorGradeParams::default() {
            let wb = [
                1.0 + 0.28 * g.temp + 0.12 * g.tint,
                1.0 - 0.16 * g.tint,
                1.0 - 0.28 * g.temp + 0.12 * g.tint,
            ];
            let gain = [g.gain_r, g.gain_g, g.gain_b];
            let lift = [g.lift_r, g.lift_g, g.lift_b];
            let gamma = [g.gamma_r, g.gamma_g, g.gamma_b];
            for c in 0..3 {
                rgb[c] = (rgb[c] * wb[c].max(0.1) * gain[c] + lift[c] * 0.22)
                    .max(0.0)
                    .powf(1.0 / gamma[c].clamp(0.1, 4.0));
                if g.contrast != 1.0 {
                    rgb[c] = 0.18 * (rgb[c].max(1e-5) / 0.18).powf(g.contrast);
                }
            }
            let y = rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722;
            for v in &mut rgb {
                *v = (y + (*v - y) * g.saturation).max(0.0);
            }
        }
        if let Some(cube) = layer
            .lut_3d
            .filter(|c| c.size >= 2 && layer.lut_intensity > 0.0)
        {
            let n = cube.size as usize;
            let coords = encode_tr(rgb, TransferMode::Rec709Scene)
                .map(|v| (v * (n - 1) as f32).clamp(0.0, (n - 1) as f32));
            let mut sample = [0.0; 3];
            for corner in 0..8 {
                let mut weight = 1.0;
                let mut index = 0;
                for c in (0..3).rev() {
                    let offset = (corner >> c) & 1;
                    let t = coords[c].fract();
                    weight *= if offset == 1 { t } else { 1.0 - t };
                    index = index * n + (coords[c] as usize + offset).min(n - 1);
                }
                for c in 0..3 {
                    sample[c] += weight * cube.rgba32f[index * 4 + c];
                }
            }
            let lut = decode_tr(sample, TransferMode::Rec709Scene);
            for c in 0..3 {
                rgb[c] += (lut[c] - rgb[c]) * layer.lut_intensity.clamp(0.0, 1.0);
            }
        }
        rgb
    }

    pub struct MetalCompositor {
        frames_rendered: u64,
    }

    impl MetalCompositor {
        pub fn new() -> OvpResult<Self> {
            Ok(Self { frames_rendered: 0 })
        }

        pub fn stats(&self) -> MetalStats {
            MetalStats {
                device_name: "CPU Linear Rec.709 Fallback".into(),
                frames_rendered: self.frames_rendered,
                zero_copy_cv_frames: 0,
                cpu_upload_frames: self.frames_rendered,
                pooled_textures: 0,
                last_gpu_ms: 0.0,
            }
        }

        pub fn transfer_probe(
            &mut self,
            linear_samples: &[f32],
        ) -> OvpResult<Vec<(u32, u32, u32)>> {
            Ok(linear_samples
                .iter()
                .map(|&x| {
                    (
                        (linear_to_srgb(x) * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u32,
                        (linear_to_rec709(x) * 255.0 + 0.5)
                            .floor()
                            .clamp(0.0, 255.0) as u32,
                        (linear_to_bt1886(x) * 255.0 + 0.5)
                            .floor()
                            .clamp(0.0, 255.0) as u32,
                    )
                })
                .collect())
        }

        pub fn composite_to_rgba(
            &mut self,
            width: u32,
            height: u32,
            layers: &[MetalLayer<'_>],
            dissolve_weight: Option<f32>,
            transfer_out: TransferMode,
            opaque_black_bg: bool,
        ) -> OvpResult<Vec<u8>> {
            self.composite_encoded(
                width,
                height,
                layers,
                dissolve_weight,
                transfer_out,
                opaque_black_bg,
                false,
            )
        }

        pub fn composite_encoded(
            &mut self,
            width: u32,
            height: u32,
            layers: &[MetalLayer<'_>],
            dissolve_weight: Option<f32>,
            transfer_out: TransferMode,
            opaque_black_bg: bool,
            wide: bool,
        ) -> OvpResult<Vec<u8>> {
            let n = (width as usize) * (height as usize);
            if !wide && layers.len() == 1 && dissolve_weight.is_none() {
                if let Some(frame) = sdr::single(width, height, &layers[0], transfer_out) {
                    self.frames_rendered += 1;
                    return Ok(frame);
                }
            }
            let mut accum = vec![[0.0f32; 4]; n];
            let eval_layer = |l: &MetalLayer<'_>| -> Vec<[f32; 4]> {
                let mut out = vec![[0.0f32; 4]; n];
                let Some(px) = l.rgba_pixels else { return out };
                let exp_mul = 2.0f32.powf(l.exposure_stops);
                let mul = l.opacity.clamp(0.0, 1.0) * l.fade_gain.clamp(0.0, 1.0);
                let sw = l.src_w as f32;
                let sh = l.src_h as f32;
                let footprint =
                    1.0 / ((width as f32 / sw).min(height as f32 / sh) * l.scale.max(0.0001));
                let taps = if footprint <= 1.01 {
                    1
                } else {
                    (footprint.ceil() as i32).clamp(2, 12)
                };
                let (sin, cos) = l.rotation_deg.to_radians().sin_cos();
                let wide = px.len() == l.src_w as usize * l.src_h as usize * 8;
                for y in 0..height {
                    for x in 0..width {
                        let dx = x as f32 + 0.5 - (0.5 + l.tx) * width as f32;
                        let dy = y as f32 + 0.5 - (0.5 + l.ty) * height as f32;
                        let cx = (dx * cos + dy * sin) * footprint + 0.5 * sw;
                        let cy = (dy * cos - dx * sin) * footprint + 0.5 * sh;
                        if cx < sw * l.crop_left
                            || cx >= sw * (1.0 - l.crop_right)
                            || cy < sh * l.crop_top
                            || cy >= sh * (1.0 - l.crop_bottom)
                        {
                            continue;
                        }
                        let mut sum = [0.0f32; 4];
                        for j in 0..taps {
                            for k in 0..taps {
                                let ox = ((k as f32 + 0.5) / taps as f32 - 0.5) * footprint;
                                let oy = ((j as f32 + 0.5) / taps as f32 - 0.5) * footprint;
                                // Each area tap represents one source texel on
                                // minification. Magnification interpolates its four neighbors.
                                let coordinate =
                                    |p: f32| if taps == 1 { p - 0.5 } else { p.floor() };
                                let tx = coordinate(cx + ox * cos + oy * sin);
                                let ty = coordinate(cy + oy * cos - ox * sin);
                                let (ix, iy) = (tx.floor(), ty.floor());
                                let (fx, fy) = (tx - ix, ty - iy);
                                for (dx, dy, w) in [
                                    (0., 0., (1. - fx) * (1. - fy)),
                                    (1., 0., fx * (1. - fy)),
                                    (0., 1., (1. - fx) * fy),
                                    (1., 1., fx * fy),
                                ] {
                                    if w == 0. {
                                        continue;
                                    }
                                    let sx = (ix + dx).clamp(0.0, sw - 1.0) as usize;
                                    let sy = (iy + dy).clamp(0.0, sh - 1.0) as usize;
                                    let so = (sy * l.src_w as usize + sx) * 4;
                                    let channel = |c: usize| {
                                        if wide {
                                            let i = 2 * (so + c);
                                            u16::from_le_bytes([px[i], px[i + 1]]) as f32 / 65535.0
                                        } else {
                                            px[so + c] as f32 / 255.0
                                        }
                                    };
                                    let a = channel(3) * w;
                                    let lin = decode_tr(
                                        [channel(0), channel(1), channel(2)],
                                        l.transfer_in,
                                    );
                                    for c in 0..3 {
                                        sum[c] += lin[c] * a;
                                    }
                                    sum[3] += a;
                                }
                            }
                        }
                        if sum[3] <= 0.0 {
                            continue;
                        }
                        let a = sum[3] * mul / (taps * taps) as f32;
                        let rgb = grade(
                            [
                                sum[0] * exp_mul / sum[3],
                                sum[1] * exp_mul / sum[3],
                                sum[2] * exp_mul / sum[3],
                            ],
                            l,
                        );
                        out[(y * width + x) as usize] = [rgb[0] * a, rgb[1] * a, rgb[2] * a, a];
                    }
                }
                out
            };

            if let Some(w) = dissolve_weight {
                if layers.len() == 2 {
                    let a = eval_layer(&layers[0]);
                    let b = eval_layer(&layers[1]);
                    for i in 0..n {
                        for c in 0..4 {
                            accum[i][c] = a[i][c] * (1.0 - w) + b[i][c] * w;
                        }
                    }
                }
            } else {
                for l in layers {
                    let fg = eval_layer(l);
                    for i in 0..n {
                        let inv_a = 1.0 - fg[i][3].clamp(0.0, 1.0);
                        for c in 0..4 {
                            accum[i][c] = fg[i][c] + accum[i][c] * inv_a;
                        }
                    }
                }
            }

            let mut out = vec![0u8; n * if wide { 8 } else { 4 }];
            for i in 0..n {
                let pm = accum[i];
                let (straight, a) = if opaque_black_bg {
                    ([pm[0], pm[1], pm[2]], 1.0)
                } else if pm[3] > 1e-6 {
                    (
                        [pm[0] / pm[3], pm[1] / pm[3], pm[2] / pm[3]],
                        pm[3].clamp(0.0, 1.0),
                    )
                } else {
                    ([0.0, 0.0, 0.0], 0.0)
                };
                let enc = encode_tr(straight, transfer_out);
                if wide {
                    for (c, value) in [enc[0], enc[1], enc[2], a].into_iter().enumerate() {
                        let at = i * 8 + c * 2;
                        let word = (value.clamp(0.0, 1.0) * 65535.0).round() as u16;
                        out[at..at + 2].copy_from_slice(&word.to_le_bytes());
                    }
                    continue;
                }
                for c in 0..3 {
                    out[4 * i + c] = sdr::quantize(
                        enc[c] * 255.0,
                        i % width as usize,
                        i / width as usize,
                        transfer_out,
                    );
                }
                out[i * 4 + 3] = (a * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8;
            }
            self.frames_rendered += 1;
            Ok(out)
        }

        pub unsafe fn present_to_layer(
            &mut self,
            _width: u32,
            _height: u32,
            _layers: &[MetalLayer<'_>],
            _dissolve_weight: Option<f32>,
            _transfer_out: TransferMode,
            _ca_metal_layer: *mut c_void,
        ) -> OvpResult<()> {
            Ok(())
        }

        pub fn compute_scopes(
            &mut self,
            width: u32,
            height: u32,
            layers: &[MetalLayer<'_>],
            dissolve_weight: Option<f32>,
            transfer_out: TransferMode,
        ) -> OvpResult<VideoScopes> {
            let rgba =
                self.composite_to_rgba(width, height, layers, dissolve_weight, transfer_out, true)?;
            let mut luma = vec![0u32; 128 * 64];
            let mut parade = vec![0u32; 3 * 64 * 64];
            let mut vecs = vec![0u32; 64 * 64];
            for y in 0..height {
                for x in 0..width {
                    let o = ((y * width + x) * 4) as usize;
                    let r = rgba[o] as f32 / 255.0;
                    let g = rgba[o + 1] as f32 / 255.0;
                    let b = rgba[o + 2] as f32 / 255.0;
                    let l = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
                    let cb = ((b - l) / 1.8556).clamp(-0.5, 0.5);
                    let cr = ((r - l) / 1.5748).clamp(-0.5, 0.5);
                    let wx = ((x * 128) / width.max(1)).min(127) as usize;
                    let wy = (l * 63.0 + 0.5).floor().clamp(0.0, 63.0) as usize;
                    luma[wy * 128 + wx] += 1;
                    let px = ((x * 64) / width.max(1)).min(63) as usize;
                    parade[(r * 63.0 + 0.5).floor().clamp(0.0, 63.0) as usize * 64 + px] += 1;
                    parade[4096 + (g * 63.0 + 0.5).floor().clamp(0.0, 63.0) as usize * 64 + px] +=
                        1;
                    parade[8192 + (b * 63.0 + 0.5).floor().clamp(0.0, 63.0) as usize * 64 + px] +=
                        1;
                    let vx = ((cb + 0.5) * 63.0 + 0.5).floor().clamp(0.0, 63.0) as usize;
                    let vy = ((cr + 0.5) * 63.0 + 0.5).floor().clamp(0.0, 63.0) as usize;
                    vecs[vy * 64 + vx] += 1;
                }
            }
            let norm = |src: &[u32]| -> Vec<u8> {
                let peak = (*src.iter().max().unwrap_or(&1)).max(1) as f32;
                let d = peak.ln_1p().max(1e-5);
                src.iter()
                    .map(|&v| {
                        if v == 0 {
                            0
                        } else {
                            (((v as f32).ln_1p() / d) * 255.0).clamp(18.0, 255.0) as u8
                        }
                    })
                    .collect()
            };
            Ok(VideoScopes {
                wave_width: 128,
                wave_height: 64,
                parade_width: 64,
                parade_height: 64,
                vector_size: 64,
                luma_wave: norm(&luma),
                rgb_parade: norm(&parade),
                vectorscope: norm(&vecs),
            })
        }
    }
}

#[cfg(all(not(target_os = "macos"), not(feature = "wgpu-gpu")))]
pub use cpu_fallback::MetalCompositor;

#[cfg(all(feature = "wgpu-gpu", any(not(target_os = "macos"), test)))]
mod portable;
#[cfg(all(feature = "wgpu-gpu", not(target_os = "macos")))]
pub use portable::MetalCompositor;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn kit_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../OVP-Developer-Kit-v4")
    }

    #[test]
    fn minification_and_delivery_dither_preserve_average() {
        let mut fallback = cpu_fallback::MetalCompositor::new().unwrap();
        let pixels: Vec<_> = (0..256)
            .flat_map(|i| {
                if i % 2 == 0 {
                    [0, 0, 0, 255]
                } else {
                    [255, 255, 255, 255]
                }
            })
            .collect();
        let layer = MetalLayer::from_rgba(16, 16, &pixels, TransferMode::Linear);
        let frame = fallback
            .composite_to_rgba(4, 4, &[layer.clone()], None, TransferMode::Srgb, true)
            .unwrap();
        let check = |bytes: &[u8]| {
            let codes: Vec<_> = bytes.chunks_exact(4).map(|p| p[0]).collect();
            assert!(codes.contains(&187) && codes.contains(&188));
            assert!(codes.iter().all(|&v| v == 187 || v == 188));
        };
        check(&frame);
        let mut gpu = MetalCompositor::new().unwrap();
        check(
            &gpu.composite_to_rgba(4, 4, &[layer], None, TransferMode::Srgb, true)
                .unwrap(),
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn repeated_effects_upload_once_and_preserve_alpha() {
        let mut gpu = MetalCompositor::new().unwrap();
        let pixels = [64, 64, 64, 128].repeat(64);
        let mut layer = MetalLayer::from_rgba(8, 8, &pixels, TransferMode::Linear);
        layer.exposure_stops = 1.0;
        for _ in 0..3 {
            let mut pass = MetalLayer::from_rgba(0, 0, &[], TransferMode::Linear);
            pass.rgba_pixels = None;
            pass.exposure_stops = -1.0;
            layer.passes.push(pass);
        }
        let frame = gpu
            .composite_to_rgba(8, 8, &[layer], None, TransferMode::Linear, false)
            .unwrap();
        assert_eq!(&frame[..4], &[16, 16, 16, 128]);
        assert_eq!(gpu.stats().cpu_upload_frames, 1);
        assert_eq!(gpu.stats().frames_rendered, 1);
    }

    #[test]
    fn wide_readback_retains_sub_byte_precision() {
        let mut gpu = MetalCompositor::new().unwrap();
        let pixels = [128u8, 128, 128, 255].repeat(16 * 16);
        let mut layer = MetalLayer::from_rgba(16, 16, &pixels, TransferMode::Linear);
        layer.opacity = 0.731;
        let wide = gpu
            .composite_encoded(16, 16, &[layer], None, TransferMode::Linear, true, true)
            .unwrap();
        assert_eq!(wide.len(), 16 * 16 * 8);
        let code = u16::from_le_bytes([wide[0], wide[1]]);
        assert_ne!(code % 257, 0);
        assert!((code as i32 - (128.0_f32 * 257.0 * 0.731).round() as i32).abs() < 32);
    }

    #[test]
    fn gpu_transfer_shaders_match_v4_transfer_vectors_with_zero_error() {
        let mut gpu = MetalCompositor::new().unwrap();
        let stats = gpu.stats();
        assert!(!stats.device_name.is_empty());

        let samples = [0.0f32, 0.01, 0.05, 0.18, 0.5, 1.0];
        let got = gpu.transfer_probe(&samples).unwrap();
        let expected = vec![
            (0, 0, 0),
            (25, 11, 37),
            (63, 48, 73),
            (118, 104, 125),
            (188, 180, 191),
            (255, 255, 255),
        ];
        assert_eq!(
            got, expected,
            "Metal shader transfer math must match V4 oracle exactly"
        );
    }

    #[test]
    fn gpu_two_layer_linear_exposure_dissolve_passes_all_18432_golden_pixels() {
        let golden: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(kit_root().join("golden/results.json")).unwrap(),
        )
        .unwrap();
        let w = 128u32;
        let h = 32u32;
        let input_a: Vec<[u8; 4]> = golden["inputA"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let a = p.as_array().unwrap();
                [
                    a[0].as_u64().unwrap() as u8,
                    a[1].as_u64().unwrap() as u8,
                    a[2].as_u64().unwrap() as u8,
                    a[3].as_u64().unwrap() as u8,
                ]
            })
            .collect();
        let input_b: Vec<[u8; 4]> = golden["inputB"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let a = p.as_array().unwrap();
                [
                    a[0].as_u64().unwrap() as u8,
                    a[1].as_u64().unwrap() as u8,
                    a[2].as_u64().unwrap() as u8,
                    a[3].as_u64().unwrap() as u8,
                ]
            })
            .collect();

        let make_card = |stripes: &[[u8; 4]]| -> Vec<u8> {
            let mut buf = Vec::with_capacity((w * h * 4) as usize);
            for _y in 0..h {
                for stripe in stripes {
                    for _x in 0..32 {
                        buf.extend_from_slice(stripe);
                    }
                }
            }
            buf
        };
        let buf_a = make_card(&input_a);
        let buf_b = make_card(&input_b);

        let mut gpu = MetalCompositor::new().unwrap();
        let expected_frames = golden["expectedRGBA"].as_array().unwrap();
        let mut max_err = [0u8; 4];
        let mut bad_pixels = 0usize;

        for frame_idx in 0..8usize {
            let weight = (frame_idx as f32 + 0.5) / 8.0;
            let mut layer_a = MetalLayer::from_rgba(w, h, &buf_a, TransferMode::Srgb);
            layer_a.exposure_stops = 1.0;
            let layer_b = MetalLayer::from_rgba(w, h, &buf_b, TransferMode::Srgb);

            let out = gpu
                .composite_to_rgba(
                    w,
                    h,
                    &[layer_a, layer_b],
                    Some(weight),
                    TransferMode::Srgb,
                    false,
                )
                .unwrap();

            let exp_patches = expected_frames[frame_idx].as_array().unwrap();
            for y in 4..28u32 {
                for x in 0..w {
                    if !(4..28).contains(&(x % 32)) {
                        continue;
                    }
                    let patch = (x / 32) as usize;
                    let off = ((y * w + x) * 4) as usize;
                    let got = &out[off..off + 4];
                    let want = exp_patches[patch].as_array().unwrap();
                    let mut pmax = 0u8;
                    for c in 0..4 {
                        let d = got[c].abs_diff(want[c].as_u64().unwrap() as u8);
                        if d > max_err[c] {
                            max_err[c] = d;
                        }
                        if d > pmax {
                            pmax = d;
                        }
                    }
                    if pmax > 1 {
                        bad_pixels += 1;
                    }
                }
            }
        }
        assert_eq!(
            bad_pixels, 0,
            "Metal GPU dissolve had {bad_pixels} bad pixels (max_err={max_err:?})"
        );
        assert!(
            max_err.iter().all(|&e| e <= 1),
            "max channel error exceeded 1: {max_err:?}"
        );
    }

    #[test]
    fn identity_lut_preserves_interior_values_on_every_backend() {
        let px = [64, 127, 191, 255].repeat(16 * 16);
        for size in [2, 33] {
            let mut lut = CubeLut3D {
                size,
                title: "Identity".into(),
                rgba32f: Vec::new(),
            };
            for b in 0..size {
                for g in 0..size {
                    for r in 0..size {
                        let scale = (size - 1) as f32;
                        lut.rgba32f.extend([
                            r as f32 / scale,
                            g as f32 / scale,
                            b as f32 / scale,
                            1.0,
                        ]);
                    }
                }
            }
            let mut layer = MetalLayer::from_rgba(16, 16, &px, TransferMode::Rec709Scene);
            layer.lut_3d = Some(&lut);
            layer.lut_intensity = 1.0;
            let check = |output: Vec<u8>| {
                assert_eq!(output.len(), px.len());
                assert!(
                    output.iter().zip(&px).all(|(a, b)| a.abs_diff(*b) <= 1),
                    "{size}: {:?}",
                    &output[..4]
                );
            };
            let layers = &[layer];
            check(
                cpu_fallback::MetalCompositor::new()
                    .unwrap()
                    .composite_to_rgba(16, 16, layers, None, TransferMode::Rec709Scene, true)
                    .unwrap(),
            );
            #[cfg(target_os = "macos")]
            check(
                MetalCompositor::new()
                    .unwrap()
                    .composite_to_rgba(16, 16, layers, None, TransferMode::Rec709Scene, true)
                    .unwrap(),
            );
            #[cfg(feature = "wgpu-gpu")]
            check(
                wgpu_backend::WgpuCompositor::new()
                    .unwrap()
                    .composite_to_rgba(16, 16, layers, None, TransferMode::Rec709Scene, true)
                    .unwrap(),
            );
        }
    }

    #[test]
    fn gpu_color_grade_cube_lut_and_video_scopes_work_end_to_end() {
        let mut gpu = MetalCompositor::new().unwrap();
        // Create 64x32 test gradient image
        let (w, h) = (64u32, 32u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let o = ((y * w + x) * 4) as usize;
                px[o] = ((x * 255) / (w - 1)) as u8;
                px[o + 1] = 128;
                px[o + 2] = 64;
                px[o + 3] = 255;
            }
        }

        // 1. Test 3-way color grade saturation = 0 turns pixels monochrome (R == G == B)
        let mut layer = MetalLayer::from_rgba(w, h, &px, TransferMode::Srgb);
        layer.grade.saturation = 0.0;
        let mono = gpu
            .composite_to_rgba(w, h, &[layer], None, TransferMode::Srgb, true)
            .unwrap();
        let mid = ((16 * w + 48) * 4) as usize;
        assert!(
            mono[mid].abs_diff(mono[mid + 1]) <= 1 && mono[mid + 1].abs_diff(mono[mid + 2]) <= 1
        );

        // 2. Test .cube 3D LUT parser & GPU lookup (2x2x2 invert-red LUT)
        let cube_text = "\
TITLE \"Test Swap\"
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
        let lut = CubeLut3D::parse_cube_str(cube_text).unwrap();
        assert_eq!(lut.size, 2);
        assert_eq!(lut.title, "Test Swap");

        let red_px = vec![255, 0, 0, 255].repeat((w * h) as usize);
        let mut lut_layer = MetalLayer::from_rgba(w, h, &red_px, TransferMode::Srgb);
        lut_layer.lut_3d = Some(&lut);
        lut_layer.lut_intensity = 1.0;
        let swapped = gpu
            .composite_to_rgba(w, h, &[lut_layer], None, TransferMode::Srgb, true)
            .unwrap();
        // Pure red (1,0,0) in LUT maps to pure blue (0,0,1)!
        assert!(
            swapped[2] > 240 && swapped[0] < 15,
            "expected red->blue 3D LUT swap, got {:?}",
            &swapped[0..4]
        );

        // 3. Test real-time Metal GPU video scopes
        let scope_layer = MetalLayer::from_rgba(w, h, &px, TransferMode::Srgb);
        let scopes = gpu
            .compute_scopes(w, h, &[scope_layer], None, TransferMode::Rec709Scene)
            .unwrap();
        assert_eq!(scopes.luma_wave.len(), 128 * 64);
        assert_eq!(scopes.rgb_parade.len(), 3 * 64 * 64);
        assert_eq!(scopes.vectorscope.len(), 64 * 64);
        assert!(
            scopes.luma_wave.iter().any(|&v| v > 100),
            "waveform should have active energy"
        );
        assert!(
            scopes.rgb_parade.iter().any(|&v| v > 100),
            "parade should have active energy"
        );
        assert!(
            scopes.vectorscope.iter().any(|&v| v > 100),
            "vectorscope should have active energy"
        );
    }

    #[cfg(feature = "wgpu-gpu")]
    #[test]
    fn wgpu_portable_backend_matches_metal_transfer_and_dissolve_oracles() {
        let mut gpu = wgpu_backend::WgpuCompositor::new().unwrap();
        let samples = [0.0f32, 0.01, 0.05, 0.18, 0.5, 1.0];
        let got = gpu.transfer_probe(&samples).unwrap();
        let expected = vec![
            (0, 0, 0),
            (25, 11, 37),
            (63, 48, 73),
            (118, 104, 125),
            (188, 180, 191),
            (255, 255, 255),
        ];
        assert_eq!(
            got, expected,
            "wgpu WGSL transfer math must match V4 oracle 1:1"
        );

        let a = vec![128u8, 64, 32, 255].repeat(16 * 16);
        let b = vec![32u8, 128, 200, 255].repeat(16 * 16);
        let mut la = MetalLayer::from_rgba(16, 16, &a, TransferMode::Srgb);
        la.exposure_stops = 1.0;
        let lb = MetalLayer::from_rgba(16, 16, &b, TransferMode::Srgb);
        let out = gpu
            .composite_to_rgba(16, 16, &[la, lb], Some(0.5), TransferMode::Srgb, false)
            .unwrap();
        assert_eq!(out.len(), 16 * 16 * 4);
        assert!(out[0] > 100 && out[2] > 100);
    }

    #[test]
    fn picture_alpha_crop_transform_and_hdr_pq_hlg_release_gate() {
        let mut gpu = MetalCompositor::new().unwrap();
        let (w, h) = (32u32, 32u32);
        let n = (w * h) as usize;

        // 1. HDR10 PQ ST 2084: linear 1.0 (100 nits reference white) -> ~0.5081 (~130/255)
        let white = vec![255u8, 255, 255, 255].repeat(n);
        let pq_layer = MetalLayer::from_rgba(w, h, &white, TransferMode::Srgb);
        let pq_out = gpu
            .composite_to_rgba(w, h, &[pq_layer], None, TransferMode::Pq2084, true)
            .unwrap();
        assert!(
            (126..=134).contains(&pq_out[0]),
            "PQ ST 2084 100-nit reference white expected ~130, got {}",
            pq_out[0]
        );

        // 2. HDR HLG ARIB STD-B67: sRGB 188/255 (~0.5029 linear) -> 0.17883277*ln(12*L - 0.28466892) + 0.55991073 ≈ 0.8727 (~223/255)
        let mid_srgb = vec![188u8, 188, 188, 255].repeat(n);
        let hlg_layer = MetalLayer::from_rgba(w, h, &mid_srgb, TransferMode::Srgb);
        let hlg_out = gpu
            .composite_to_rgba(w, h, &[hlg_layer], None, TransferMode::Hlg, true)
            .unwrap();
        assert!(
            (221..=225).contains(&hlg_out[0]),
            "HLG ARIB STD-B67 at linear ~0.503 expected ~223, got {}",
            hlg_out[0]
        );

        // 3. Linear premultiplied Source-Over alpha: 50% opaque red over opaque blue
        let blue_bg = vec![0u8, 0, 255, 255].repeat(n);
        let red_fg = vec![255u8, 0, 0, 128].repeat(n);
        let bg_l = MetalLayer::from_rgba(w, h, &blue_bg, TransferMode::Srgb);
        let fg_l = MetalLayer::from_rgba(w, h, &red_fg, TransferMode::Srgb);
        let over = gpu
            .composite_to_rgba(w, h, &[bg_l, fg_l], None, TransferMode::Srgb, true)
            .unwrap();
        // In linear light 0.5 -> sRGB ~188 for both R and B!
        assert!(
            over[0] > 180 && over[0] < 196 && over[2] > 180 && over[2] < 196 && over[1] == 0,
            "expected linear 50/50 red-over-blue (~188,0,188), got {:?}",
            &over[0..4]
        );

        // 4. core.crop + core.transform (crop left half -> x=2 black, x=28 white; scale=0.5 centers into middle)
        let mut cropped = MetalLayer::from_rgba(w, h, &white, TransferMode::Srgb);
        cropped.crop_left = 0.5;
        let crop_out = gpu
            .composite_to_rgba(w, h, &[cropped], None, TransferMode::Srgb, true)
            .unwrap();
        let left_px = ((16 * w + 4) * 4) as usize;
        let right_px = ((16 * w + 24) * 4) as usize;
        assert_eq!(crop_out[left_px], 0, "cropped left half must be black");
        assert_eq!(
            crop_out[right_px], 255,
            "uncropped right half must be white"
        );

        let mut scaled = MetalLayer::from_rgba(w, h, &white, TransferMode::Srgb);
        scaled.scale = 0.5;
        scaled.rotation_deg = 45.0;
        let tf_out = gpu
            .composite_to_rgba(w, h, &[scaled], None, TransferMode::Srgb, true)
            .unwrap();
        let corner = 0usize;
        let center = ((16 * w + 16) * 4) as usize;
        assert_eq!(
            tf_out[corner], 0,
            "scaled/rotated corner should be transparent/black"
        );
        assert_eq!(
            tf_out[center], 255,
            "scaled/rotated center should remain white"
        );
    }
}
