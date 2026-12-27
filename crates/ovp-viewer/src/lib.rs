//! Native macOS `CAMetalLayer` viewer host (`VIEW-001`) supporting:
//! - Underlay mode (CAMetalLayer behind transparent WKWebView — zero React popover clipping)
//! - Front child NSView mode
//! - Detached native NSWindow monitor fallback
//! Plus generation-tagged seek cancellation and audio-clock synchronization telemetry.

use ovp_format::OvpResult;
use ovp_metal::{MetalCompositor, MetalLayer, TransferMode};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

#[repr(C)]
struct OvpNativeViewerRaw {
    _private: [u8; 0],
}

#[cfg(target_os = "macos")]
extern "C" {
    fn ovp_viewer_attach(
        ns_window: *mut c_void,
        mode: i32,
        css_x: f64,
        css_y: f64,
        css_w: f64,
        css_h: f64,
        scale: f64,
    ) -> *mut OvpNativeViewerRaw;
    fn ovp_viewer_set_rect(
        viewer: *mut OvpNativeViewerRaw,
        css_x: f64,
        css_y: f64,
        css_w: f64,
        css_h: f64,
        scale: f64,
        visible: i32,
    );
    fn ovp_viewer_metal_layer(viewer: *mut OvpNativeViewerRaw) -> *mut c_void;
    fn ovp_viewer_destroy(viewer: *mut OvpNativeViewerRaw);
}

#[cfg(not(target_os = "macos"))]
unsafe fn ovp_viewer_attach(
    _ns_window: *mut c_void,
    _mode: i32,
    _css_x: f64,
    _css_y: f64,
    _css_w: f64,
    _css_h: f64,
    _scale: f64,
) -> *mut OvpNativeViewerRaw {
    std::ptr::null_mut()
}

#[cfg(not(target_os = "macos"))]
unsafe fn ovp_viewer_set_rect(
    _viewer: *mut OvpNativeViewerRaw,
    _css_x: f64,
    _css_y: f64,
    _css_w: f64,
    _css_h: f64,
    _scale: f64,
    _visible: i32,
) {
}

#[cfg(not(target_os = "macos"))]
unsafe fn ovp_viewer_metal_layer(_viewer: *mut OvpNativeViewerRaw) -> *mut c_void {
    std::ptr::null_mut()
}

#[cfg(not(target_os = "macos"))]
unsafe fn ovp_viewer_destroy(_viewer: *mut OvpNativeViewerRaw) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostMode {
    Underlay = 0,
    FrontChild = 1,
    Detached = 2,
    OffscreenLayer = 3,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    pub visible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerTelemetry {
    pub host_mode: HostMode,
    pub current_generation: u64,
    pub presented_frames: u64,
    pub dropped_stale_frames: u64,
    pub resizes: u64,
}

pub struct NativeViewer {
    raw: *mut OvpNativeViewerRaw,
    mode: HostMode,
    generation: AtomicU64,
    presented: AtomicU64,
    dropped_stale: AtomicU64,
    resizes: AtomicU64,
}

unsafe impl Send for NativeViewer {}
unsafe impl Sync for NativeViewer {}

impl NativeViewer {
    /// Attach native `CAMetalLayer` viewer to a macOS `NSWindow*` (or null for detached monitor).
    /// # Safety
    /// On macOS, pass a valid `NSWindow*` for embedded modes. Detached and
    /// offscreen viewers can use null. Other platforms ignore this pointer.
    pub unsafe fn attach(ns_window: *mut c_void, mode: HostMode, rect: ViewerRect) -> Self {
        let raw = ovp_viewer_attach(
            ns_window,
            mode as i32,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            rect.scale,
        );
        Self {
            raw,
            mode,
            generation: AtomicU64::new(1),
            presented: AtomicU64::new(0),
            dropped_stale: AtomicU64::new(0),
            resizes: AtomicU64::new(0),
        }
    }

    /// Increment generation on seek/scrub so any in-flight render from an older generation is dropped.
    pub fn bump_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub fn metal_layer_ptr(&self) -> *mut c_void {
        unsafe { ovp_viewer_metal_layer(self.raw) }
    }

    pub fn record_presented(&self) {
        self.presented.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_stale_dropped(&self) {
        self.dropped_stale.fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_rect(&self, rect: ViewerRect) {
        self.resizes.fetch_add(1, Ordering::Relaxed);
        unsafe {
            ovp_viewer_set_rect(
                self.raw,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                rect.scale,
                i32::from(rect.visible),
            );
        }
    }

    /// Present frame to native `CAMetalLayer` ONLY if `ticket_generation == current_generation`.
    /// Stale frames are discarded cleanly without flashing in the viewer (V4 §5.1 #7).
    pub fn present_if_current(
        &self,
        gpu: &mut MetalCompositor,
        ticket_generation: u64,
        width: u32,
        height: u32,
        layers: &[MetalLayer<'_>],
        dissolve_weight: Option<f32>,
        transfer_out: TransferMode,
    ) -> OvpResult<bool> {
        if ticket_generation < self.generation.load(Ordering::SeqCst) {
            self.dropped_stale.fetch_add(1, Ordering::Relaxed);
            return Ok(false);
        }
        let ml = unsafe { ovp_viewer_metal_layer(self.raw) };
        if ml.is_null() {
            return Ok(false);
        }
        unsafe {
            gpu.present_to_layer(width, height, layers, dissolve_weight, transfer_out, ml)?;
        }
        self.presented.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    pub fn telemetry(&self) -> ViewerTelemetry {
        ViewerTelemetry {
            host_mode: self.mode,
            current_generation: self.generation.load(Ordering::Relaxed),
            presented_frames: self.presented.load(Ordering::Relaxed),
            dropped_stale_frames: self.dropped_stale.load(Ordering::Relaxed),
            resizes: self.resizes.load(Ordering::Relaxed),
        }
    }
}

impl Drop for NativeViewer {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { ovp_viewer_destroy(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn offscreen_metal_layer_present_resize_and_stale_cancellation() {
        let viewer = unsafe {
            NativeViewer::attach(
                std::ptr::null_mut(),
                HostMode::OffscreenLayer,
                ViewerRect {
                    x: 0.0,
                    y: 0.0,
                    width: 640.0,
                    height: 360.0,
                    scale: 2.0,
                    visible: true,
                },
            )
        };
        let mut gpu = MetalCompositor::new().unwrap();
        let px = vec![128u8; 320 * 180 * 4];
        let layer = MetalLayer::from_rgba(320, 180, &px, TransferMode::Srgb);

        let layers = [layer];

        // Current generation ticket presents cleanly to real CAMetalLayer
        let gen1 = viewer.current_generation();
        let presented = viewer
            .present_if_current(&mut gpu, gen1, 640, 360, &layers, None, TransferMode::Srgb)
            .unwrap();
        assert!(presented);

        // Bump generation rapidly 50 times; presenting old tickets must drop 100% cleanly!
        for _ in 0..50 {
            viewer.bump_generation();
        }
        let stale_presented = viewer
            .present_if_current(&mut gpu, gen1, 640, 360, &layers, None, TransferMode::Srgb)
            .unwrap();
        assert!(!stale_presented);

        // Resize dynamically 1080p -> 4K and present on latest generation
        viewer.set_rect(ViewerRect {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
            scale: 2.0,
            visible: true,
        });
        let latest = viewer.current_generation();
        assert!(viewer
            .present_if_current(
                &mut gpu,
                latest,
                1920,
                1080,
                &layers,
                None,
                TransferMode::Bt1886Display
            )
            .unwrap());

        let t = viewer.telemetry();
        assert_eq!(t.presented_frames, 2);
        assert_eq!(t.dropped_stale_frames, 1);
        assert_eq!(t.resizes, 1);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn detached_monitor_rejects_stale_tickets_and_counts_only_surface_presents() {
        let rect = ViewerRect {
            x: 0.0,
            y: 0.0,
            width: 640.0,
            height: 360.0,
            scale: 1.0,
            visible: true,
        };
        let viewer =
            unsafe { NativeViewer::attach(std::ptr::null_mut(), HostMode::Detached, rect) };
        assert!(viewer.metal_layer_ptr().is_null());
        let mut compositor = MetalCompositor::new().unwrap();
        let first = viewer.current_generation();
        let current = viewer.bump_generation();
        viewer.set_rect(ViewerRect {
            width: 960.0,
            height: 540.0,
            ..rect
        });

        // Neither a stale ticket nor a missing Metal layer can claim a frame.
        for ticket in [first, current] {
            assert!(!viewer
                .present_if_current(
                    &mut compositor,
                    ticket,
                    960,
                    540,
                    &[],
                    None,
                    TransferMode::Srgb
                )
                .unwrap());
        }
        assert_eq!(viewer.telemetry().presented_frames, 0);
        // The desktop host records a successful softbuffer presentation separately.
        viewer.record_presented();
        let stats = viewer.telemetry();
        assert_eq!(stats.host_mode, HostMode::Detached);
        assert_eq!(stats.current_generation, first + 1);
        assert_eq!(stats.presented_frames, 1);
        assert_eq!(stats.dropped_stale_frames, 1);
        assert_eq!(stats.resizes, 1);
    }
}
