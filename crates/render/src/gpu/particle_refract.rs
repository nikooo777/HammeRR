use std::collections::VecDeque;

use super::{
    COLOR_FORMAT, DEPTH_FORMAT, GpuContext, IconVertex, MAX_SCRATCH_TARGETS,
    PARTICLE_FRAMEBUFFER_AXIS, particle_framebuffer_size, scene_display, scene_shader,
};

const LEGACY_CAPTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub(super) const MAX_TARGET_BYTES: u64 = MAX_SCRATCH_TARGETS as u64
    * PARTICLE_FRAMEBUFFER_AXIS as u64
    * PARTICLE_FRAMEBUFFER_AXIS as u64
    * 8;

const BLIT_SHADER: &str = r#"
@group(0) @binding(0) var scene_color: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;

struct BlitVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn vs_main(@builtin(vertex_index) vertex: u32) -> BlitVertex {
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    return BlitVertex(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

@fragment fn fs_main(in: BlitVertex) -> @location(0) vec4<f32> {
    return textureSampleLevel(scene_color, scene_sampler, in.uv, 0.0);
}
"#;

#[derive(Default)]
pub(super) struct State {
    legacy: Option<Pipelines>,
    hdr: Option<Pipelines>,
    snapshots: VecDeque<Snapshot>,
}

struct Pipelines {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    refract: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
}

struct Snapshot {
    texture: wgpu::Texture,
    raw_view: wgpu::TextureView,
    binding: wgpu::BindGroup,
}

pub(super) struct Frame<'a> {
    pipelines: &'a Pipelines,
    snapshot: &'a Snapshot,
    blit_source: Option<wgpu::BindGroup>,
}

impl State {
    pub(super) fn prepare(
        &mut self,
        ctx: &GpuContext,
        globals: &wgpu::BindGroupLayout,
        material: &wgpu::BindGroupLayout,
        target: &wgpu::Texture,
        size: (u32, u32),
    ) -> Result<(), String> {
        let format = target.format();
        let pipelines = match format {
            LEGACY_CAPTURE_FORMAT => &mut self.legacy,
            scene_display::HDR_FORMAT => &mut self.hdr,
            _ => {
                return Err("Particle refraction requires an RGBA8 or RGBA16F color target".into());
            }
        };
        let target_usage = wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT;
        if size.0 == 0
            || size.1 == 0
            || target.width() != size.0
            || target.height() != size.1
            || target.dimension() != wgpu::TextureDimension::D2
            || target.depth_or_array_layers() != 1
            || target.mip_level_count() != 1
            || target.sample_count() != 1
            || !target.usage().contains(target_usage)
        {
            return Err(
                "Particle refraction requires a readable, single-sampled color target".into(),
            );
        }
        if format == scene_display::HDR_FORMAT {
            let features = ctx.adapter.get_texture_format_features(format);
            if !features
                .allowed_usages
                .contains(target_usage | wgpu::TextureUsages::COPY_DST)
                || !features.flags.contains(
                    wgpu::TextureFormatFeatureFlags::FILTERABLE
                        | wgpu::TextureFormatFeatureFlags::BLENDABLE,
                )
            {
                return Err(
                    "GPU does not support filterable, blendable RGBA16F refraction targets".into(),
                );
            }
        }
        let (width, height) = particle_framebuffer_size(size);
        if let Some(index) = self.snapshots.iter().position(|snapshot| {
            snapshot.texture.format() == format
                && snapshot.texture.width() == width
                && snapshot.texture.height() == height
        }) {
            let snapshot = self.snapshots.remove(index).unwrap();
            self.snapshots.push_back(snapshot);
            return Ok(());
        }

        if self.snapshots.len() == MAX_SCRATCH_TARGETS {
            scene_display::drain(ctx)?;
            self.snapshots.pop_front();
        }
        let device = &ctx.device;
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let created = pipelines
            .is_none()
            .then(|| Pipelines::new(device, globals, material, format));
        let active = pipelines.as_ref().or(created.as_ref()).unwrap();
        let snapshot = active.snapshot(device, width, height, format);
        let completion = scene_display::drain(ctx);
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        if let Some(error) = validation.or(internal).or(allocation) {
            return Err(format!(
                "Particle refraction GPU preparation failed: {error}"
            ));
        }
        completion?;
        if created.is_some() {
            *pipelines = created;
        }
        self.snapshots.push_back(snapshot);
        Ok(())
    }

    pub(super) fn frame(
        &self,
        device: &wgpu::Device,
        target: &wgpu::Texture,
    ) -> Result<Frame<'_>, String> {
        let format = target.format();
        let pipelines = match format {
            LEGACY_CAPTURE_FORMAT => self.legacy.as_ref(),
            scene_display::HDR_FORMAT => self.hdr.as_ref(),
            _ => None,
        }
        .ok_or("Particle refraction pipeline is unavailable")?;
        let snapshot = self
            .snapshots
            .back()
            .filter(|snapshot| snapshot.texture.format() == format)
            .ok_or("Particle refraction snapshot is unavailable")?;
        let blit_source = (snapshot.texture.size() != target.size()).then(|| {
            let view = target.create_view(&Default::default());
            pipelines.binding(device, &view)
        });
        Ok(Frame {
            pipelines,
            snapshot,
            blit_source,
        })
    }
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        material: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Particle refraction scene color"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Particle refraction scene color"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let refract_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Particle refraction"),
            bind_group_layouts: &[Some(globals), Some(material), Some(&layout)],
            immediate_size: 0,
        });
        let refract_shader = scene_shader(
            device,
            "Particle refraction",
            include_str!("particle_refract.wgsl"),
        );
        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Particle refraction framebuffer stretch"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Particle refraction framebuffer stretch"),
            source: wgpu::ShaderSource::Wgsl(BLIT_SHADER.into()),
        });

        let refract = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Particle refraction"),
            layout: Some(&refract_layout),
            vertex: wgpu::VertexState {
                module: &refract_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<IconVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3, 1 => Float32x2, 2 => Float32x2,
                        3 => Float32, 4 => Unorm8x4
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState {
                front_face: wgpu::FrontFace::Cw,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &refract_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[(
                        "refract_amount",
                        f64::from(crate::particle_preview::REFRACT_AMOUNT),
                    )],
                    ..Default::default()
                },
                targets: &[Some(wgpu::ColorTargetState {
                    format: format.add_srgb_suffix(),
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let blit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Particle refraction framebuffer stretch"),
            layout: Some(&blit_layout),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            layout,
            sampler,
            refract,
            blit,
        }
    }

    fn binding(&self, device: &wgpu::Device, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Particle refraction scene color"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    fn snapshot(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Snapshot {
        let view_formats = [COLOR_FORMAT];
        let view_formats = if format == LEGACY_CAPTURE_FORMAT {
            &view_formats[..]
        } else {
            &[]
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Particle refraction color snapshot"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats,
        });
        let raw_view = texture.create_view(&Default::default());
        let binding = if format == LEGACY_CAPTURE_FORMAT {
            let srgb_view = texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(COLOR_FORMAT),
                ..Default::default()
            });
            self.binding(device, &srgb_view)
        } else {
            self.binding(device, &raw_view)
        };
        Snapshot {
            texture,
            raw_view,
            binding,
        }
    }
}

impl Frame<'_> {
    pub(super) fn capture(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::Texture) {
        if let Some(source) = &self.blit_source {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Particle refraction framebuffer stretch"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.snapshot.raw_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipelines.blit);
            pass.set_bind_group(0, source, &[]);
            pass.draw(0..3, 0..1);
        } else {
            encoder.copy_texture_to_texture(
                target.as_image_copy(),
                self.snapshot.texture.as_image_copy(),
                self.snapshot.texture.size(),
            );
        }
    }

    pub(super) fn draw<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        vertices: &'pass wgpu::Buffer,
        draw: &super::particles::Draw<'pass>,
    ) {
        pass.set_pipeline(&self.pipelines.refract);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_bind_group(1, draw.binding, &[]);
        pass.set_bind_group(2, &self.snapshot.binding, &[]);
        pass.draw(draw.vertices.clone(), 0..1);
    }
}
