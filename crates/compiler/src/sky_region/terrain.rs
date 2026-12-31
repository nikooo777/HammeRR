use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use map_core::ObjectId;
use map_core::displacement::{native, neighbors, triangles};
use map_core::surface::FaceId;
use source_formats::vmf::{Side, Vmf};

use super::clip::{Attributes, Output, Triangle};
use super::{Admission, Stats};
use crate::map::{PreparedTerrain, native_side_projections};

type SourceSides<'a> = BTreeMap<(u32, u32), (ObjectId, &'a Side)>;

pub(super) fn admit(
    patches: &[PreparedTerrain],
    admission: &mut Admission<'_>,
    stats: &mut Stats,
) -> Result<BTreeSet<u32>, String> {
    let mut admitted = BTreeSet::new();
    for patch in patches {
        if admission.outside(patch.bounds)? {
            stats.excluded_terrain_patches += 1;
        } else {
            admitted.insert(patch.source.side);
        }
    }
    Ok(admitted)
}

fn source_sides<'a>(
    vmf: &'a Vmf,
    admission: &mut Admission<'_>,
) -> Result<SourceSides<'a>, String> {
    let mut sides = BTreeMap::new();
    for solid in &vmf.world.solids {
        admission.consume(1)?;
        if solid.hidden {
            continue;
        }
        admission.consume(1 + solid.sides.len())?;
        for side in solid
            .sides
            .iter()
            .filter(|side| side.displacement.is_some())
        {
            sides.insert((solid.id, side.id), (ObjectId::Solid(solid.id), side));
        }
    }
    for entity in &vmf.entities {
        admission.consume(1 + entity.solids.len())?;
        if entity.hidden || !map_core::brush::is_detail(entity) {
            continue;
        }
        for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
            admission.consume(1 + solid.sides.len())?;
            for side in solid
                .sides
                .iter()
                .filter(|side| side.displacement.is_some())
            {
                sides.insert((solid.id, side.id), (ObjectId::Entity(entity.id), side));
            }
        }
    }
    Ok(sides)
}

pub(super) fn append(
    patches: Vec<PreparedTerrain>,
    candidates: &BTreeSet<u32>,
    vmf: &Vmf,
    include: &impl Fn(ObjectId) -> bool,
    output: &mut Output<'_>,
    admission: &mut Admission<'_>,
) -> Result<(), String> {
    if candidates.is_empty() {
        return Ok(());
    }
    let source_sides = source_sides(vmf, admission)?;
    let grids = patches
        .iter()
        .map(|patch| {
            let size = patch.mesh.size;
            neighbors::SurfaceGrid {
                power: (size - 1).ilog2(),
                corners: [0, (size - 1) * size, size * size - 1, size - 1]
                    .map(|index| native::stored_vertex(patch.mesh.base_positions[index])),
                positions: &patch.mesh.positions,
            }
        })
        .collect::<Vec<_>>();
    let faces = patches
        .iter()
        .map(|patch| FaceId {
            solid: patch.source.solid,
            side: patch.source.side,
        })
        .collect::<Vec<_>>();
    let links = patches[0]
        .neighborhood
        .links_for(&faces, &mut |amount| admission.consume(amount))?;
    let angles = patches
        .iter()
        .map(|patch| patch.smoothing_angle)
        .collect::<Vec<_>>();
    let normals = neighbors::vertex_normals_with_corners(
        &grids,
        &links.pairs,
        &links.corners,
        &angles,
        &mut |amount| admission.consume(amount),
    )?;
    drop(grids);
    for (patch, normals) in patches.into_iter().zip(normals) {
        let source = patch.source;
        if !candidates.contains(&source.side) {
            continue;
        }
        let (_, side) = source_sides
            .get(&(source.solid, source.side))
            .filter(|(owner, _)| *owner == source.owner)
            .ok_or_else(|| {
                format!(
                    "side:{}: sky terrain lost its original visible world/detail surface",
                    source.side
                )
            })?;
        let info = side
            .displacement
            .as_ref()
            .ok_or("Sky terrain lost its displacement fields")?;
        admission.consume(2 * (patch.mesh.size - 1).pow(2) + 3 * patch.mesh.positions.len())?;
        triangles::native_tags(info, &patch.mesh)
            .map_err(|error| format!("solid:{} side:{}: {error}", source.solid, source.side))?;
        if normals.len() != patch.mesh.positions.len()
            || normals.iter().any(|normal| {
                let normal = DVec3::from_array(*normal);
                let packed = normal.as_vec3();
                !normal.is_finite()
                    || !normal.length_squared().is_finite()
                    || normal.length_squared() == 0.0
                    || !packed.is_finite()
                    || packed.length_squared() == 0.0
            })
        {
            return Err(format!(
                "solid:{} side:{}: sky terrain requires complete finite nonzero display normals",
                source.solid, source.side
            ));
        }
        if !include(source.owner) {
            continue;
        }
        if patch
            .mesh
            .alphas
            .iter()
            .any(|alpha| !(0.0..=255.0).contains(alpha))
        {
            return Err(format!(
                "solid:{} side:{}: sky terrain requires a blend weight from 0 to 255 for each vertex",
                source.solid, source.side
            ));
        }
        admission.consume(patch.mesh.alphas.len())?;
        let paint = native::display_paint_bytes(&patch.mesh)
            .map_err(|error| format!("solid:{} side:{}: {error}", source.solid, source.side))?;
        let [texture_vectors, _] = native_side_projections(side, DVec3::ZERO)?;
        let bounds = patch
            .mesh
            .positions
            .iter()
            .fold(patch.bounds, |(lo, hi), point| {
                let packed = point.as_vec3().as_dvec3();
                (lo.min(packed), hi.max(packed))
            });
        let whole = admission.contains(bounds)?;
        let start = output.surfaces.len();
        for indices in patch.mesh.triangles() {
            let triangle = Triangle {
                points: indices.map(|index| patch.mesh.positions[index]),
                normals: indices.map(|index| DVec3::from_array(normals[index])),
                material: &side.material,
                attributes: Attributes::Terrain {
                    source,
                    texture_vectors,
                    base: indices.map(|index| patch.mesh.base_positions[index]),
                    alpha: DVec3::from_array(indices.map(|index| f64::from(paint[index]) / 255.0)),
                },
            };
            output
                .append(triangle, whole, admission)
                .map_err(|error| format!("solid:{} side:{}: {error}", source.solid, source.side))?;
        }
        let count = output.surfaces.len() - start;
        if count == 0 {
            output.stats.excluded_terrain_patches += 1;
        } else {
            output.stats.terrain_patches += 1;
            output.stats.terrain_triangles += count;
            output.stats.terrain_grid_vertices += patch.mesh.positions.len();
        }
    }
    Ok(())
}
