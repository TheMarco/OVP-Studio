//! Real Cross-Platform `wgpu` Compute Compositor (Vulkan / D3D12 / Metal) executing
//! `ovp_portable.wgsl` in linear `Rgba16Float`.

use crate::{MetalLayer, MetalStats, TransferMode, PORTABLE_WGSL_SOURCE};
use bytemuck::{Pod, Zeroable};
use ovp_format::{ErrorCode, OvpError, OvpResult};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};
use wgpu::util::DeviceExt;

fn failure(reason: &str) -> OvpError {
    OvpError::new(ErrorCode::WorkerCrash, reason)
}

struct Targets {
    width: u32,
    height: u32,
    wide: bool,
    views: Vec<wgpu::TextureView>,
    output: wgpu::Buffer,
    readback: wgpu::Buffer,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WgpuLayerUniforms {
    dst_w: u32,
    dst_h: u32,
    src_w: u32,
    src_h: u32,
    transfer_in: u32,
    wide_input: u32,
    exposure_stops: f32,
    opacity: f32,
    fade_gain: f32,
    tx: f32,
    ty: f32,
    scale: f32,
    cos_rot: f32,
    sin_rot: f32,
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
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WgpuBlendUniforms {
    width: u32,
    height: u32,
    weight: f32,
    mode: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WgpuEncodeUniforms {
    width: u32,
    height: u32,
    transfer_out: u32,
    opaque_black_bg: u32,
    wide: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WgpuProbeUniforms {
    count: u32,
    _p0: u32,
    _p1: u32,
    _p2: u32,
}

pub struct WgpuCompositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_name: String,
    pipe_eval: wgpu::ComputePipeline,
    pipe_blend: wgpu::ComputePipeline,
    pipe_encode: wgpu::ComputePipeline,
    pipe_probe: wgpu::ComputePipeline,
    targets: Option<Targets>,
    uploads: Vec<wgpu::Buffer>,
    failed: Arc<AtomicBool>,
    upload_count: u64,
    elapsed_ms: f64,
    frames_rendered: u64,
}

impl WgpuCompositor {
    pub fn new() -> OvpResult<Self> {
        pollster::block_on(Self::new_async(true))
    }

    #[cfg(any(not(target_os = "macos"), test))]
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn hardware() -> OvpResult<Self> {
        pollster::block_on(Self::new_async(false))
    }

    async fn new_async(allow_software: bool) -> OvpResult<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..Default::default()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            })
            .await
            .ok_or_else(|| {
                OvpError::new(ErrorCode::WorkerCrash, "no wgpu GPU adapter available")
            })?;
        let info = adapter.get_info();
        let software = info.device_type == wgpu::DeviceType::Cpu;
        if !allow_software && software {
            return Err(failure("no hardware graphics adapter available"));
        }
        // Keep software Vulkan distinct in monitor and hardware-only probe reports.
        let prefix = if software { "CPU · " } else { "" };
        let adapter_name = format!("{prefix}{} ({:?})", info.name, info.backend);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await
            .map_err(|e| {
                OvpError::new(ErrorCode::WorkerCrash, format!("wgpu device error: {e}"))
            })?;

        let failed = Arc::new(AtomicBool::new(false));
        let lost = failed.clone();
        device.set_device_lost_callback(move |_, _| lost.store(true, Ordering::Release));
        let invalid = failed.clone();
        device.on_uncaptured_error(Box::new(move |e| {
            eprintln!("OVP graphics error: {e}");
            invalid.store(true, Ordering::Release);
        }));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ovp_portable_wgsl"),
            source: wgpu::ShaderSource::Wgsl(PORTABLE_WGSL_SOURCE.into()),
        });

        let make_pipe = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &shader,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };

        let pipe_eval = make_pipe("ovp_eval_layer_wgsl");
        let pipe_blend = make_pipe("ovp_blend_wgsl");
        let pipe_encode = make_pipe("ovp_encode_wgsl");
        let pipe_probe = make_pipe("ovp_transfer_probe_wgsl");

        if failed.load(Ordering::Acquire) {
            return Err(failure("Cannot initialize GPU pipelines"));
        }
        Ok(Self {
            device,
            queue,
            adapter_name,
            pipe_eval,
            pipe_blend,
            pipe_encode,
            pipe_probe,
            targets: None,
            uploads: vec![],
            failed,
            upload_count: 0,
            elapsed_ms: 0.0,
            frames_rendered: 0,
        })
    }

    pub fn stats(&self) -> MetalStats {
        MetalStats {
            device_name: self.adapter_name.clone(),
            frames_rendered: self.frames_rendered,
            zero_copy_cv_frames: 0,
            cpu_upload_frames: self.upload_count,
            pooled_textures: self.targets.as_ref().map_or(0, |t| t.views.len() as u32),
            last_gpu_ms: self.elapsed_ms,
        }
    }

    pub fn transfer_probe(&mut self, linear_samples: &[f32]) -> OvpResult<Vec<(u32, u32, u32)>> {
        if linear_samples.is_empty() {
            return Ok(vec![]);
        }
        let count = linear_samples.len() as u32;
        let in_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("probe_in"),
                contents: bytemuck::cast_slice(linear_samples),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let out_size = (linear_samples.len() * 3 * std::mem::size_of::<u32>()) as u64;
        let out_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe_out"),
            size: out_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let read_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe_read"),
            size: out_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uni_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("probe_uni"),
                contents: bytemuck::bytes_of(&WgpuProbeUniforms {
                    count,
                    _p0: 0,
                    _p1: 0,
                    _p2: 0,
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("probe_bg"),
            layout: &self.pipe_probe.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: in_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: out_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uni_buf.as_entire_binding(),
                },
            ],
        });
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pipe_probe);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups((count + 63) / 64, 1, 1);
        }
        enc.copy_buffer_to_buffer(&out_buf, 0, &read_buf, 0, out_size);
        self.queue.submit(Some(enc.finish()));

        let slice = read_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|_| failure("GPU readback stopped"))?
            .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, format!("wgpu map: {e}")))?;
        let data = slice.get_mapped_range();
        let codes: &[u32] = bytemuck::cast_slice(&data);
        Ok(codes.chunks_exact(3).map(|c| (c[0], c[1], c[2])).collect())
    }

    fn make_rgba16f(&self, w: u32, h: u32, label: &str) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    }

    fn buffer(&self, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    fn prepare(&mut self, width: u32, height: u32, wide: bool, layers: &[MetalLayer<'_>]) {
        use wgpu::BufferUsages as Usage;
        let count = if layers.len() > 1 { 3 } else { 1 };
        if !self.targets.as_ref().is_some_and(|t| {
            t.width == width && t.height == height && t.wide == wide && t.views.len() >= count
        }) {
            self.targets = None;
            let bytes = width as u64 * height as u64 * if wide { 8 } else { 4 };
            self.targets = Some(Targets {
                width,
                height,
                wide,
                views: (0..count)
                    .map(|_| {
                        self.make_rgba16f(width, height, "ovp layer")
                            .create_view(&Default::default())
                    })
                    .collect(),
                output: self.buffer("encoded", bytes, Usage::STORAGE | Usage::COPY_SRC),
                readback: self.buffer("readback", bytes, Usage::COPY_DST | Usage::MAP_READ),
            });
        }
        // write_buffer uploads precede submission, so layers in the same command
        // buffer must not share their input storage. Retain only the first two.
        self.uploads.truncate(2);
        for (idx, layer) in layers.iter().enumerate() {
            let size = layer.rgba_pixels.unwrap().len() as u64;
            if self.uploads.get(idx).is_some_and(|b| b.size() == size) {
                continue;
            }
            let buf = self.buffer("source", size, Usage::STORAGE | Usage::COPY_DST);
            if idx == self.uploads.len() {
                self.uploads.push(buf)
            } else {
                self.uploads[idx] = buf
            }
        }
    }

    fn encode_eval(
        &self,
        enc: &mut wgpu::CommandEncoder,
        idx: usize,
        layer: &MetalLayer<'_>,
        dst_w: u32,
        dst_h: u32,
        dst_view: &wgpu::TextureView,
    ) -> OvpResult<()> {
        let pixels = layer.rgba_pixels.unwrap();
        self.queue.write_buffer(&self.uploads[idx], 0, pixels);
        let cube = layer
            .lut_3d
            .filter(|c| c.size >= 2 && layer.lut_intensity > 0.0);
        let lut = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("3D LUT"),
                contents: cube.map_or(&[0u8; 16][..], |c| bytemuck::cast_slice(&c.rgba32f)),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let rad = layer.rotation_deg.to_radians();
        let uni = WgpuLayerUniforms {
            dst_w,
            dst_h,
            src_w: layer.src_w,
            src_h: layer.src_h,
            transfer_in: layer.transfer_in as u32,
            wide_input: u32::from(pixels.len() == layer.src_w as usize * layer.src_h as usize * 8),
            exposure_stops: layer.exposure_stops,
            opacity: layer.opacity,
            fade_gain: layer.fade_gain,
            tx: layer.tx,
            ty: layer.ty,
            scale: layer.scale,
            cos_rot: rad.cos(),
            sin_rot: rad.sin(),
            crop_left: layer.crop_left,
            crop_right: layer.crop_right,
            crop_top: layer.crop_top,
            crop_bottom: layer.crop_bottom,
            lift_r: layer.grade.lift_r,
            lift_g: layer.grade.lift_g,
            lift_b: layer.grade.lift_b,
            gamma_r: layer.grade.gamma_r,
            gamma_g: layer.grade.gamma_g,
            gamma_b: layer.grade.gamma_b,
            gain_r: layer.grade.gain_r,
            gain_g: layer.grade.gain_g,
            gain_b: layer.grade.gain_b,
            temp: layer.grade.temp,
            tint: layer.grade.tint,
            saturation: layer.grade.saturation,
            contrast: layer.grade.contrast,
            lut_intensity: layer.lut_intensity,
            lut_size: cube.map_or(0, |c| c.size),
        };
        let uni_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("layer_uni"),
                contents: bytemuck::bytes_of(&uni),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("eval_bg"),
            layout: &self.pipe_eval.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uploads[idx].as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: lut.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(dst_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uni_buf.as_entire_binding(),
                },
            ],
        });
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&self.pipe_eval);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups((dst_w + 15) / 16, (dst_h + 15) / 16, 1);
        Ok(())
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

    pub(crate) fn supports(&self, w: u32, h: u32, layers: &[MetalLayer<'_>], wide: bool) -> bool {
        let limits = self.device.limits();
        let max = limits.max_storage_buffer_binding_size as u64;
        if w == 0
            || h == 0
            || w.max(h) > limits.max_texture_dimension_2d
            || w as u64 * h as u64 * if wide { 8 } else { 4 } > max
        {
            return false;
        }
        let mut bytes = 0u64;
        for l in layers {
            let Some(px) = l.rgba_pixels else {
                return false;
            };
            let n = l.src_w as u64 * l.src_h as u64;
            if n == 0
                || n > max / 4
                || px.len() as u64 > max
                || !(px.len() as u64 == n * 4 || px.len() as u64 == n * 8)
            {
                return false;
            }
            if let Some(c) = l.lut_3d {
                if c.size > 256
                    || c.rgba32f.len() != 4 * (c.size as usize).pow(3)
                    || c.rgba32f.len() as u64 * 4 > max
                {
                    return false;
                }
                bytes += c.rgba32f.len() as u64 * 4;
            }
            bytes += px.len() as u64;
            if bytes > 256 * 1024 * 1024 {
                return false;
            }
        }
        true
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
        if self.failed.load(Ordering::Acquire) {
            return Err(failure("GPU device unavailable"));
        }
        if !self.supports(width, height, layers, wide)
            || (dissolve_weight.is_some() && layers.len() != 2)
        {
            return Err(OvpError::new(
                ErrorCode::InvalidInput,
                "Unsupported GPU frame layout",
            ));
        }
        let started = Instant::now();
        if layers.is_empty() {
            let stride = if wide { 8 } else { 4 };
            let mut out = vec![0; width as usize * height as usize * stride];
            if opaque_black_bg {
                for px in out.chunks_exact_mut(stride) {
                    px[3 * stride / 4..].fill(255);
                }
            }
            self.frames_rendered += 1;
            self.elapsed_ms = 0.0;
            return Ok(out);
        }
        self.prepare(width, height, wide, layers);
        if self.failed.load(Ordering::Acquire) {
            return Err(failure("GPU allocation failed"));
        }
        let targets = self.targets.as_ref().unwrap();
        let view_a = &targets.views[0];
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.encode_eval(&mut enc, 0, &layers[0], width, height, &view_a)?;

        let mut current = 0;
        for (i, l) in layers.iter().enumerate().skip(1) {
            self.encode_eval(&mut enc, i, l, width, height, &targets.views[2])?;
            let bu = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("blend"),
                    contents: bytemuck::bytes_of(&WgpuBlendUniforms {
                        width,
                        height,
                        weight: dissolve_weight.unwrap_or(0.0),
                        mode: u32::from(dissolve_weight.is_some()),
                    }),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("blend"),
                layout: &self.pipe_blend.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&targets.views[current]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&targets.views[2]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&targets.views[1 - current]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: bu.as_entire_binding(),
                    },
                ],
            });
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pipe_blend);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            current = 1 - current;
        }
        let final_view = &targets.views[current];
        let out_buf = &targets.output;
        let read_buf = &targets.readback;
        let out_bytes = out_buf.size();
        let eu = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("enc_uni"),
                contents: bytemuck::bytes_of(&WgpuEncodeUniforms {
                    width,
                    height,
                    transfer_out: transfer_out as u32,
                    opaque_black_bg: u32::from(opaque_black_bg),
                    wide: u32::from(wide),
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let ebg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("enc_bg"),
            layout: &self.pipe_encode.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(final_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: out_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: eu.as_entire_binding(),
                },
            ],
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pipe_encode);
            pass.set_bind_group(0, &ebg, &[]);
            pass.dispatch_workgroups((width + 15) / 16, (height + 15) / 16, 1);
        }
        enc.copy_buffer_to_buffer(out_buf, 0, read_buf, 0, out_bytes);
        if self.failed.load(Ordering::Acquire) {
            return Err(failure("GPU command failed"));
        }
        self.queue.submit(Some(enc.finish()));

        let slice = read_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|_| failure("GPU readback stopped"))?
            .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, format!("wgpu readback: {e}")))?;
        let mapped = slice.get_mapped_range();
        let result = mapped.to_vec();
        drop(mapped);
        read_buf.unmap();
        self.uploads.truncate(2);
        if self.failed.load(Ordering::Acquire) {
            return Err(failure("GPU execution failed"));
        }
        self.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.upload_count += layers.len() as u64;
        self.frames_rendered += 1;
        Ok(result)
    }
}

#[cfg(test)]
impl WgpuCompositor {
    pub(super) fn disable_for_test(&self) {
        self.failed.store(true, Ordering::Release);
    }
}
