use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec4Swizzles};
use source_formats::render_color::RenderFx;
use wgpu::util::DeviceExt;

use super::{Camera, Globals, GpuScene, IconDraw, ViewOptions};
use crate::icons::{Blend, SpriteFrame};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Proxy {
    factors: [f32; 4],
    counts: [u32; 2],
    threshold: [f32; 2],
    origin: [u32; 2],
    extent: [u32; 2],
}

pub(super) const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: size_of::<Proxy>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &wgpu::vertex_attr_array![5 => Float32x4, 6 => Uint32x2],
};

pub(super) struct Frame {
    proxies: Vec<Proxy>,
    largest: u32,
}

impl Frame {
    pub(super) fn prepare(
        scene: &GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        globals: &Globals,
        hdr: bool,
    ) -> Result<Option<Self>, String> {
        if camera.projection != crate::Projection::Perspective {
            return Ok(None);
        }
        let mut proxies = Vec::new();
        let mut largest = 0;
        let mut work = 0_u64;
        for (index, draw) in scene.icon_draws.iter().enumerate() {
            let Some(sprite) = draw.sprite else { continue };
            if !matches!(sprite.blend, Blend::Glow { .. }) {
                continue;
            }
            let Some(frame) = sprite.frame(options, camera, draw.center, hdr) else {
                continue;
            };
            if frame.suppression_reason().is_some() {
                continue;
            }
            let proxy = project(
                draw,
                camera,
                globals,
                frame,
                sprite.fx == RenderFx::ConstantGlow,
            )?;
            let pixels = proxy.extent[0] * proxy.extent[1];
            work += u64::from(pixels);
            if work > 64 * 1024 * 1024 {
                return Err("Glow proxies exceed 64 Mi pixels per view. Reduce Size of Glow Proxy Geometry or the viewport size.".into());
            }
            largest = largest.max(pixels);
            proxies.resize(index, Proxy::zeroed());
            proxies.push(proxy);
        }
        Ok((!proxies.is_empty()).then_some(Self { proxies, largest }))
    }

    pub(super) fn count(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &mut Option<wgpu::ComputePipeline>,
        depth: &wgpu::TextureView,
    ) -> Result<wgpu::Buffer, String> {
        let limits = device.limits();
        if limits.max_compute_invocations_per_workgroup < 128
            || limits.max_compute_workgroup_size_x < 128
            || limits.max_compute_workgroups_per_dimension < (self.proxies.len() as u32).max(64)
            || limits.max_storage_buffers_per_shader_stage == 0
        {
            return Err("Glow visibility requires compute and storage buffer support".into());
        }
        let pipeline = pipeline.get_or_insert_with(|| {
            let shader = device.create_shader_module(wgpu::include_wgsl!("glow.wgsl"));
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Sprite glow visibility"),
                layout: None,
                module: &shader,
                entry_point: Some("count_samples"),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Sprite glow proxies"),
            contents: bytemuck::cast_slice(&self.proxies),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Sprite glow depth"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Sprite glow visibility"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(
            self.largest.div_ceil(128).clamp(1, 64),
            self.proxies.len() as u32,
            1,
        );
        Ok(buffer)
    }
}

fn project(
    draw: &IconDraw,
    camera: &Camera,
    globals: &Globals,
    frame: SpriteFrame,
    constant: bool,
) -> Result<Proxy, String> {
    let Blend::Glow { radius, world } = frame.blend else {
        unreachable!()
    };
    let [width, height, depth_min, _] = globals.viewport;
    let delta = draw.center - camera.position;
    let distance = delta.length();
    if distance == 0.0 {
        return Ok(Proxy::zeroed());
    }
    let matrix = Mat4::from_cols_array_2d(&globals.view_proj);
    let up = camera.up();
    let right = camera.right();
    let radius = f32::from(radius);
    let source = matrix * draw.center.extend(1.0);
    let clip = source - matrix * (delta * (radius / distance)).extend(0.0);
    if [source, clip]
        .into_iter()
        .any(|point| point.w < 0.001 || point.z < 0.0 || point.z > point.w)
    {
        return Ok(Proxy::zeroed());
    }
    let diameter = (matrix * up.extend(0.0)).y.abs() * height / source.w;
    let half = radius.max(5.0 / diameter.max(0.0001)) * std::f32::consts::FRAC_1_SQRT_2;
    let diagonal = right * half + up * (half / draw.aspect);
    let offset = matrix * diagonal.extend(0.0);
    let ndc = |sign: f32| (clip + offset * sign).xy() / clip.w;
    let min = ndc(-1.0);
    let max = ndc(1.0);
    if !min.is_finite() || !max.is_finite() {
        return Err("Cannot project the Sprite glow proxy at this camera position".into());
    }
    let low = min.max(Vec2::NEG_ONE);
    let high = max.min(Vec2::ONE);
    if !high.cmpgt(low).all() {
        return Ok(Proxy::zeroed());
    }
    let coverage = (high - low) / (max - min);
    let pixel = |x: f32, y: f32| {
        ((Vec2::new(x, -y) + Vec2::ONE) * Vec2::new(width, height) * 0.5 - Vec2::splat(0.5))
            .ceil()
            .as_uvec2()
    };
    let origin = pixel(low.x, high.y);
    let end = pixel(high.x, low.y);
    let fade = if constant {
        f32::from(frame.modulation[3]) / 255.0
    } else {
        (1_440_000.0 / distance.powi(2)).min(1.0)
    };
    let gain = f32::from(frame.fx_blend) / 255.0 * fade * (coverage.x * coverage.y).clamp(0.0, 1.0);
    let scale = if world || constant {
        1.0
    } else {
        distance / 200.0
    };
    let depth = |z: f32| depth_min + (1.0 - depth_min) * z;
    let z = clip.z / clip.w;
    Ok(Proxy {
        factors: [gain, scale, frame.hdr_color_scale.unwrap_or(1.0), 0.0],
        counts: [0; 2],
        threshold: [depth(0.99 + 0.01 * z), depth(z)],
        origin: origin.to_array(),
        extent: (end - origin).to_array(),
    })
}
