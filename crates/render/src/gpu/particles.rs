use std::ops::Range;

use source_formats::vtf::SheetFramePair;

use crate::icons::Blend;
use crate::particle_preview::{self, MAX_ENTITIES, MAX_QUADS, Quad};

use super::particle_card::CardVertex;
use super::{GpuContext, IconVertex};

const MAX_VERTICES: usize = MAX_QUADS * 6;

pub(super) struct Emitter {
    pub(super) source: particle_preview::Emitter,
    pub(super) binding: wgpu::BindGroup,
    pub(super) child_binding: Option<wgpu::BindGroup>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pipeline {
    Unlit(Blend),
    SpriteCard(Blend),
    Refract,
}

pub(super) struct Draw<'a> {
    pub(super) binding: &'a wgpu::BindGroup,
    pub(super) vertices: Range<u32>,
    pub(super) pipeline: Pipeline,
}

pub(super) fn prepare<'a>(
    ctx: &GpuContext,
    emitters: &'a [Emitter],
    camera: &crate::Camera,
    time: f32,
    unlit_buffer: &mut Option<wgpu::Buffer>,
    card_buffer: &mut Option<wgpu::Buffer>,
) -> Result<Vec<Draw<'a>>, String> {
    if emitters.len() > MAX_ENTITIES {
        return Err(format!(
            "Particle frame exceeds its {MAX_ENTITIES}-emitter budget"
        ));
    }
    let mut unlit_vertices = Vec::new();
    let mut card_vertices = Vec::new();
    let mut draws = Vec::with_capacity(emitters.len());
    let eye = camera.position;
    let mut ordered = emitters.iter().collect::<Vec<_>>();
    super::sort_back_to_front(&mut ordered, camera, |emitter| {
        let source = &emitter.source;
        source
            .control_point_one
            .map_or_else(|| source.origin.into(), |point| point.position)
    });
    for emitter in ordered {
        let seed = emitter.source.seed;
        let collections = emitter
            .source
            .sample(camera, time)
            .map_err(|error| format!("Particle source entity {seed}: {error}"))?;
        for collection in collections {
            let first_unlit = unlit_vertices.len();
            let first_card = card_vertices.len();
            let appearance = collection.appearance;
            let sprite_card = appearance.sprite_card.as_ref();
            let pipeline = match (sprite_card, appearance.refractive) {
                (Some(_), false) => Pipeline::SpriteCard(appearance.blend),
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
                        [material.add_self, material.overbright],
                    )),
                    (None, None) => unlit_vertices.extend(oriented_quad(&quad)),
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
                let binding = if collection.uses_child_material {
                    emitter.child_binding.as_ref().ok_or_else(|| {
                        format!("Particle source entity {seed}: Child material binding is missing")
                    })?
                } else {
                    &emitter.binding
                };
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
    Ok(draws)
}

fn oriented_quad(quad: &Quad) -> [IconVertex; 6] {
    const QUAD_UVS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let [red, green, blue] = quad.color;
    [2, 1, 0, 2, 0, 3].map(|index| IconVertex {
        center: quad.corners[index],
        offset: [0.0; 2],
        uv: QUAD_UVS[index],
        opacity: quad.opacity,
        color: [red, green, blue, 255],
    })
}

fn card_quad(quad: &Quad, frames: SheetFramePair, material_factors: [f32; 2]) -> [CardVertex; 6] {
    const UV_INDICES: [[usize; 2]; 4] = [[0, 1], [2, 1], [2, 3], [0, 3]];
    let [red, green, blue] = quad.color;
    [0, 1, 2, 0, 2, 3].map(|index| {
        let [u, v] = UV_INDICES[index];
        CardVertex {
            position: quad.corners[index],
            uv: [
                [frames.first[u], frames.first[v]],
                [frames.second[u], frames.second[v]],
            ],
            opacity: quad.opacity,
            mix: frames.blend,
            material_factors,
            tint: quad.card_tint,
            color: [red, green, blue, 255],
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
