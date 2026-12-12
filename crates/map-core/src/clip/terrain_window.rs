use super::{
    ClipOptions, ClipResult, MAX_TERRAIN_PATCHES, MAX_TERRAIN_SOURCES, PlannedCut,
    TerrainBlendMode, TerrainBudget, TerrainCutPlane, TerrainMode, TerrainReplacement,
    certify_terrain, check_source_topology, geometry, install, invalid, plane_points, source_error,
    sources, validate_terrain_context,
};
use crate::displacement::{flat_clip, grid_clip};
use crate::{DisplacementMesh, EditError, ObjectId, Plane, Transaction};
use glam::DVec3;

#[derive(Clone, Copy)]
pub struct TerrainWindow {
    start: [usize; 2],
    end: [usize; 2],
    pub(crate) stride: usize,
}

impl TerrainWindow {
    pub(crate) fn all_cells(size: usize) -> Self {
        Self {
            start: [0; 2],
            end: [size - 1; 2],
            stride: 1,
        }
    }

    pub(crate) fn checked(
        mesh: &DisplacementMesh,
        planes: &[Plane],
        mode: TerrainMode,
        work: &mut grid_clip::Work,
    ) -> Result<Self, EditError> {
        work.consume(5 * planes.len() * mesh.positions.len())
            .map_err(invalid)?;
        let window = Self::from_planes(mesh, planes)
            .map(|window| window.for_mode(mode))
            .filter(|window| window.mode() == mode)
            .ok_or_else(|| {
                invalid(
                    "Terrain window requires exact original grid lines and a matching tile layout",
                )
            })?;
        if window.count() > MAX_TERRAIN_PATCHES {
            return Err(invalid(format!(
                "Terrain window needs {} pieces, above the {MAX_TERRAIN_PATCHES} patch limit",
                window.count()
            )));
        }
        Ok(window)
    }

    pub fn from_planes(mesh: &DisplacementMesh, planes: &[Plane]) -> Option<Self> {
        if !(1..=4).contains(&planes.len())
            || !matches!(mesh.size, 5 | 9 | 17)
            || mesh.positions.len() != mesh.size * mesh.size
        {
            return None;
        }
        let mut start = [0; 2];
        let mut end = [mesh.size - 1; 2];
        for &plane in planes {
            if ![DVec3::X, DVec3::Y].contains(&plane.normal.abs()) || !plane.dist.is_finite() {
                return None;
            }
            if mesh.positions.iter().all(|&p| plane.distance_to(p) <= 0.0) {
                continue;
            }
            let (axis, index, first_back) = [true, false].into_iter().find_map(|rows| {
                (1..mesh.size - 1).find_map(|index| {
                    let at = |i| {
                        if rows {
                            index * mesh.size + i
                        } else {
                            i * mesh.size + index
                        }
                    };
                    if !(0..mesh.size).all(|i| plane.distance_to(mesh.positions[at(i)]) == 0.0) {
                        return None;
                    }
                    grid_clip::grid_line(&mesh.positions, mesh.size, plane, rows, index)
                        .map(|back| (usize::from(!rows), index, back))
                })
            })?;
            if first_back {
                end[axis] = end[axis].min(index);
            } else {
                start[axis] = start[axis].max(index);
            }
        }
        let rows = end[0].checked_sub(start[0])?;
        let columns = end[1].checked_sub(start[1])?;
        if rows == 0 || columns == 0 || (rows == mesh.size - 1 && columns == mesh.size - 1) {
            return None;
        }
        // A native 2×2 triangle fan must keep its original centre.
        let aligned = start.iter().all(|index| index.is_multiple_of(2));
        let stride = [8, 4, 2, 1].into_iter().find(|&size| {
            (size < 4 || aligned) && rows.is_multiple_of(size) && columns.is_multiple_of(size)
        })?;
        Some(Self { start, end, stride })
    }

    pub fn prefers_flat(
        self,
        mesh: &DisplacementMesh,
        info: &source_formats::vmf::DispInfo,
        has_secondary_surface: bool,
    ) -> Result<bool, EditError> {
        flat_clip::compact_sheet(
            mesh,
            info,
            self.count() <= MAX_TERRAIN_PATCHES,
            has_secondary_surface,
        )
    }

    pub fn mode(self) -> TerrainMode {
        if self.stride >= 4 {
            TerrainMode::Grid
        } else {
            TerrainMode::Cells
        }
    }

    pub fn for_mode(mut self, mode: TerrainMode) -> Self {
        if mode == TerrainMode::Cells {
            self.stride = self.stride.min(2);
        }
        self
    }

    pub fn power(self) -> u32 {
        self.stride.max(4).ilog2()
    }

    pub fn count(self) -> usize {
        (self.end[0] - self.start[0]) * (self.end[1] - self.start[1]) / self.stride.pow(2)
    }

    pub(crate) fn origins(self) -> impl Iterator<Item = (usize, usize)> {
        (self.start[0]..self.end[0])
            .step_by(self.stride)
            .flat_map(move |row| {
                (self.start[1]..self.end[1])
                    .step_by(self.stride)
                    .map(move |column| (row, column))
            })
    }
}

pub fn clip_terrain_window(
    tx: &mut Transaction,
    ids: &[ObjectId],
    planes: &[Plane],
    material: &str,
    options: ClipOptions<'_>,
) -> Result<ClipResult, EditError> {
    if material.trim().is_empty()
        || !(1..=4).contains(&planes.len())
        || options.partition_neighbors
        || options.blend_mode != TerrainBlendMode::Exact
    {
        return Err(invalid(
            "Terrain windows require one to four planes, a cut material and exact fields without neighbor partitioning",
        ));
    }
    validate_terrain_context(options.terrain_context)?;
    let sources = sources(tx.document(), ids)?;
    if sources.is_empty() || sources.len() > MAX_TERRAIN_SOURCES {
        return Err(invalid(
            "Terrain windows require a bounded selection of displaced brushes",
        ));
    }
    let mut context = grid_clip::Context::new(options.terrain_context);
    check_source_topology(
        options.terrain_context.unwrap_or(tx.vmf()),
        &sources,
        &mut context.work,
    )?;
    let mut budget = TerrainBudget::default();
    let mut plans = Vec::with_capacity(sources.len());
    for source in &sources {
        let solid = source.solid;
        let shape = geometry(solid).map_err(|error| source_error(solid.id, error))?;
        let plan = match options.terrain_mode {
            TerrainMode::Grid => {
                grid_clip::plan_window(tx.document(), solid, &shape, planes, material, &mut context)
                    .map(Into::into)
            }
            TerrainMode::Cells => flat_clip::cells::plan_window(
                tx.document(),
                solid,
                &shape,
                planes,
                flat_clip::PartitionRequest {
                    material,
                    textures: options.textures,
                    blend_mode: options.blend_mode,
                },
                &mut context,
            ),
            _ => return Err(invalid("Terrain windows require Grid or Cells mode")),
        }
        .map_err(|error| source_error(solid.id, error))?;
        plan.validate_blend(options.blend_mode)?;
        budget.add(tx.document(), options.terrain_context, solid, &plan)?;
        plans.push(plan);
    }
    // The exterior is the union of the opposite half-spaces.
    let removed = planes
        .iter()
        .map(|plane| {
            let outside = Plane {
                normal: -plane.normal,
                dist: -plane.dist,
            };
            vec![TerrainCutPlane {
                plane: outside,
                source: None,
                support: plane_points(outside),
            }]
        })
        .collect::<Vec<_>>();
    let replacements = plans
        .iter()
        .map(|plan| TerrainReplacement {
            subtract: true,
            changed: true,
            source: plan.source,
            source_power: plan.source_power,
            parts: &plan.parts,
            children: plan.children.as_deref(),
            window_fields: plan.window_fields.as_ref(),
            cut: None,
            mask: None,
        })
        .collect::<Vec<_>>();
    let verified = certify_terrain(
        tx.document(),
        &replacements,
        &options,
        &mut context,
        Some(&removed),
    )?;
    if verified.len() != plans.len() {
        return Err(invalid("Terrain window verification lost a source"));
    }
    let mut cuts = Vec::with_capacity(plans.len());
    for ((source, plan), (neighbors, links, _)) in sources.iter().zip(plans).zip(verified) {
        let mut cut = PlannedCut::terrain(source, plan, false);
        let terrain = cut.terrain.as_mut().unwrap();
        terrain.verified_neighbors = neighbors;
        terrain.preserved_links = links;
        cuts.push(cut);
    }
    install(tx, cuts, Vec::new())
}
