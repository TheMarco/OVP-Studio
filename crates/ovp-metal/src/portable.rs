//! Automatic renderer selection for the portable editors. Unsupported frame
//! sizes use CPU for that frame. A broken device is retired for this renderer.
use super::{cpu_fallback, wgpu_backend::WgpuCompositor, *};

pub struct MetalCompositor {
    gpu: Option<WgpuCompositor>,
    cpu: cpu_fallback::MetalCompositor,
    last_frame_cpu: bool,
    retired_frames: u64,
    retired_uploads: u64,
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
impl MetalCompositor {
    pub fn new() -> OvpResult<Self> {
        let preference = std::env::var("OVP_COMPOSITOR").unwrap_or_default();
        let gpu = match preference.as_str() {
            "cpu" => None,
            // Explicit opt-in allows software Vulkan for validation on headless hosts.
            "wgpu" => Some(WgpuCompositor::new()?),
            _ => WgpuCompositor::hardware().ok(),
        };
        Ok(Self {
            gpu,
            cpu: cpu_fallback::MetalCompositor::new()?,
            last_frame_cpu: false,
            retired_frames: 0,
            retired_uploads: 0,
        })
    }

    pub fn stats(&self) -> MetalStats {
        let cpu = self.cpu.stats();
        let mut stats = match &self.gpu {
            Some(gpu) => gpu.stats(),
            None => MetalStats {
                cpu_upload_frames: 0,
                frames_rendered: 0,
                ..cpu.clone()
            },
        };
        if self.last_frame_cpu {
            stats.device_name = cpu.device_name;
            stats.last_gpu_ms = 0.0;
        }
        stats.frames_rendered += cpu.frames_rendered + self.retired_frames;
        stats.cpu_upload_frames += self.retired_uploads;
        stats
    }

    fn retire(&mut self) {
        if let Some(gpu) = self.gpu.take() {
            let stats = gpu.stats();
            self.retired_frames += stats.frames_rendered;
            self.retired_uploads += stats.cpu_upload_frames;
        }
    }

    pub fn composite_encoded(
        &mut self,
        width: u32,
        height: u32,
        layers: &[MetalLayer<'_>],
        dissolve: Option<f32>,
        transfer: TransferMode,
        opaque: bool,
        wide: bool,
    ) -> OvpResult<Vec<u8>> {
        if let Some(gpu) = self
            .gpu
            .as_mut()
            .filter(|gpu| gpu.supports(width, height, layers, wide))
        {
            match gpu.composite_encoded(width, height, layers, dissolve, transfer, opaque, wide) {
                Ok(frame) => {
                    self.last_frame_cpu = false;
                    return Ok(frame);
                }
                Err(e) if e.code == ErrorCode::WorkerCrash => {
                    eprintln!("OVP switched to software compositing after a GPU error: {e}");
                    self.retire();
                }
                Err(e) => return Err(e),
            }
        }
        let frame = self
            .cpu
            .composite_encoded(width, height, layers, dissolve, transfer, opaque, wide)?;
        self.last_frame_cpu = true;
        Ok(frame)
    }

    pub fn composite_to_rgba(
        &mut self,
        width: u32,
        height: u32,
        layers: &[MetalLayer<'_>],
        dissolve: Option<f32>,
        transfer: TransferMode,
        opaque: bool,
    ) -> OvpResult<Vec<u8>> {
        self.composite_encoded(width, height, layers, dissolve, transfer, opaque, false)
    }

    pub fn transfer_probe(&mut self, samples: &[f32]) -> OvpResult<Vec<(u32, u32, u32)>> {
        if let Some(gpu) = &mut self.gpu {
            if let Ok(values) = gpu.transfer_probe(samples) {
                return Ok(values);
            }
            self.retire();
        }
        self.cpu.transfer_probe(samples)
    }

    pub fn compute_scopes(
        &mut self,
        width: u32,
        height: u32,
        layers: &[MetalLayer<'_>],
        dissolve: Option<f32>,
        transfer: TransferMode,
    ) -> OvpResult<VideoScopes> {
        self.cpu
            .compute_scopes(width, height, layers, dissolve, transfer)
    }

    // Compatibility with the shared renderer. The native portable monitor
    // presents the composited RGBA image and never supplies a CAMetalLayer.
    pub unsafe fn present_to_layer(
        &mut self,
        width: u32,
        height: u32,
        layers: &[MetalLayer<'_>],
        dissolve: Option<f32>,
        transfer: TransferMode,
        layer: *mut c_void,
    ) -> OvpResult<()> {
        unsafe {
            self.cpu
                .present_to_layer(width, height, layers, dissolve, transfer, layer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wgpu_layer_stack_matches_reference_and_recovers_from_device_loss() {
        let mut cpu = cpu_fallback::MetalCompositor::new().unwrap();
        let mut portable = MetalCompositor {
            gpu: Some(WgpuCompositor::new().unwrap()),
            cpu: cpu_fallback::MetalCompositor::new().unwrap(),
            last_frame_cpu: false,
            retired_frames: 0,
            retired_uploads: 0,
        };
        let pixels: Vec<u8> = (0..(30 * 18))
            .flat_map(|i| [(i % 255) as u8, 91, 202, if i % 3 == 0 { 0 } else { 255 }])
            .collect();
        let wide: Vec<u8> = [14023u16, 32117, 46412, 52314]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
            .repeat(15 * 9);
        let cube = CubeLut3D::parse_cube_str(
            "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n",
        )
        .unwrap();
        let mut a = MetalLayer::from_rgba(30, 18, &pixels, TransferMode::Srgb);
        a.grade.saturation = 0.8;
        a.crop_left = 0.1;
        a.exposure_stops = 0.35;
        a.lut_3d = Some(&cube);
        a.lut_intensity = 0.75;
        let mut b = MetalLayer::from_rgba(15, 9, &wide, TransferMode::Rec709Scene);
        b.opacity = 0.42;
        b.tx = 0.1;
        b.rotation_deg = 13.0;
        let layers = [a, b];
        for (dissolve, opaque, deep) in [
            (None, true, false),
            (Some(0.45), false, false),
            (None, true, true),
            (None, true, true),
        ] {
            let actual = portable
                .composite_encoded(15, 9, &layers, dissolve, TransferMode::Srgb, opaque, deep)
                .unwrap();
            let expected = cpu
                .composite_encoded(15, 9, &layers, dissolve, TransferMode::Srgb, opaque, deep)
                .unwrap();
            assert_eq!(actual.len(), expected.len());
            // RGBA16F working pixels round once per pass. Compare in output codes.
            let peak = if deep {
                let words = |v: &[u8]| {
                    v.chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect::<Vec<_>>()
                };
                words(&actual)
                    .into_iter()
                    .zip(words(&expected))
                    .map(|(a, b)| a.abs_diff(b))
                    .max()
                    .unwrap()
            } else {
                actual
                    .iter()
                    .zip(&expected)
                    .map(|(a, b)| a.abs_diff(*b) as u16)
                    .max()
                    .unwrap()
            };
            assert!(
                peak <= if deep { 96 } else { 1 },
                "GPU output diverged by {peak}"
            );
        }
        assert_eq!(portable.stats().pooled_textures, 3);
        assert_eq!(portable.stats().cpu_upload_frames, 8);
        // A raster wider than the texture limit falls back for one frame.
        let adapter = portable.stats().device_name;
        let line = vec![255; 65536 * 4];
        let raster = MetalLayer::from_rgba(65536, 1, &line, TransferMode::Srgb);
        portable
            .composite_to_rgba(65536, 1, &[raster], None, TransferMode::Srgb, true)
            .unwrap();
        assert_eq!(portable.stats().device_name, cpu.stats().device_name);
        assert_eq!(portable.stats().last_gpu_ms, 0.0);
        portable
            .composite_to_rgba(15, 9, &layers, None, TransferMode::Srgb, true)
            .unwrap();
        assert_eq!(portable.stats().device_name, adapter);
        assert_eq!(portable.stats().cpu_upload_frames, 10);
        portable.gpu.as_mut().unwrap().disable_for_test();
        let retry = portable
            .composite_to_rgba(15, 9, &layers, None, TransferMode::Srgb, true)
            .unwrap();
        assert_eq!(
            retry,
            cpu.composite_to_rgba(15, 9, &layers, None, TransferMode::Srgb, true)
                .unwrap()
        );
        assert!(portable.gpu.is_none());
        assert_eq!(portable.stats().frames_rendered, 7);
    }
}
