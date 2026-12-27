//! A single device shared by preview and export. All resource slots are host-owned.
use super::{compiler, invalid, Package};
use ovp_format::{ErrorCode, OvpError, OvpResult};
use std::{
    borrow::Cow,
    collections::VecDeque,
    sync::{Mutex, OnceLock},
};
use wgpu::{self as w, util::DeviceExt};

const VERTEX: &str = r#"
@vertex fn vertex(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{
  return vec4<f32>(f32((i<<1u)&2u)*2.0-1.0, f32(i&2u)*2.0-1.0,0.0,1.0);
}"#;
const FORMAT: w::TextureFormat = w::TextureFormat::Rgba8Unorm;

struct Driver {
    device: w::Device,
    queue: w::Queue,
    layout: w::BindGroupLayout,
    sampler: w::Sampler,
    vertex: w::ShaderModule,
    cache: VecDeque<(String, w::RenderPipeline)>,
}

fn unavailable(s: impl ToString) -> OvpError {
    OvpError::new(
        ErrorCode::EffectUnavailable,
        format!("Shader renderer: {}", s.to_string()),
    )
}
impl Driver {
    fn new() -> OvpResult<Self> {
        let instance = w::Instance::new(&w::InstanceDescriptor {
            backends: w::Backends::PRIMARY,
            ..Default::default()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&w::RequestAdapterOptions::default()))
                .ok_or_else(|| unavailable("no Metal, Vulkan or Direct3D adapter"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default(), None))
            .map_err(unavailable)?;
        let entries: Vec<_> = (0..6)
            .map(|binding| w::BindGroupLayoutEntry {
                binding,
                visibility: w::ShaderStages::FRAGMENT,
                count: None,
                ty: match binding {
                    0 => w::BindingType::Buffer {
                        ty: w::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    1 => w::BindingType::Sampler(w::SamplerBindingType::Filtering),
                    _ => w::BindingType::Texture {
                        sample_type: w::TextureSampleType::Float { filterable: true },
                        view_dimension: w::TextureViewDimension::D2,
                        multisampled: false,
                    },
                },
            })
            .collect();
        let layout = device.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("OVP shader inputs"),
            entries: &entries,
        });
        let sampler = device.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let vertex = device.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("OVP fullscreen triangle"),
            source: w::ShaderSource::Wgsl(VERTEX.into()),
        });
        Ok(Self {
            device,
            queue,
            layout,
            sampler,
            vertex,
            cache: VecDeque::new(),
        })
    }
    fn prepare(&mut self, p: &Package) -> OvpResult<()> {
        if let Some(index) = self.cache.iter().position(|(h, _)| h == &p.hash) {
            self.cache.swap(0, index);
            return Ok(());
        }
        let module = compiler::compile(p)?;
        let d = &self.device;
        d.push_error_scope(w::ErrorFilter::Validation);
        let shader = d.create_shader_module(w::ShaderModuleDescriptor {
            label: p.manifest["name"].as_str(),
            source: w::ShaderSource::Naga(Cow::Owned(module)),
        });
        let layout = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&self.layout],
            push_constant_ranges: &[],
        });
        let pipeline = d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("OVP shader"),
            layout: Some(&layout),
            vertex: w::VertexState {
                module: &self.vertex,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: Default::default(),
            multisample: Default::default(),
            depth_stencil: None,
            fragment: Some(w::FragmentState {
                module: &shader,
                entry_point: Some("main"),
                targets: &[Some(FORMAT.into())],
                compilation_options: Default::default(),
            }),
            multiview: None,
            cache: None,
        });
        if let Some(e) = pollster::block_on(d.pop_error_scope()) {
            return Err(invalid(e.to_string()));
        }
        if self.cache.len() >= 24 {
            self.cache.pop_back();
        }
        self.cache.push_front((p.hash.clone(), pipeline));
        Ok(())
    }
    fn draw(&mut self, p: &Package, f: &Frame<'_>, mut data: [[f32; 4]; 11]) -> OvpResult<Vec<u8>> {
        self.prepare(p)?;
        let d = &self.device;
        let (width, height) = (f.width, f.height);
        if width == 0
            || height == 0
            || width.max(height) > d.limits().max_texture_dimension_2d
            || u64::from(width) * u64::from(height) > 33_554_432
        {
            return Err(invalid("Shader frame exceeds device limits"));
        }
        let pixels = width as usize * height as usize * 4;
        let size = w::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let pitch = (4 * width).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let bytes = u64::from(pitch) * u64::from(height);
        let layout = |row| w::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(row),
            rows_per_image: Some(height),
        };
        let texture = |src: Option<&[u8]>| -> OvpResult<w::Texture> {
            let t = d.create_texture(&w::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: FORMAT,
                view_formats: &[],
                usage: w::TextureUsages::TEXTURE_BINDING
                    | if src.is_some() {
                        w::TextureUsages::COPY_DST
                    } else {
                        w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC
                    },
            });
            if let Some(buf) = src {
                if buf.len() != pixels {
                    return Err(invalid("Expected a straight RGBA8 shader input"));
                }
                self.queue
                    .write_texture(t.as_image_copy(), buf, layout(4 * width), size);
            }
            Ok(t)
        };
        let original = texture(Some(f.pixels))?;
        let aux = f.aux.map(|s| texture(Some(s))).transpose()?;
        let prior = f.previous.map(|s| texture(Some(s))).transpose()?;
        let mut targets = vec![texture(None)?];
        if p.passes() > 1 {
            targets.push(texture(None)?)
        }
        let mut encoder = d.create_command_encoder(&Default::default());
        let mut src = &original;
        for i in 0..p.passes() {
            data[2][1] = i as f32;
            data[2][2] = if i + 1 == p.passes() { f.mix } else { 1. };
            let uniform = d.create_buffer_init(&w::util::BufferInitDescriptor {
                label: None,
                usage: w::BufferUsages::UNIFORM,
                contents: bytemuck::cast_slice(&data),
            });
            let views = [
                src,
                &original,
                aux.as_ref().unwrap_or(&original),
                prior.as_ref().unwrap_or(&original),
            ]
            .map(|t| t.create_view(&Default::default()));
            let mut entries = vec![
                w::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                w::BindGroupEntry {
                    binding: 1,
                    resource: w::BindingResource::Sampler(&self.sampler),
                },
            ];
            entries.extend(views.iter().enumerate().map(|(j, view)| w::BindGroupEntry {
                binding: j as u32 + 2,
                resource: w::BindingResource::TextureView(view),
            }));
            let bind = d.create_bind_group(&w::BindGroupDescriptor {
                label: None,
                layout: &self.layout,
                entries: &entries,
            });
            src = &targets[i as usize % 2];
            let output = src.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &output,
                    resolve_target: None,
                    ops: w::Operations {
                        load: w::LoadOp::Clear(w::Color::TRANSPARENT),
                        store: w::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.cache[0].1);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let buffer = d.create_buffer(&w::BufferDescriptor {
            label: None,
            size: bytes,
            usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            src.as_image_copy(),
            w::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: layout(pitch),
            },
            size,
        );
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        buffer.slice(..).map_async(w::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = d.poll(w::Maintain::Wait);
        rx.recv().map_err(unavailable)?.map_err(unavailable)?;
        let mut out = Vec::with_capacity(pixels);
        for row in buffer
            .slice(..)
            .get_mapped_range()
            .chunks_exact(pitch as usize)
        {
            out.extend_from_slice(&row[..width as usize * 4]);
        }
        buffer.unmap();
        Ok(out)
    }
}

pub(crate) struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
    pub aux: Option<&'a [u8]>,
    pub previous: Option<&'a [u8]>,
    pub at: i64,
    pub time: f32,
    pub progress: f32,
    pub audio: [f32; 5],
    pub mix: f32,
}
pub(crate) fn draw(
    p: &Package,
    params: &std::collections::BTreeMap<String, serde_json::Value>,
    f: &Frame<'_>,
) -> OvpResult<Vec<u8>> {
    let mut data = [[0.; 4]; 11];
    data[0] = [f.width as f32, f.height as f32, f.time, f.progress];
    data[1].copy_from_slice(&f.audio[..4]);
    data[2][0] = f.audio[4];
    for (index, (k, c)) in p.controls().iter().enumerate() {
        let v = params.get(k).unwrap_or(&c["default"]);
        let slot = &mut data[index + 3];
        slot[0] = match c["type"].as_str() {
            Some("slider") => {
                ovp_domain::eval_param(&ovp_domain::parse_param_value(v)?, f.at) as f32
            }
            Some("toggle") => {
                if v == true {
                    1.
                } else {
                    0.
                }
            }
            Some("choice") => c["values"]
                .as_array()
                .unwrap()
                .iter()
                .position(|s| s == v)
                .ok_or_else(|| invalid("Invalid choice"))? as f32,
            _ => {
                let hex = v.as_str().ok_or_else(|| invalid("Invalid color"))?;
                *slot = [1.; 4];
                for (out, pair) in slot.iter_mut().zip(
                    hex.as_bytes()
                        .iter()
                        .skip(1)
                        .copied()
                        .collect::<Vec<_>>()
                        .chunks_exact(2),
                ) {
                    *out = u8::from_str_radix(std::str::from_utf8(pair).map_err(io_err)?, 16)
                        .map_err(io_err)? as f32
                        / 255.;
                }
                continue;
            }
        };
    }
    static DRIVER: OnceLock<Mutex<Option<Driver>>> = OnceLock::new();
    let mut gpu = DRIVER
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| unavailable("Restart Studio to restore the graphics device"))?;
    if gpu.is_none() {
        *gpu = Some(Driver::new()?)
    }
    gpu.as_mut().unwrap().draw(p, f, data)
}
fn io_err(e: impl ToString) -> OvpError {
    invalid(e.to_string())
}
