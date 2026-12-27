use super::Pass;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use wgpu::{BufferUsages as Use, *};

pub(super) struct Kernel {
    device: Device,
    queue: Queue,
    pipeline: ComputePipeline,
    failed: Arc<AtomicBool>,
    pool: Option<Buffers>,
}
struct Buffers {
    size: u64,
    input: Buffer,
    aux: Buffer,
    output: Buffer,
    config: Buffer,
    read: Buffer,
    group: BindGroup,
}
impl Kernel {
    pub async fn new(allow_software: bool) -> Option<Self> {
        let instance = Instance::new(&InstanceDescriptor {
            backends: Backends::PRIMARY,
            ..Default::default()
        });
        let adapter = instance
            .request_adapter(&RequestAdapterOptions {
                power_preference: PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await?;
        if adapter.get_info().device_type == DeviceType::Cpu && !allow_software {
            return None;
        }
        let (device, queue) = adapter
            .request_device(&DeviceDescriptor::default(), None)
            .await
            .ok()?;
        let failed = Arc::new(AtomicBool::new(false));
        let err = failed.clone();
        device.on_uncaptured_error(Box::new(move |e| {
            eprintln!("Motion GPU error: {e}");
            err.store(true, Ordering::Release)
        }));
        let lost = failed.clone();
        device.set_device_lost_callback(move |_, _| lost.store(true, Ordering::Release));
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("OVP motion"),
            source: ShaderSource::Wgsl(include_str!("../../native/motion.wgsl").into()),
        });
        if failed.load(Ordering::Acquire) {
            return None;
        }
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("OVP motion"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if failed.load(Ordering::Acquire) {
            return None;
        }
        Some(Self {
            device,
            queue,
            pipeline,
            failed,
            pool: None,
        })
    }

    pub fn supports(&self, len: usize) -> bool {
        len <= self.device.limits().max_storage_buffer_binding_size as usize
    }

    fn allocate(&self, size: u64) -> Option<Buffers> {
        let buffer = |label, size, usage| {
            self.device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let input = buffer("Motion source", size, Use::STORAGE | Use::COPY_DST);
        let aux = buffer("Motion map", size, Use::STORAGE | Use::COPY_DST);
        let output = buffer("Motion result", size, Use::STORAGE | Use::COPY_SRC);
        let read = buffer("Motion readback", size, Use::COPY_DST | Use::MAP_READ);
        let config = buffer("Motion settings", 660, Use::STORAGE | Use::COPY_DST);
        if self.failed.load(Ordering::Acquire) {
            return None;
        }
        let entries: Vec<_> = [&input, &aux, &output, &config]
            .into_iter()
            .enumerate()
            .map(|(i, buffer)| BindGroupEntry {
                binding: i as u32,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        let group = self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("Motion frame"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Some(Buffers {
            input,
            aux,
            output,
            read,
            config,
            group,
            size,
        })
    }

    pub fn run(
        &mut self,
        w: u32,
        h: u32,
        input: &[u8],
        aux: Option<&[u8]>,
        fx: &Pass,
    ) -> Option<Vec<u8>> {
        if self.failed.load(Ordering::Acquire) {
            return None;
        }
        let size = input.len() as u64;
        if !self.pool.as_ref().is_some_and(|b| b.size == size) {
            self.pool = None;
            self.pool = self.allocate(size);
        }
        let b = self.pool.as_ref()?;
        if self.failed.load(Ordering::Acquire) {
            return None;
        }
        let mut config = [0u32; 164];
        config[0..4].copy_from_slice(&[w, h, fx.kind as u32, fx.code.len() as u32]);
        config[4..36].copy_from_slice(bytemuck::cast_slice(&fx.controls));
        config[36..36 + fx.code.len() * 2].copy_from_slice(bytemuck::cast_slice(&fx.code));
        self.queue
            .write_buffer(&b.config, 0, bytemuck::cast_slice(&config));
        self.queue.write_buffer(&b.input, 0, input);
        if let Some(a) = aux {
            self.queue.write_buffer(&b.aux, 0, a)
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &b.group, &[]);
            pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        }
        enc.copy_buffer_to_buffer(&b.output, 0, &b.read, 0, size);
        if self.failed.load(Ordering::Acquire) {
            return None;
        }
        self.queue.submit([enc.finish()]);
        let slice = b.read.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(Maintain::Wait);
        rx.recv().ok()?.ok()?;
        let result = slice.get_mapped_range().to_vec();
        b.read.unmap();
        (!self.failed.load(Ordering::Acquire)).then_some(result)
    }
}
