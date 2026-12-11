use std::collections::VecDeque;

use crate::scene::water::{NATIVE_FAR, NATIVE_NEAR};

use super::{
    ADDITIVE_BLEND, COLOR_FORMAT, DEPTH_FORMAT, GpuContext, MAX_SCRATCH_TARGETS,
    PARTICLE_FRAMEBUFFER_AXIS, particle_framebuffer_size, scene_display, scene_shader,
};

pub(super) const SKY_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const LDR_DEPTH_RANGE: f64 = 192.0;
const HDR_DEPTH_RANGE: f64 = 8192.0;
pub(super) const MAX_TARGET_BYTES: u64 = MAX_SCRATCH_TARGETS as u64
    * PARTICLE_FRAMEBUFFER_AXIS as u64
    * PARTICLE_FRAMEBUFFER_AXIS as u64
    * (LDR_ALPHA_BYTES + HDR_ALPHA_BYTES);
const LDR_ALPHA_BYTES: u64 = 1;
const HDR_ALPHA_BYTES: u64 = 2;
const CAPTURE_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct CardVertex {
    pub(super) position: [f32; 3],
    pub(super) uv: [[f32; 2]; 2],
    pub(super) opacity: f32,
    pub(super) mix: f32,
    pub(super) material_factors: [f32; 3],
    pub(super) tint: f32,
    pub(super) color: [u8; 4],
    pub(super) secondary_uv: [[f32; 2]; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CardBlend {
    Alpha,
    Additive,
    DualAlpha,
}

pub(super) struct Pipeline {
    alpha: wgpu::RenderPipeline,
    additive: wgpu::RenderPipeline,
    dual_alpha: wgpu::RenderPipeline,
    depth_layout: wgpu::BindGroupLayout,
    depth_capture: DepthCapture,
}

struct DepthCapture {
    format: wgpu::TextureFormat,
    source_layout: wgpu::BindGroupLayout,
    no_sky: wgpu::TextureView,
    stretch: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    captures: VecDeque<((u32, u32), wgpu::TextureView)>,
}

pub(super) struct DepthFrame {
    binding: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    source: wgpu::BindGroup,
    target: wgpu::TextureView,
}

impl Pipeline {
    pub(super) fn new(
        ctx: &GpuContext,
        globals_layout: &wgpu::BindGroupLayout,
        material_layout: &wgpu::BindGroupLayout,
        hdr: bool,
    ) -> Result<Self, String> {
        if !ctx
            .adapter
            .get_texture_format_features(DEPTH_FORMAT)
            .allowed_usages
            .contains(CAPTURE_USAGE)
        {
            return Err("SpriteCard preview requires sampleable scene depth".into());
        }
        let capture_format = if hdr {
            wgpu::TextureFormat::R16Float
        } else {
            wgpu::TextureFormat::R8Unorm
        };
        let capture_features = ctx.adapter.get_texture_format_features(capture_format);
        if !capture_features.allowed_usages.contains(CAPTURE_USAGE)
            || !capture_features
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE)
        {
            return Err(format!(
                "SpriteCard preview requires a renderable, filterable {capture_format:?} depth-alpha snapshot"
            ));
        }

        let device = &ctx.device;
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SpriteCard scene alpha"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    ..depth_entry(1)
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    ..depth_entry(2)
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SpriteCard particles"),
            bind_group_layouts: &[
                Some(globals_layout),
                Some(material_layout),
                Some(&depth_layout),
            ],
            immediate_size: 0,
        });
        let shader = scene_shader(
            device,
            "SpriteCard particles",
            include_str!("particle_card.wgsl"),
        );
        let format = if hdr {
            scene_display::HDR_FORMAT
        } else {
            COLOR_FORMAT
        };
        let depth_constants = [
            ("viewport_near", f64::from(crate::Camera::NEAR)),
            ("source_near", f64::from(NATIVE_NEAR)),
            ("source_far", f64::from(NATIVE_FAR)),
            (
                "source_depth_range",
                if hdr {
                    HDR_DEPTH_RANGE
                } else {
                    LDR_DEPTH_RANGE
                },
            ),
        ];
        let create_pipeline = |label, entry_point, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<CardVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3, 1 => Float32x2, 2 => Float32x2,
                            3 => Float32, 4 => Float32, 5 => Float32x3, 6 => Float32,
                            7 => Unorm8x4, 8 => Float32x2, 9 => Float32x2
                        ],
                    })],
                },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry_point),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &depth_constants,
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let alpha = create_pipeline(
            "Premultiplied SpriteCard particles",
            "fs_main",
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        );
        let additive = create_pipeline(
            "Additive SpriteCard particles",
            "fs_additive",
            ADDITIVE_BLEND,
        );
        let dual_alpha = create_pipeline(
            "Dual-sequence SpriteCard particles",
            "fs_dual_alpha",
            wgpu::BlendState::ALPHA_BLENDING,
        );
        let depth_capture = DepthCapture::new(
            device,
            globals_layout,
            &shader,
            capture_format,
            &depth_constants,
        );
        let completion = scene_display::drain(ctx);
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        if let Some(error) = validation.or(internal).or(allocation) {
            return Err(format!("SpriteCard pipeline creation failed: {error}"));
        }
        completion?;
        Ok(Self {
            alpha,
            additive,
            dual_alpha,
            depth_layout,
            depth_capture,
        })
    }

    pub(super) fn render(&self, blend: CardBlend) -> &wgpu::RenderPipeline {
        match blend {
            CardBlend::Alpha => &self.alpha,
            CardBlend::Additive => &self.additive,
            CardBlend::DualAlpha => &self.dual_alpha,
        }
    }

    pub(super) fn prepare_depth(
        &mut self,
        ctx: &GpuContext,
        depth: &wgpu::TextureView,
        sky_depth: Option<&wgpu::TextureView>,
        viewport: (u32, u32),
    ) -> Result<DepthFrame, String> {
        let device = &ctx.device;
        let capture = &mut self.depth_capture;
        let target = capture.target(ctx, particle_framebuffer_size(viewport))?;
        let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SpriteCard scene alpha"),
            layout: &self.depth_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&target),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&capture.sampler),
                },
            ],
        });
        let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SpriteCard scene depth"),
            layout: &capture.source_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        sky_depth.unwrap_or(&capture.no_sky),
                    ),
                },
            ],
        });
        Ok(DepthFrame {
            binding,
            pipeline: capture.stretch.clone(),
            source,
            target,
        })
    }
}

impl DepthCapture {
    fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        shader: &wgpu::ShaderModule,
        format: wgpu::TextureFormat,
        depth_constants: &[(&str, f64)],
    ) -> Self {
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SpriteCard depth-alpha copy source"),
            entries: &[
                depth_entry(3),
                wgpu::BindGroupLayoutEntry {
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    ..depth_entry(4)
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SpriteCard depth-alpha copy"),
            bind_group_layouts: &[Some(globals), Some(&source_layout)],
            immediate_size: 0,
        });
        let stretch = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("SpriteCard depth-alpha copy"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_copy_depth"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_copy_depth"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: depth_constants,
                    ..Default::default()
                },
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::RED,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SpriteCard depth-alpha sampling"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let no_sky = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("SpriteCard clear sky classification"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SKY_DEPTH_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            format,
            source_layout,
            no_sky,
            stretch,
            sampler,
            captures: Default::default(),
        }
    }

    fn target(&mut self, ctx: &GpuContext, size: (u32, u32)) -> Result<wgpu::TextureView, String> {
        if let Some(index) = self.captures.iter().position(|(extent, _)| *extent == size) {
            let entry = self.captures.remove(index).unwrap();
            let view = entry.1.clone();
            self.captures.push_back(entry);
            return Ok(view);
        }
        if self.captures.len() >= MAX_SCRATCH_TARGETS {
            scene_display::drain(ctx)?;
            self.captures.pop_front();
        }
        let device = &ctx.device;
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("SpriteCard depth alpha"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: CAPTURE_USAGE,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let completion = scene_display::drain(ctx);
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        if let Some(error) = validation.or(internal).or(allocation) {
            return Err(format!(
                "SpriteCard depth-alpha capture allocation failed: {error}"
            ));
        }
        completion?;
        self.captures.push_back((size, view.clone()));
        Ok(view)
    }
}

impl DepthFrame {
    pub(super) fn binding(&self) -> &wgpu::BindGroup {
        &self.binding
    }

    pub(super) fn capture(&self, encoder: &mut wgpu::CommandEncoder, globals: &wgpu::BindGroup) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("SpriteCard depth-alpha copy"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.source, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn depth_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
