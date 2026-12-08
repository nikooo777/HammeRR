use crate::icons::Blend;
use crate::scene::water::{NATIVE_FAR, NATIVE_NEAR};

use super::{ADDITIVE_BLEND, COLOR_FORMAT, DEPTH_FORMAT, GpuContext, scene_display, scene_shader};

pub(super) const SOURCE_DEPTH_RANGE: f32 = 192.0;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct CardVertex {
    pub(super) position: [f32; 3],
    pub(super) uv: [[f32; 2]; 2],
    pub(super) opacity: f32,
    pub(super) mix: f32,
    pub(super) material_factors: [f32; 2],
    pub(super) tint: f32,
    pub(super) color: [u8; 4],
}

pub(super) struct Pipeline {
    alpha: wgpu::RenderPipeline,
    additive: wgpu::RenderPipeline,
    depth_layout: wgpu::BindGroupLayout,
}

impl Pipeline {
    pub(super) fn new(
        ctx: &GpuContext,
        globals_layout: &wgpu::BindGroupLayout,
        material_layout: &wgpu::BindGroupLayout,
        hdr: bool,
    ) -> Result<Self, String> {
        let downlevel = ctx.adapter.get_downlevel_capabilities();
        let depth = ctx.adapter.get_texture_format_features(DEPTH_FORMAT);
        if !downlevel
            .flags
            .contains(wgpu::DownlevelFlags::READ_ONLY_DEPTH_STENCIL)
            || !depth.allowed_usages.contains(
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            )
        {
            return Err("SpriteCard preview requires sampleable read-only scene depth".into());
        }

        let device = &ctx.device;
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SpriteCard scene depth"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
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
                            3 => Float32, 4 => Float32, 5 => Float32x2, 6 => Float32,
                            7 => Unorm8x4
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
                        constants: &[
                            ("viewport_near", f64::from(crate::Camera::NEAR)),
                            ("source_near", f64::from(NATIVE_NEAR)),
                            ("source_far", f64::from(NATIVE_FAR)),
                            ("source_depth_range", f64::from(SOURCE_DEPTH_RANGE)),
                        ],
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
            depth_layout,
        })
    }

    pub(super) fn render(&self, blend: Blend) -> &wgpu::RenderPipeline {
        match blend {
            Blend::Alpha => &self.alpha,
            Blend::Additive => &self.additive,
        }
    }

    pub(super) fn depth_binding(
        &self,
        device: &wgpu::Device,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SpriteCard scene depth"),
            layout: &self.depth_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        })
    }
}
