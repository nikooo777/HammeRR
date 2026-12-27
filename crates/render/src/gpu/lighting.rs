use std::sync::Mutex;

use wgpu::util::DeviceExt;

use super::{GpuContext, Renderer};
use crate::lighting::{Light, MAX_LIGHTS, Transport};

const WORKGROUP: u32 = 64;
type CachedLights = Option<[Light; MAX_LIGHTS]>;

pub(super) struct Indirect {
    pub nodes: wgpu::Buffer,
    pub irradiance: wgpu::Buffer,
    group: wgpu::BindGroup,
    workgroups: u32,
    lights: Mutex<CachedLights>,
}

impl Indirect {
    pub fn validate(ctx: &GpuContext, source: &Transport) -> Result<(), String> {
        let bytes = std::mem::size_of_val(source.nodes.as_slice())
            .max(std::mem::size_of_val(source.samples.as_slice())) as u64;
        let limits = ctx.device.limits();
        if bytes
            > limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size)
            || limits.max_compute_invocations_per_workgroup < WORKGROUP
            || limits.max_compute_workgroup_size_x < WORKGROUP
            || limits.max_compute_workgroups_per_dimension
                < (source.samples.len() as u32).div_ceil(WORKGROUP)
        {
            return Err("Detail lighting exceeds GPU buffer or compute limits. Reduce the working region or choose Fast.".into());
        }
        Ok(())
    }

    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        lights: &[Light; MAX_LIGHTS],
    ) -> Result<Option<std::sync::MutexGuard<'_, CachedLights>>, String> {
        let mut previous = self
            .lights
            .lock()
            .map_err(|_| "Detail lighting cache unavailable")?;
        if previous.as_ref() == Some(lights) {
            return Ok(None);
        }
        *previous = None;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Sky visibility and diffuse bounce"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(self.workgroups, 1, 1);
        Ok(Some(previous))
    }
}

impl Renderer {
    pub(super) fn upload_transport(&mut self, ctx: &GpuContext, source: &Transport) -> Indirect {
        let device = &ctx.device;
        let pipeline = self.indirect_pipeline.get_or_insert_with(|| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Sky visibility and diffuse bounce"),
                layout: None,
                module: &self.map_shader,
                entry_point: Some("sample_indirect"),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let storage = |label, contents| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let nodes = storage("Shadow hierarchy", bytemuck::cast_slice(&source.nodes));
        let samples = storage(
            "Indirect sample positions",
            bytemuck::cast_slice(&source.samples),
        );
        let irradiance = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Indirect irradiance"),
            size: (source.samples.len() * size_of::<[f32; 4]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Indirect lighting"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: nodes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: samples.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: irradiance.as_entire_binding(),
                },
            ],
        });
        Indirect {
            nodes,
            irradiance,
            group,
            workgroups: (source.samples.len() as u32).div_ceil(WORKGROUP),
            lights: Mutex::new(None),
        }
    }
}
