//! Real Cross-Platform `wgpu` Compute Compositor (Vulkan / D3D12 / Metal) executing
//! `ovp_portable.wgsl` in linear `Rgba16Float` with 1:1 math parity against Apple Metal.

use crate::{MetalLayer, MetalStats, TransferMode, PORTABLE_WGSL_SOURCE};
use bytemuck::{Pod, Zeroable};
use ovp_format::{ErrorCode, OvpError, OvpResult};
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WgpuLayerUniforms {
    dst_w: u32,
    dst_h: u32,
    src_w: u32,
    src_h: u32,
    transfer_in: u32,
    _pad0: u32,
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
    _pad1: f32,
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
    sampler_nearest: wgpu::Sampler,
    sampler_linear: wgpu::Sampler,
    frames_rendered: u64,
}

impl WgpuCompositor {
    pub fn new() -> OvpResult<Self> {
        pollster::block_on(Self::new_async())
    }

    async fn new_async() -> OvpResult<Self> {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            })
            .await
            .ok_or_else(|| OvpError::new(ErrorCode::WorkerCrash, "no wgpu GPU adapter available"))?;
        let adapter_name = format!("{} ({:?})", adapter.get_info().name, adapter.get_info().backend);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await
            .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, format!("wgpu device error: {e}")))?;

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
        let pipe_encode = make_pipe("ovp_encode_8bit_wgsl");
        let pipe_probe = make_pipe("ovp_transfer_probe_wgsl");

        let sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Ok(Self {
            device,
            queue,
            adapter_name,
            pipe_eval,
            pipe_blend,
            pipe_encode,
            pipe_probe,
            sampler_nearest,
            sampler_linear,
            frames_rendered: 0,
        })
    }

    pub fn stats(&self) -> MetalStats {
        MetalStats {
            device_name: self.adapter_name.clone(),
            frames_rendered: self.frames_rendered,
            zero_copy_cv_frames: 0,
            cpu_upload_frames: self.frames_rendered,
            pooled_textures: 3,
            last_gpu_ms: 0.0,
        }
    }

    pub fn transfer_probe(&mut self, linear_samples: &[f32]) -> OvpResult<Vec<(u32, u32, u32)>> {
        let count = linear_samples.len() as u32;
        let in_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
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
        let uni_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("probe_uni"),
            contents: bytemuck::bytes_of(&WgpuProbeUniforms { count, _p0: 0, _p1: 0, _p2: 0 }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("probe_bg"),
            layout: &self.pipe_probe.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: in_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: out_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: uni_buf.as_entire_binding() },
            ],
        });
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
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
        slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv().unwrap().map_err(|e| OvpError::new(ErrorCode::WorkerCrash, format!("wgpu map: {e}")))?;
        let data = slice.get_mapped_range();
        let codes: &[u32] = bytemuck::cast_slice(&data);
        Ok(codes.chunks_exact(3).map(|c| (c[0], c[1], c[2])).collect())
    }

    fn make_rgba16f(&self, w: u32, h: u32, label: &str) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    }

    fn encode_eval(&self, enc: &mut wgpu::CommandEncoder, layer: &MetalLayer<'_>, dst_w: u32, dst_h: u32, dst_view: &wgpu::TextureView) -> OvpResult<()> {
        let pixels = layer
            .rgba_pixels
            .ok_or_else(|| OvpError::new(ErrorCode::InvalidInput, "wgpu layer expects RGBA8 pixels"))?;
        let src_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("src_rgba8"),
            size: wgpu::Extent3d { width: layer.src_w, height: layer.src_h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &src_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(layer.src_w * 4),
                rows_per_image: Some(layer.src_h),
            },
            wgpu::Extent3d { width: layer.src_w, height: layer.src_h, depth_or_array_layers: 1 },
        );
        let rad = layer.rotation_deg.to_radians();
        let identity = dst_w == layer.src_w
            && dst_h == layer.src_h
            && (layer.scale - 1.0).abs() < 1e-6
            && rad.sin().abs() < 1e-6
            && layer.tx.abs() < 1e-6
            && layer.ty.abs() < 1e-6;
        let uni = WgpuLayerUniforms {
            dst_w,
            dst_h,
            src_w: layer.src_w,
            src_h: layer.src_h,
            transfer_in: layer.transfer_in as u32,
            _pad0: 0,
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
            _pad1: 0.0,
        };
        let uni_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("layer_uni"),
            contents: bytemuck::bytes_of(&uni),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let src_view = src_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let smp = if identity { &self.sampler_nearest } else { &self.sampler_linear };
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("eval_bg"),
            layout: &self.pipe_eval.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&src_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(smp) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(dst_view) },
                wgpu::BindGroupEntry { binding: 3, resource: uni_buf.as_entire_binding() },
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
        if layers.is_empty() {
            let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
            if opaque_black_bg {
                for px in out.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
            self.frames_rendered += 1;
            return Ok(out);
        }

        let tex_a = self.make_rgba16f(width, height, "accum_a");
        let tex_b = self.make_rgba16f(width, height, "accum_b");
        let tex_layer = self.make_rgba16f(width, height, "layer_tmp");
        let view_a = tex_a.create_view(&wgpu::TextureViewDescriptor::default());
        let view_b = tex_b.create_view(&wgpu::TextureViewDescriptor::default());
        let view_l = tex_layer.create_view(&wgpu::TextureViewDescriptor::default());

        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.encode_eval(&mut enc, &layers[0], width, height, &view_a)?;

        let final_view = if let (Some(w), true) = (dissolve_weight, layers.len() == 2) {
            self.encode_eval(&mut enc, &layers[1], width, height, &view_l)?;
            let bu = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("dissolve_u"),
                contents: bytemuck::bytes_of(&WgpuBlendUniforms { width, height, weight: w, mode: 1 }),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("dissolve_bg"),
                layout: &self.pipe_blend.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view_a) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view_l) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&view_b) },
                    wgpu::BindGroupEntry { binding: 3, resource: bu.as_entire_binding() },
                ],
            });
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pipe_blend);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups((width + 15) / 16, (height + 15) / 16, 1);
            &view_b
        } else {
            let mut cur_is_a = true;
            for l in &layers[1..] {
                self.encode_eval(&mut enc, l, width, height, &view_l)?;
                let (bg_v, dst_v) = if cur_is_a { (&view_a, &view_b) } else { (&view_b, &view_a) };
                let bu = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("over_u"),
                    contents: bytemuck::bytes_of(&WgpuBlendUniforms { width, height, weight: 0.0, mode: 0 }),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("over_bg"),
                    layout: &self.pipe_blend.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(bg_v) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view_l) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(dst_v) },
                        wgpu::BindGroupEntry { binding: 3, resource: bu.as_entire_binding() },
                    ],
                });
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
                pass.set_pipeline(&self.pipe_blend);
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups((width + 15) / 16, (height + 15) / 16, 1);
                cur_is_a = !cur_is_a;
            }
            if cur_is_a { &view_a } else { &view_b }
        };

        let out_bytes = (width as u64) * (height as u64) * 4;
        let out_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("enc_out"),
            size: out_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let read_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("enc_read"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let eu = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("enc_uni"),
            contents: bytemuck::bytes_of(&WgpuEncodeUniforms {
                width,
                height,
                transfer_out: transfer_out as u32,
                opaque_black_bg: u32::from(opaque_black_bg),
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let ebg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("enc_bg"),
            layout: &self.pipe_encode.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(final_view) },
                wgpu::BindGroupEntry { binding: 1, resource: out_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: eu.as_entire_binding() },
            ],
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&self.pipe_encode);
            pass.set_bind_group(0, &ebg, &[]);
            pass.dispatch_workgroups((width + 15) / 16, (height + 15) / 16, 1);
        }
        enc.copy_buffer_to_buffer(&out_buf, 0, &read_buf, 0, out_bytes);
        self.queue.submit(Some(enc.finish()));

        let slice = read_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv().unwrap().map_err(|e| OvpError::new(ErrorCode::WorkerCrash, format!("wgpu readback: {e}")))?;
        let mapped = slice.get_mapped_range();
        let result = mapped.to_vec();
        drop(mapped);
        self.frames_rendered += 1;
        Ok(result)
    }
}
