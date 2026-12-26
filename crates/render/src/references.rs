use std::ops::Range;

use glam::DVec3;
use map_core::DisplacementMesh;
use source_formats::vmf::Side;

use crate::scene::{LineVertex, PoolShape, SolidOwner, Vertex};

pub const MAX_VERTICES: usize = 262_144;
pub const MAX_INDICES: usize = 786_432;
pub const MAX_LINES: usize = 524_288;
pub const MAX_TRIANGLES: usize = 262_144;
pub const MAX_CPU_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_GPU_BYTES: usize = 32 * 1024 * 1024;

pub struct Layer<'a> {
    pub mesh: &'a Mesh,
    pub brushes: Vec<&'a Brush>,
    pub remaining: MeshBudget,
    pub overlays: Vec<&'a Overlay>,
    pub points: Vec<Point<'a>>,
    pub brush_targets: Vec<&'a source_formats::vmf::Entity>,
}

pub struct Point<'a> {
    pub owner: u32,
    pub source: &'a dyn std::fmt::Display,
    pub has_model: bool,
    pub resource_error: Option<std::borrow::Cow<'static, str>>,
    pub entity: &'a source_formats::vmf::Entity,
    pub helper: &'a map_core::entity_helpers::Appearance,
    pub icon: Option<crate::icons::Instance>,
}

#[derive(Clone, Copy, Default)]
pub struct MeshBudget {
    pub vertices: usize,
    pub indices: usize,
    pub gpu_bytes: usize,
}

impl MeshBudget {
    pub(crate) fn consume(&mut self, vertices: usize, indices: usize) -> Result<(), String> {
        let bytes = vertices
            .saturating_mul(size_of::<Vertex>())
            .saturating_add(indices.saturating_mul(size_of::<u32>()));
        if vertices > self.vertices || indices > self.indices || bytes > self.gpu_bytes {
            return Err("Instance contents exceed the shared vertex, index or GPU limit".into());
        }
        self.vertices -= vertices;
        self.indices -= indices;
        self.gpu_bytes -= bytes;
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub edges: Vec<LineVertex>,
    pub brushes: Vec<Brush>,
    pub overlays: Vec<Overlay>,
    pub brush_targets: Vec<(u32, source_formats::vmf::Entity)>,
}

#[derive(Debug)]
pub struct Overlay {
    pub owner: u32,
    pub label: String,
    pub definition: map_core::overlay::Definition,
}

#[derive(Debug)]
pub struct Brush {
    pub owner: u32,
    pub solid: u32,
    pub kind: SolidOwner,
    pub pool: Result<PoolShape, &'static str>,
    pub faces: Vec<Face>,
    pub vertices: Range<u32>,
    pub indices: Range<u32>,
    pub edges: Range<u32>,
}

#[derive(Debug)]
pub struct Face {
    pub original_side: u32,
    pub indices: Range<u32>,
    pub edges: Range<u32>,
    pub side: Side,
    pub normal: DVec3,
    pub surface: Surface,
}

#[derive(Debug)]
pub enum Surface {
    Polygon(Vec<DVec3>),
    Terrain(Box<Terrain>),
}

#[derive(Debug)]
pub struct Terrain {
    pub mesh: DisplacementMesh,
    pub normals: Vec<[f64; 3]>,
    pub triangles: Vec<[usize; 3]>,
}

impl Terrain {
    pub fn heap_bytes(&self) -> usize {
        self.mesh.positions.capacity() * size_of::<DVec3>()
            + self.mesh.base_positions.capacity() * size_of::<DVec3>()
            + self.mesh.alphas.capacity() * size_of::<f64>()
            + self.normals.capacity() * size_of::<[f64; 3]>()
            + self.triangles.capacity() * size_of::<[usize; 3]>()
    }
}

impl Brush {
    pub fn face_bytes(&self) -> usize {
        self.faces.capacity() * size_of::<Face>()
            + self
                .faces
                .iter()
                .map(|face| {
                    let geometry = match &face.surface {
                        Surface::Polygon(points) => points.capacity() * size_of::<DVec3>(),
                        Surface::Terrain(patch) => size_of::<Terrain>() + patch.heap_bytes(),
                    };
                    face.side.material.capacity() + geometry
                })
                .sum::<usize>()
    }
}

const COLOR: [u8; 3] = [94, 177, 209];
const SELECTED: [u8; 3] = [255, 167, 94];

impl crate::scene::SceneMesh {
    pub fn append_references(
        &mut self,
        layer: &Layer<'_>,
        library: &mut crate::MaterialLibrary,
        fs: &source_formats::gamefs::GameFs,
        selected: &std::collections::HashSet<map_core::ObjectId>,
        view: crate::ViewOptions,
    ) -> Result<(), String> {
        let mesh = layer.mesh;
        let mut counts = [0usize; 3];
        for brush in &layer.brushes {
            for (range, maximum) in [
                (&brush.vertices, mesh.vertices.len()),
                (&brush.indices, mesh.indices.len()),
                (&brush.edges, mesh.edges.len()),
            ] {
                if range.start > range.end || range.end as usize > maximum {
                    return Err("Invalid reference mesh range; ordinary scene retained".into());
                }
            }
            if brush.indices.len() % 3 != 0
                || brush.edges.len() % 2 != 0
                || mesh.indices[brush.indices.start as usize..brush.indices.end as usize]
                    .iter()
                    .any(|index| !brush.vertices.contains(index))
            {
                return Err("Invalid reference mesh indices; ordinary scene retained".into());
            }
            for (count, range) in
                counts
                    .iter_mut()
                    .zip([&brush.vertices, &brush.indices, &brush.edges])
            {
                *count = count
                    .checked_add(range.len())
                    .ok_or("Reference mesh count overflow")?;
            }
        }
        if counts[0] > MAX_VERTICES
            || counts[1] > MAX_INDICES
            || counts[2] > MAX_LINES
            || counts[1] / 3 > MAX_TRIANGLES
        {
            return Err(
                "Instance contents exceed the reference geometry limits; ordinary scene retained"
                    .into(),
            );
        }
        let bytes = counts
            .into_iter()
            .zip([
                size_of::<Vertex>(),
                size_of::<u32>(),
                size_of::<LineVertex>(),
            ])
            .try_fold(0usize, |total, (count, size)| {
                count
                    .checked_mul(size)
                    .and_then(|bytes| total.checked_add(bytes))
            })
            .ok_or("Reference GPU payload overflow")?;
        if bytes > MAX_GPU_BYTES {
            return Err("Instance contents exceed the 32 MiB reference GPU payload; ordinary scene retained".into());
        }
        for (existing, extra) in [
            (self.vertices.len(), counts[0]),
            (self.indices.len(), counts[1]),
        ] {
            if existing
                .checked_add(extra)
                .is_none_or(|count| count > u32::MAX as usize)
            {
                return Err(
                    "Combined root/reference indices overflow; ordinary scene retained".into(),
                );
            }
        }
        if !self.reference_lines.is_empty() {
            return Err("Reference geometry was already appended; ordinary scene retained".into());
        }
        if counts[0] == 0 {
            return Ok(());
        }
        self.vertices
            .try_reserve_exact(counts[0])
            .map_err(|error| format!("Reference vertices unavailable: {error}"))?;
        self.indices
            .try_reserve_exact(counts[1])
            .map_err(|error| format!("Reference indices unavailable: {error}"))?;
        self.reference_lines
            .try_reserve_exact(counts[2])
            .map_err(|error| format!("Reference edges unavailable: {error}"))?;
        self.reference_selection_ranges
            .try_reserve_exact(mesh.brushes.len())
            .map_err(|error| format!("Reference outlines unavailable: {error}"))?;
        self.batches
            .try_reserve_exact(1)
            .map_err(|error| format!("Reference batch unavailable: {error}"))?;
        let first_index = self.indices.len() as u32;
        for brush in &layer.brushes {
            let selected = selected.contains(&map_core::ObjectId::Entity(brush.owner));
            let color = if selected { SELECTED } else { COLOR };
            let surface_color = if view.selection_tint { color } else { COLOR };
            let first_vertex = self.vertices.len() as u32;
            self.vertices.extend(
                mesh.vertices[brush.vertices.start as usize..brush.vertices.end as usize]
                    .iter()
                    .map(|vertex| Vertex {
                        color: [surface_color[0], surface_color[1], surface_color[2], 255],
                        lightmap: [0.0; 3],
                        smoothing: 0,
                        opacity: 1.0,
                        texture_flags: 0,
                        tangent: [0.0; 4],
                        baked_irradiance: [0.0; 3],
                        lighting_receiver: 0,
                        ..*vertex
                    }),
            );
            let first_line = self.reference_lines.len() as u32;
            let mut index = brush.indices.start;
            let mut edge = brush.edges.start;
            for face in &brush.faces {
                if face.indices.start != index
                    || face.indices.end > brush.indices.end
                    || face.edges.start != edge
                    || face.edges.end > brush.edges.end
                    || face.indices.end < index
                    || face.indices.len() % 3 != 0
                    || face.edges.end < edge
                    || face.edges.len() % 2 != 0
                {
                    return Err("Invalid reference face range; ordinary scene retained".into());
                }
                index = face.indices.end;
                edge = face.edges.end;
                if matches!(brush.kind, SolidOwner::VisibilityHelper(_)) && !view.tool_textures {
                    let material = library.load(fs, &face.side.material);
                    if library.get(material).tool {
                        continue;
                    }
                }
                self.indices.extend(
                    mesh.indices[face.indices.start as usize..index as usize]
                        .iter()
                        .map(|index| first_vertex + (index - brush.vertices.start)),
                );
                self.reference_lines.extend(
                    mesh.edges[face.edges.start as usize..edge as usize]
                        .iter()
                        .map(|line| LineVertex {
                            color: [color[0], color[1], color[2], 255],
                            ..*line
                        }),
                );
            }
            if index != brush.indices.end || edge != brush.edges.end {
                return Err("Incomplete reference face ranges; ordinary scene retained".into());
            }
            if selected && self.reference_lines.len() as u32 > first_line {
                self.reference_selection_ranges
                    .push(first_line..self.reference_lines.len() as u32);
            }
        }
        self.batches.push(crate::scene::Batch {
            material: library.reference_geometry(),
            first_index,
            index_count: self.indices.len() as u32 - first_index,
            rope: false,
            model_translucent: false,
        });
        Ok(())
    }
}
