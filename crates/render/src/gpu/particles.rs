use std::ops::Range;

use source_formats::vtf::SheetFramePair;

use crate::icons::Blend;
use crate::particle_preview::{self, MAX_ENTITIES, MAX_QUADS, Quad, SampleError, SpriteFrames};
use crate::scene::SceneIssue;

use super::particle_card::{CardBlend, CardVertex};
use super::{GpuContext, IconVertex};

const MAX_VERTICES: usize = MAX_QUADS * 6;

pub(super) struct Emitter {
    pub(super) source: particle_preview::Emitter,
    pub(super) bindings: Vec<wgpu::BindGroup>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pipeline {
    Unlit(Blend),
    SpriteCard(CardBlend),
    Refract,
}

pub(super) struct Draw<'a> {
    pub(super) binding: &'a wgpu::BindGroup,
    pub(super) vertices: Range<u32>,
    pub(super) pipeline: Pipeline,
}

#[derive(Default)]
pub(super) struct Prepared<'a> {
    pub(super) draws: Vec<Draw<'a>>,
    pub(super) issues: Vec<SceneIssue>,
}

pub(super) fn prepare<'a>(
    ctx: &GpuContext,
    emitters: &'a [Emitter],
    camera: &crate::Camera,
    time: f32,
    mut lighting_work_remaining: usize,
    unlit_buffer: &mut Option<wgpu::Buffer>,
    card_buffer: &mut Option<wgpu::Buffer>,
) -> Result<Prepared<'a>, String> {
    if emitters.len() > MAX_ENTITIES {
        return Err(format!(
            "Particle frame exceeds its {MAX_ENTITIES}-emitter budget"
        ));
    }
    let mut unlit_vertices = Vec::new();
    let mut card_vertices = Vec::new();
    let mut draws = Vec::with_capacity(emitters.len());
    let mut issues = Vec::new();
    let eye = camera.position;
    let mut ordered = Vec::with_capacity(emitters.len());
    for emitter in emitters {
        let seed = emitter.source.seed;
        match emitter
            .source
            .sample(camera, time, &mut lighting_work_remaining)
        {
            Ok(collections) => ordered.push((emitter, collections)),
            Err(SampleError::Lighting(message)) => issues.push(SceneIssue::Particle {
                entity: Some(seed),
                message,
            }),
            Err(SampleError::Render(error)) => {
                return Err(format!("Particle source entity {seed}: {error}"));
            }
        }
    }
    super::sort_back_to_front(&mut ordered, camera, |(emitter, _)| {
        emitter.source.sort_origin(time)
    });
    for (emitter, collections) in ordered {
        let seed = emitter.source.seed;
        for collection in collections {
            let first_unlit = unlit_vertices.len();
            let first_card = card_vertices.len();
            let appearance = collection.appearance;
            let sprite_card = appearance.sprite_card.as_ref();
            let pipeline = match (sprite_card, appearance.refractive) {
                (Some(material), false) => {
                    let blend = if material.dual_sequence_zoom().is_some() {
                        CardBlend::DualAlpha
                    } else {
                        match appearance.blend {
                            Blend::Alpha => CardBlend::Alpha,
                            Blend::Additive => CardBlend::Additive,
                        }
                    };
                    Pipeline::SpriteCard(blend)
                }
                (None, false) => Pipeline::Unlit(appearance.blend),
                (None, true) => Pipeline::Refract,
                (Some(_), true) => {
                    return Err(format!(
                        "Particle source entity {seed}: Refract cannot use a SpriteCard material"
                    ));
                }
            };
            for quad in collection.quads {
                if sprite_card.is_none()
                    && eye.distance_squared(quad.center.into()) < (quad.radius * 0.5).powi(2)
                {
                    continue;
                }
                if unlit_vertices.len() + card_vertices.len() >= MAX_VERTICES {
                    return Err("Particle frame exceeds its vertex budget".into());
                }
                match (sprite_card, quad.frames) {
                    (Some(material), Some(frames)) => card_vertices.extend(card_quad(
                        &quad,
                        frames,
                        [material.add_self, material.overbright, material.depth_scale],
                    )),
                    (None, None) => {
                        unlit_vertices.extend(oriented_quad(&quad, appearance.refract_amount));
                    }
                    (Some(_), None) => {
                        return Err(format!(
                            "Particle source entity {seed}: SpriteCard frame pair is missing"
                        ));
                    }
                    (None, Some(_)) => {
                        return Err(format!(
                            "Particle source entity {seed}: Oriented particle material does not support SpriteCard frames"
                        ));
                    }
                }
            }
            let (first, end) = match pipeline {
                Pipeline::Unlit(_) | Pipeline::Refract => (first_unlit, unlit_vertices.len()),
                Pipeline::SpriteCard(_) => (first_card, card_vertices.len()),
            };
            if first != end {
                let binding = emitter
                    .bindings
                    .get(collection.material_index)
                    .ok_or_else(|| {
                        format!("Particle source entity {seed}: Material binding is missing")
                    })?;
                draws.push(Draw {
                    binding,
                    vertices: first as u32..end as u32,
                    pipeline,
                });
            }
        }
    }
    write_vertices(
        ctx,
        unlit_buffer,
        &unlit_vertices,
        "Oriented particle vertices",
    );
    write_vertices(
        ctx,
        card_buffer,
        &card_vertices,
        "SpriteCard particle vertices",
    );
    Ok(Prepared { draws, issues })
}

fn oriented_quad(quad: &Quad, refract_amount: f32) -> [IconVertex; 6] {
    const QUAD_UVS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let [red, green, blue] = quad.color;
    [2, 1, 0, 2, 0, 3].map(|index| IconVertex {
        center: quad.corners[index],
        // Oriented particles use no screen offset. Refract reads this lane as its strength.
        offset: [refract_amount, 0.0],
        uv: QUAD_UVS[index],
        opacity: quad.opacity,
        color: [red, green, blue, 255],
    })
}

fn card_quad(quad: &Quad, frames: SpriteFrames, material_factors: [f32; 3]) -> [CardVertex; 6] {
    const UV_INDICES: [[usize; 2]; 4] = [[0, 1], [2, 1], [2, 3], [0, 3]];
    let [red, green, blue] = quad.color;
    [0, 1, 2, 0, 2, 3].map(|index| {
        let [u, v] = UV_INDICES[index];
        let pair_uv = |pair: SheetFramePair| {
            [
                [pair.first[u], pair.first[v]],
                [pair.second[u], pair.second[v]],
            ]
        };
        CardVertex {
            position: quad.corners[index],
            uv: pair_uv(frames.primary),
            opacity: quad.opacity,
            mix: frames.primary.blend,
            material_factors,
            tint: quad.card_tint,
            color: [red, green, blue, 255],
            secondary_uv: frames.secondary.map_or([[0.0; 2]; 2], pair_uv),
        }
    })
}

fn write_vertices<V: bytemuck::Pod>(
    ctx: &GpuContext,
    buffer: &mut Option<wgpu::Buffer>,
    vertices: &[V],
    label: &str,
) {
    if vertices.is_empty() {
        return;
    }
    let buffer = buffer.get_or_insert_with(|| {
        ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (MAX_VERTICES * size_of::<V>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    });
    ctx.queue
        .write_buffer(buffer, 0, bytemuck::cast_slice(vertices));
}
