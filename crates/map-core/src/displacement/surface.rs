use std::collections::BTreeMap;

use glam::{DVec3, Vec3};
use source_formats::{bsp::DisplacementCorner, vmf::Vmf};

use super::{
    DisplacementMesh, lod, native,
    neighbors::{NeighborPair, SurfaceGrid},
};
use crate::{BrushGeometry, surface::FaceId};

/// Positions and triangles identify the ordinary parent mesh. Normals apply to the joined surface when present.
#[derive(Debug, Clone)]
pub struct TerrainOverride {
    pub positions: Vec<[f32; 3]>,
    pub triangles: Vec<[usize; 3]>,
    pub normals: Vec<[f64; 3]>,
    pub joined: Option<JoinedSurface>,
}

#[derive(Debug, Clone)]
pub struct JoinedSurface {
    pub positions: Vec<DVec3>,
    pub triangles: Vec<[usize; 3]>,
}

impl TerrainOverride {
    pub fn validate(&self, mesh: &DisplacementMesh) -> Result<(), &'static str> {
        if !matches!(mesh.size, 5 | 9 | 17)
            || mesh.positions.len() != mesh.size * mesh.size
            || self.positions.len() != mesh.positions.len()
            || self.normals.len() != mesh.positions.len()
        {
            return Err("does not match the prepared vertex grid");
        }
        if mesh
            .positions
            .iter()
            .zip(&self.positions)
            .any(|(actual, expected)| {
                !expected.iter().all(|value| value.is_finite())
                    || actual.as_vec3().to_array().map(f32::to_bits) != expected.map(f32::to_bits)
            })
            || !self.triangles.iter().copied().eq(mesh.triangles())
        {
            return Err("does not match the prepared positions and triangles");
        }
        if self.normals.iter().any(|normal| {
            let squared = Vec3::from_array(normal.map(|v| v as f32)).length_squared();
            !squared.is_finite() || squared < 1e-12
        }) {
            return Err("requires finite nonzero packed normals");
        }
        if let Some(joined) = &self.joined {
            joined.validate(mesh, &self.triangles)?;
        }
        Ok(())
    }
}

impl JoinedSurface {
    fn validate(
        &self,
        mesh: &DisplacementMesh,
        regular: &[[usize; 3]],
    ) -> Result<(), &'static str> {
        if self.positions.len() != mesh.positions.len()
            || self.positions.iter().any(|point| {
                !point.is_finite()
                    || point.abs().max_element() > crate::checks::SOURCE_COORDINATE_LIMIT
            })
            || self.triangles.is_empty()
            || self.triangles.len() > regular.len()
        {
            return Err("requires a complete joined surface within Source bounds");
        }
        let mut info = source_formats::bsp::DisplacementInfo {
            power: (mesh.size - 1).ilog2() as i32,
            allowed_vertices: [0; super::ALLOWED_VERTEX_MASK_WORDS],
            ..Default::default()
        };
        for &triangle in &self.triangles {
            for index in triangle {
                if index >= self.positions.len() {
                    return Err("has a joined triangle outside the vertex grid");
                }
                info.allowed_vertices[index / 32] |= 1 << (index % 32);
            }
            let [a, b, c] = triangle.map(|index| self.positions[index].as_vec3());
            if (b - a).cross(c - a).try_normalize().is_none() {
                return Err("has a collapsed packed triangle");
            }
        }
        if self.triangles.as_slice() != regular
            && !info
                .allowed_triangle_indices()
                .is_ok_and(|triangles| triangles == self.triangles)
        {
            return Err("does not match the native joined triangulation");
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct NeighborGraph {
    faces: Vec<FaceId>,
    pairs: Vec<NeighborPair>,
    corners: Vec<[DisplacementCorner; 4]>,
}

pub struct NeighborLinks {
    pub pairs: Vec<NeighborPair>,
    pub corners: Vec<[DisplacementCorner; 4]>,
}

impl NeighborGraph {
    pub fn new(
        faces: Vec<FaceId>,
        pairs: Vec<NeighborPair>,
        corners: Vec<[DisplacementCorner; 4]>,
    ) -> Result<Self, String> {
        let count = faces.len();
        if count > source_formats::bsp::MAX_DISPLACEMENTS
            || corners.len() != count
            || faces
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != count
        {
            return Err(
                "Terrain neighbor graph requires unique bounded source faces and valid pairs"
                    .into(),
            );
        }
        super::neighbors::corner_links(&pairs, &corners, &mut |_| Ok(()))?;
        Ok(Self {
            faces,
            pairs,
            corners,
        })
    }

    pub fn links_for(
        &self,
        faces: &[FaceId],
        consume: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<NeighborLinks, String> {
        if faces.len() > self.faces.len() {
            return Err("Terrain normals lost their original neighbor graph faces".into());
        }
        consume(self.faces.len() * 5 + self.pairs.len() + faces.len())?;
        let indices = faces
            .iter()
            .enumerate()
            .map(|(index, face)| (*face, index))
            .collect::<BTreeMap<_, _>>();
        let remap = self
            .faces
            .iter()
            .map(|face| indices.get(face).copied())
            .collect::<Vec<_>>();
        if indices.len() != faces.len()
            || remap.iter().filter(|index| index.is_some()).count() != faces.len()
        {
            return Err("Terrain normals lost their original neighbor graph faces".into());
        }
        let pairs = self
            .pairs
            .iter()
            .filter_map(|pair| {
                Some(NeighborPair {
                    first: remap[pair.first]?,
                    second: remap[pair.second]?,
                    ..*pair
                })
            })
            .collect::<Vec<_>>();
        let mut corners = vec![[DisplacementCorner::default(); 4]; faces.len()];
        for (source, records) in self.corners.iter().enumerate() {
            let Some(index) = remap[source] else {
                continue;
            };
            for (corner, record) in records.iter().enumerate() {
                let target = &mut corners[index][corner];
                target.padding = record.padding;
                for &other in &record.neighbors[..usize::from(record.count)] {
                    consume(1)?;
                    if let Some(other) = remap[usize::from(other)] {
                        target.neighbors[usize::from(target.count)] = other as u16;
                        target.count += 1;
                    }
                }
            }
        }
        super::neighbors::corner_links(&pairs, &corners, consume)?;
        Ok(NeighborLinks { pairs, corners })
    }
}

#[derive(Default)]
pub struct Prepared {
    pub meshes: BTreeMap<FaceId, DisplacementMesh>,
    pub issues: BTreeMap<FaceId, String>,
    pub neighborhood: NeighborGraph,
}

impl Prepared {
    pub fn get(&self, face: &FaceId) -> Option<&DisplacementMesh> {
        if self.issues.contains_key(face) {
            return None;
        }
        self.meshes.get(face)
    }
}

pub fn prepare(vmf: &Vmf) -> Prepared {
    let mut prepared = Prepared::default();
    let mut world = Vec::new();
    for (solid, sewn) in native::visible_terrain_sources(vmf) {
        let geometry = BrushGeometry::from_solid(solid);
        for (index, side) in solid.sides.iter().enumerate() {
            let Some(info) = &side.displacement else {
                continue;
            };
            let id = FaceId {
                solid: solid.id,
                side: side.id,
            };
            let mesh = geometry
                .as_ref()
                .map_err(|error| error.to_string())
                .and_then(|geometry| native::effective_face(geometry, index).map_err(str::to_owned))
                .and_then(|face| native::stored_mesh(face, info));
            match mesh {
                Ok(mesh) => {
                    prepared.meshes.insert(id, mesh);
                    if sewn {
                        world.push(id);
                    }
                }
                Err(error) => {
                    prepared.issues.insert(id, error);
                }
            }
        }
    }
    let grids = world
        .iter()
        .map(|id| {
            let mesh = &prepared.meshes[id];
            let size = mesh.size;
            SurfaceGrid {
                power: (size - 1).ilog2(),
                corners: [0, (size - 1) * size, size * size - 1, size - 1]
                    .map(|index| native::stored_vertex(mesh.base_positions[index])),
                positions: &mesh.positions,
            }
        })
        .collect::<Vec<_>>();
    let patches = super::neighbors::native_neighborhood(&grids, &mut |_| Ok(())).and_then(
        |(links, native)| {
            let (patches, _) = lod::prepare(&grids, &links.pairs, &mut |_| Ok(()))?;
            let neighborhood = NeighborGraph::new(world.clone(), links.pairs, native.corners)?;
            Ok((patches, neighborhood))
        },
    );
    match patches {
        Ok((patches, neighborhood)) => {
            prepared.neighborhood = neighborhood;
            for (id, patch) in world.into_iter().zip(patches) {
                if let Some(patch) = patch {
                    prepared.meshes.get_mut(&id).unwrap().positions = patch.positions;
                }
            }
        }
        Err(error) => {
            for id in world {
                prepared.issues.insert(id, error.clone());
            }
        }
    }
    prepared
}
