use super::{
    ClipOptions, ClipResult, MAX_TERRAIN_PATCHES, MAX_TERRAIN_SOURCES, PlannedCut,
    TerrainBlendMode, TerrainBudget, TerrainCutPlane, TerrainMode, TerrainReplacement,
    certify_terrain, check_source_topology, geometry, install, invalid, plane_points, source_error,
    sources, validate_terrain_context,
};
use crate::compile_region::{Bounds, MAX_ACTIVE, outside};
use crate::displacement::{flat_clip, grid_clip, native, neighbors};
use crate::{BrushGeometry, DisplacementMesh, EditError, ObjectId, Plane, Transaction};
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

    fn checked(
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

#[derive(Clone, Copy)]
pub(crate) enum TerrainWindows<'a> {
    Single(&'a [Plane]),
    Separated(&'a [Bounds]),
}

impl TerrainWindows<'_> {
    pub(crate) fn checked(
        self,
        mesh: &DisplacementMesh,
        geometry: &BrushGeometry,
        mode: TerrainMode,
        work: &mut grid_clip::Work,
    ) -> Result<Vec<TerrainWindow>, EditError> {
        let bounds = match self {
            Self::Single(planes) => {
                return Ok(vec![TerrainWindow::checked(mesh, planes, mode, work)?]);
            }
            Self::Separated(bounds) => bounds,
        };
        work.consume(mesh.positions.len() + bounds.len().pow(2))
            .map_err(invalid)?;
        let (mut bottom, mut top) = (geometry.mins.z, geometry.maxs.z);
        for (&point, &base) in mesh.positions.iter().zip(&mesh.base_positions) {
            if point.x != base.x || point.y != base.y {
                return Err(invalid(
                    "Separated terrain windows require vertical offsets",
                ));
            }
            bottom = bottom.min(point.z);
            top = top.max(point.z);
        }
        let mut windows = Vec::with_capacity(bounds.len());
        let mut previous = Vec::with_capacity(bounds.len());
        let mut count = 0;
        for &area in bounds {
            if !area.mins.cmplt(area.maxs).all()
                || area.mins.z != bottom
                || area.maxs.z != top
                || (0..2).any(|axis| {
                    area.mins[axis] < geometry.mins[axis] || area.maxs[axis] > geometry.maxs[axis]
                })
            {
                return Err(invalid(
                    "Separated terrain windows must be lateral intersections keeping the complete brush and grid height",
                ));
            }
            let stored = neighbors::native_bounds(
                &[area.mins, area.maxs].map(|p| native::stored_vertex(p).as_vec3()),
            );
            if previous
                .iter()
                .any(|&other| neighbors::native_bounds_touch(other, stored))
            {
                return Err(invalid(
                    "Separated terrain windows need clearance at native precision",
                ));
            }
            previous.push(stored);
            let window = TerrainWindow::checked(mesh, &area.planes()[..4], mode, work)?;
            count += window.count();
            if count > MAX_TERRAIN_PATCHES {
                return Err(invalid(format!(
                    "Terrain windows exceed the {MAX_TERRAIN_PATCHES} patch limit"
                )));
            }
            windows.push(window);
        }
        Ok(windows)
    }

    fn removed(self, geometry: &BrushGeometry) -> Vec<Vec<TerrainCutPlane>> {
        let cutter = |plane| TerrainCutPlane {
            plane,
            source: None,
            support: plane_points(plane),
        };
        match self {
            Self::Single(planes) => planes
                .iter()
                .map(|plane| {
                    vec![cutter(Plane {
                        normal: -plane.normal,
                        dist: -plane.dist,
                    })]
                })
                .collect(),
            Self::Separated(windows) => {
                let domain = Bounds {
                    mins: geometry.mins,
                    maxs: geometry.maxs,
                };
                let mut removed = Vec::new();
                // Only internal slab planes cut this source. The outermost slabs extend to infinity.
                outside(domain, windows, &mut |gap| {
                    removed.push(
                        gap.planes()
                            .into_iter()
                            .zip(domain.planes())
                            .take(4)
                            .filter(|(plane, boundary)| plane != boundary)
                            .map(|(plane, _)| cutter(plane))
                            .collect(),
                    );
                    true
                });
                removed
            }
        }
    }
}

pub fn clip_terrain_window(
    tx: &mut Transaction,
    ids: &[ObjectId],
    planes: &[Plane],
    material: &str,
    options: ClipOptions<'_>,
) -> Result<ClipResult, EditError> {
    clip_windows(tx, ids, TerrainWindows::Single(planes), material, options)
}

pub fn clip_terrain_windows(
    tx: &mut Transaction,
    id: ObjectId,
    windows: &[Bounds],
    material: &str,
    options: ClipOptions<'_>,
) -> Result<ClipResult, EditError> {
    if !(2..=MAX_ACTIVE).contains(&windows.len())
        || !matches!(id, ObjectId::Solid(solid) if native::terrain_source_is_visible(tx.vmf(), solid))
    {
        return Err(invalid(format!(
            "Separated terrain windows require one visible brush and 2 to {MAX_ACTIVE} windows"
        )));
    }
    clip_windows(
        tx,
        &[id],
        TerrainWindows::Separated(windows),
        material,
        options,
    )
}

fn clip_windows(
    tx: &mut Transaction,
    ids: &[ObjectId],
    windows: TerrainWindows<'_>,
    material: &str,
    options: ClipOptions<'_>,
) -> Result<ClipResult, EditError> {
    if material.trim().is_empty()
        || matches!(windows, TerrainWindows::Single(planes) if !(1..=4).contains(&planes.len()))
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
    let mut removed = Vec::new();
    for source in &sources {
        let solid = source.solid;
        let shape = geometry(solid).map_err(|error| source_error(solid.id, error))?;
        let plan = match options.terrain_mode {
            TerrainMode::Grid => grid_clip::plan_window(
                tx.document(),
                solid,
                &shape,
                windows,
                material,
                &mut context,
            )
            .map(Into::into),
            TerrainMode::Cells => flat_clip::cells::plan_window(
                tx.document(),
                solid,
                &shape,
                windows,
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
        if plans.is_empty() {
            removed = windows.removed(&shape);
        }
        plans.push(plan);
    }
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
        if matches!(windows, TerrainWindows::Separated(_)) && (neighbors != 0 || links != 0) {
            return Err(invalid(
                "Separated terrain windows require an isolated displacement",
            ));
        }
        let mut cut = PlannedCut::terrain(source, plan, false);
        let terrain = cut.terrain.as_mut().unwrap();
        terrain.verified_neighbors = neighbors;
        terrain.preserved_links = links;
        cuts.push(cut);
    }
    install(tx, cuts, Vec::new())
}
