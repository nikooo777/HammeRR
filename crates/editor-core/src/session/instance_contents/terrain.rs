use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;

use compiler::instances::PreparedInstances;
use map_core::displacement::surface::{JoinedSurface, TerrainOverride};
use map_core::displacement::{lod, native, neighbors, smoothing};
use map_core::surface::FaceId;
use map_core::{BrushGeometry, DisplacementMesh};
use source_formats::{bsp::DisplacementCorner, vmf::Vmf};

use super::{AUXILIARY_BYTES, DVec3, bounded, instances, references};

pub(super) struct Surface {
    pub draw: references::Terrain,
    pub edges: Vec<[usize; 2]>,
}

impl Surface {
    pub fn bytes(&self) -> usize {
        self.draw.heap_bytes() + self.edges.capacity() * size_of::<[usize; 2]>() + size_of::<Self>()
    }
}

#[derive(Default)]
pub(super) struct Prepared {
    pub(super) surfaces: BTreeMap<FaceId, Surface>,
    pub(super) parent_normals: BTreeMap<FaceId, TerrainOverride>,
}

pub(super) fn normal_bytes(overrides: &BTreeMap<FaceId, TerrainOverride>) -> Option<usize> {
    fn allocation<T>(capacity: usize) -> Option<usize> {
        capacity.checked_mul(size_of::<T>())
    }

    overrides.values().try_fold(0usize, |bytes, value| {
        let bytes = bytes
            .checked_add(size_of::<TerrainOverride>())?
            .checked_add(allocation::<[f32; 3]>(value.positions.capacity())?)?
            .checked_add(allocation::<[usize; 3]>(value.triangles.capacity())?)?
            .checked_add(allocation::<[f64; 3]>(value.normals.capacity())?)?;
        let Some(joined) = &value.joined else {
            return Some(bytes);
        };
        bytes
            .checked_add(allocation::<DVec3>(joined.positions.capacity())?)?
            .checked_add(allocation::<[usize; 3]>(joined.triangles.capacity())?)
    })
}

struct Grid {
    face: FaceId,
    mesh: DisplacementMesh,
    angle: Option<f64>,
    triangles: Option<Vec<[usize; 3]>>,
}

impl Grid {
    fn into_surface(self) -> (DisplacementMesh, Vec<[usize; 3]>) {
        let triangles = self
            .triangles
            .unwrap_or_else(|| self.mesh.triangles().collect());
        (self.mesh, triangles)
    }

    fn same_surface(&self, other: &Self) -> bool {
        self.mesh.positions.len() == other.mesh.positions.len()
            && self
                .mesh
                .positions
                .iter()
                .zip(&other.mesh.positions)
                .all(|(a, b)| a.as_vec3() == b.as_vec3())
            && self.triangles == other.triangles
    }
}

struct Budget<'a> {
    control: &'a compiler::Control,
    work: usize,
}

impl Budget<'_> {
    fn consume(&mut self, amount: usize) -> Result<(), String> {
        self.control.checkpoint()?;
        self.work = self
            .work
            .checked_add(amount)
            .ok_or("Instance terrain work overflow")?;
        if self.work > instances::MAX_GEOMETRY_WORK {
            return Err("Instance terrain exceeds its geometry work budget".into());
        }
        Ok(())
    }
}

fn solids(vmf: &Vmf) -> impl Iterator<Item = &source_formats::vmf::Solid> {
    native::visible_terrain_sources(vmf).filter_map(|(solid, sewn)| sewn.then_some(solid))
}

fn grid_views(grids: &[Grid]) -> Vec<neighbors::SurfaceGrid<'_>> {
    grids
        .iter()
        .map(|grid| {
            let size = grid.mesh.size;
            neighbors::SurfaceGrid {
                power: (size - 1).ilog2(),
                corners: [0, (size - 1) * size, size * size - 1, size - 1]
                    .map(|index| native::stored_vertex(grid.mesh.base_positions[index])),
                positions: &grid.mesh.positions,
            }
        })
        .collect()
}

struct Context {
    faces: usize,
    scratch_bytes: usize,
    witness_bytes: usize,
}

struct PreparedContext {
    grids: Vec<Grid>,
    links: neighbors::Neighbors,
    corners: Vec<[DisplacementCorner; 4]>,
}

fn preflight(vmf: &Vmf, budget: &mut Budget<'_>) -> Result<Context, String> {
    let mut vertices = 0usize;
    let mut faces = 0usize;
    let mut scratch_bytes = 0usize;
    let mut witness_bytes = 0usize;
    let mut normal_scratch_bytes = 0usize;
    for solid in solids(vmf) {
        budget.consume(1)?;
        if solid.sides.len() > instances::MAX_BRUSH_SIDES {
            return Err("Instance terrain context exceeds its brush side budget".into());
        }
        for info in solid
            .sides
            .iter()
            .filter_map(|side| side.displacement.as_ref())
        {
            budget.consume(1)?;
            if !(2..=4).contains(&info.power) {
                return Err("Instance terrain context requires power 2, 3 or 4".into());
            }
            vertices = vertices
                .checked_add(((1usize << info.power) + 1).pow(2))
                .ok_or("Instance terrain context vertex overflow")?;
            let cells = 1usize << info.power;
            normal_scratch_bytes = normal_scratch_bytes
                .checked_add(neighbors::vertex_normal_scratch_bytes(info.power)?)
                .ok_or("Instance terrain normal scratch size overflow")?;
            witness_bytes = witness_bytes
                .checked_add(size_of::<TerrainOverride>())
                .and_then(|bytes| bytes.checked_add(((cells + 1).pow(2)) * size_of::<[f32; 3]>()))
                .and_then(|bytes| bytes.checked_add(2 * cells.pow(2) * size_of::<[usize; 3]>()))
                .ok_or("Instance terrain witness size overflow")?;
            faces += 1;
            if vertices > references::MAX_VERTICES || faces > source_formats::bsp::MAX_DISPLACEMENTS
            {
                return Err("Instance terrain context exceeds its vertex or patch budget".into());
            }
            let scratch = vertices
                .checked_mul(
                    2 * size_of::<DVec3>()
                        + size_of::<f64>()
                        + size_of::<[f64; 3]>()
                        + 2 * size_of::<[usize; 3]>()
                        + 3 * size_of::<[usize; 2]>(),
                )
                .and_then(|bytes| {
                    bytes.checked_add(
                        faces * (size_of::<Grid>() + size_of::<[DisplacementCorner; 4]>()),
                    )
                })
                .and_then(|bytes| bytes.checked_add(normal_scratch_bytes))
                .ok_or("Instance terrain context CPU size overflow")?;
            if scratch
                .checked_add(AUXILIARY_BYTES)
                .is_none_or(|bytes| bytes > references::MAX_CPU_BYTES)
            {
                return Err("Instance terrain context exceeds the 64 MiB CPU budget".into());
            }
            scratch_bytes = scratch;
        }
    }
    Ok(Context {
        faces,
        scratch_bytes,
        witness_bytes,
    })
}

fn prepare_context(
    vmf: &Vmf,
    context: &Context,
    budget: &mut Budget<'_>,
) -> Result<PreparedContext, String> {
    let mut grids = Vec::with_capacity(context.faces);
    for solid in solids(vmf) {
        budget.consume(solid.sides.len())?;
        let geometry =
            BrushGeometry::from_solid(solid).map_err(|error| bounded(&error.to_string()))?;
        for side in solid
            .sides
            .iter()
            .filter(|side| side.displacement.is_some())
        {
            let face = geometry
                .faces
                .iter()
                .find(|face| solid.sides[face.side].id == side.id)
                .ok_or("Instance terrain has no brush surface")?;
            let info = side.displacement.as_ref().unwrap();
            let mesh = native::stored_mesh(face, info).map_err(|error| bounded(&error))?;
            budget.consume(3 * mesh.positions.len())?;
            grids.push(Grid {
                face: FaceId {
                    solid: solid.id,
                    side: side.id,
                },
                mesh,
                angle: smoothing::angle(info)?,
                triangles: None,
            });
        }
    }
    let views = grid_views(&grids);
    let (links, neighbors::NativeConnections { corners, .. }) =
        neighbors::native_neighborhood(&views, &mut |amount| budget.consume(amount))?;
    let (patches, _) = lod::prepare(&views, &links.pairs, &mut |amount| budget.consume(amount))?;
    drop(views);
    for (grid, patch) in grids.iter_mut().zip(patches) {
        if let Some(patch) = patch {
            grid.mesh.positions = patch.positions;
            grid.triangles = Some(patch.indices);
        }
    }
    Ok(PreparedContext {
        grids,
        links,
        corners,
    })
}

fn prepare_normals(
    grids: &[Grid],
    links: &neighbors::Neighbors,
    corners: &[[DisplacementCorner; 4]],
    budget: &mut Budget<'_>,
) -> Result<Vec<Vec<[f64; 3]>>, String> {
    let angles = grids.iter().map(|grid| grid.angle).collect::<Vec<_>>();
    let views = grid_views(grids);
    neighbors::vertex_normals_with_corners(&views, &links.pairs, corners, &angles, &mut |amount| {
        budget.consume(amount)
    })
}

pub(super) fn prepare(
    prepared: &PreparedInstances<'_>,
    original: &Vmf,
    control: &compiler::Control,
    report: &mut compiler::Report,
) -> Result<Prepared, String> {
    let generated = prepared
        .generated_brushes()
        .flat_map(|brush| {
            brush
                .solid
                .sides
                .iter()
                .filter(|side| side.displacement.is_some())
                .map(move |side| FaceId {
                    solid: brush.solid.id,
                    side: side.id,
                })
        })
        .collect::<BTreeSet<_>>();
    if generated.is_empty() {
        return Ok(Prepared::default());
    }
    let vmf = prepared.vmf();
    let mut budget = Budget { control, work: 0 };
    let expanded = preflight(vmf, &mut budget)?;
    let ordinary = preflight(original, &mut budget)?;
    if expanded
        .scratch_bytes
        .checked_add(ordinary.scratch_bytes)
        .and_then(|bytes| bytes.checked_add(ordinary.witness_bytes))
        .and_then(|bytes| bytes.checked_add(AUXILIARY_BYTES))
        .is_none_or(|bytes| bytes > references::MAX_CPU_BYTES)
    {
        return Err("Instance terrain comparison exceeds the 64 MiB CPU budget".into());
    }
    let PreparedContext {
        grids,
        links,
        corners,
    } = prepare_context(vmf, &expanded, &mut budget)?;
    let normals = prepare_normals(&grids, &links, &corners, &mut budget)?;
    let mut parents = BTreeMap::new();
    if ordinary.faces > 0 {
        let baseline = prepare_context(original, &ordinary, &mut budget)?;
        let baseline_normals = prepare_normals(
            &baseline.grids,
            &baseline.links,
            &baseline.corners,
            &mut budget,
        )?;
        parents = baseline
            .grids
            .into_iter()
            .zip(baseline_normals)
            .map(|(grid, normals)| (grid.face, (grid, normals)))
            .collect::<BTreeMap<_, _>>();
        if parents.len() != ordinary.faces {
            return Err("Instance terrain requires a complete, unique parent baseline".into());
        }
    }
    if links.ambiguous + links.mismatched != 0 {
        report.diagnostics.push(compiler::Diagnostic::warning(format!("Terrain shared edges left unlinked: {} ambiguous, {} mismatched surfaces. Native full/half edges require matching common samples; other partial spans are not connected", links.ambiguous, links.mismatched), None, None));
    }
    let mut surfaces = BTreeMap::new();
    let mut parent_normals = BTreeMap::new();
    for (grid, normals) in grids.into_iter().zip(normals) {
        budget.consume(grid.mesh.positions.len())?;
        let face = grid.face;
        if !generated.contains(&face) {
            let (baseline, baseline_normals) = parents
                .remove(&face)
                .ok_or("Instance terrain ordinary parent surface is missing")?;
            if grid.mesh.size != baseline.mesh.size || normals.len() != baseline_normals.len() {
                return Err("Instance terrain parent grid has an incomplete baseline".into());
            }
            budget.consume(4 * grid.mesh.positions.len())?;
            let geometry_changed = !grid.same_surface(&baseline);
            if !geometry_changed
                && normals
                    .iter()
                    .zip(baseline_normals)
                    .all(|(a, b)| DVec3::from_array(*a).as_vec3() == DVec3::from_array(b).as_vec3())
            {
                continue;
            }
            budget.consume(8 * grid.mesh.positions.len())?;
            let joined = geometry_changed.then(|| {
                let (mesh, triangles) = grid.into_surface();
                JoinedSurface {
                    positions: mesh.positions,
                    triangles,
                }
            });
            let replacement = TerrainOverride {
                positions: baseline
                    .mesh
                    .positions
                    .iter()
                    .map(|point| point.as_vec3().to_array())
                    .collect(),
                triangles: baseline.mesh.triangles().collect(),
                normals,
                joined,
            };
            replacement
                .validate(&baseline.mesh)
                .map_err(|error| format!("Parent terrain side {} {error}", face.side))?;
            parent_normals.insert(face, replacement);
            continue;
        }
        let (mesh, triangles) = grid.into_surface();
        let mut edges = BTreeSet::new();
        for &[a, b, c] in &triangles {
            budget.consume(1)?;
            for (a, b) in [(a, b), (b, c), (c, a)] {
                edges.insert([a.min(b), a.max(b)]);
            }
        }
        surfaces.insert(
            face,
            Surface {
                draw: references::Terrain {
                    mesh,
                    normals,
                    triangles,
                },
                edges: edges.into_iter().collect(),
            },
        );
    }
    if !parents.is_empty() || surfaces.len() != generated.len() {
        return Err("Instance terrain has no complete prepared surface".into());
    }
    let bytes = surfaces.values().map(Surface::bytes).sum::<usize>();
    if normal_bytes(&parent_normals)
        .and_then(|normals| bytes.checked_add(normals))
        .and_then(|bytes| bytes.checked_add(AUXILIARY_BYTES))
        .is_none_or(|bytes| bytes > references::MAX_CPU_BYTES)
    {
        return Err("Instance terrain exceeds the retained CPU capacity budget".into());
    }
    Ok(Prepared {
        surfaces,
        parent_normals,
    })
}
