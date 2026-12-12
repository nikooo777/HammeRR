use std::collections::BTreeMap;

use super::{
    ClipOptions, ClipResult, MAX_TERRAIN_PATCHES, MAX_TERRAIN_SOURCES, PlannedCut,
    TerrainBlendMode, TerrainBudget, TerrainCutPlane, TerrainMode, TerrainReplacement,
    certify_terrain_with_clearance, check_source_topology, geometry, install, invalid,
    plane_points, source_error, sources, validate_terrain_context,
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
    pub fn base_extents(&[a, b, c, d]: &[DVec3; 4]) -> [DVec3; 2] {
        [a.min(b).min(c).min(d), a.max(b).max(c).max(d)]
    }

    fn rectangular(points: &[DVec3; 4], [min, max]: [DVec3; 2], axis: usize) -> bool {
        let [u, v] = crate::plane::tangent_axes(axis);
        min[u] < max[u]
            && min[v] < max[v]
            && [min[u], max[u]].into_iter().all(|x| {
                [min[v], max[v]]
                    .into_iter()
                    .all(|y| points.iter().any(|p| p[u] == x && p[v] == y))
            })
    }

    pub fn projected_rectangle(points: &[DVec3], normal_axis: usize) -> Option<[DVec3; 2]> {
        if normal_axis >= 3 {
            return None;
        }
        let points = points.try_into().ok()?;
        let bounds = Self::base_extents(points);
        Self::rectangular(points, bounds, normal_axis).then_some(bounds)
    }

    pub fn window_axis(mesh: &DisplacementMesh) -> Option<usize> {
        if !matches!(mesh.size, 5 | 9 | 17) || mesh.base_positions.len() != mesh.size * mesh.size {
            return None;
        }
        let last = mesh.size - 1;
        let corners = [0, last * mesh.size, mesh.size * mesh.size - 1, last]
            .map(|index| mesh.base_positions[index]);
        let bounds = Self::base_extents(&corners);
        [2, 0, 1]
            .into_iter()
            .find(|&axis| Self::rectangular(&corners, bounds, axis) && mesh.offsets_along(axis))
    }

    fn plane_axis(plane: Plane) -> Option<usize> {
        if !plane.dist.is_finite() {
            return None;
        }
        [DVec3::X, DVec3::Y, DVec3::Z]
            .into_iter()
            .position(|normal| plane.normal.abs() == normal)
    }

    pub fn axis_cut([min, max]: [DVec3; 2], plane: Plane) -> Result<(usize, f64), &'static str> {
        let axis =
            Self::plane_axis(plane).ok_or("each cut needs a finite axis-aligned boundary")?;
        let coordinate = plane.normal[axis] * plane.dist;
        if coordinate <= min[axis] || coordinate >= max[axis] {
            return Err("each cut must cross the terrain base");
        }
        if native::stored_vertex(DVec3::splat(coordinate)).x != coordinate {
            return Err("the crossing coordinate must survive native vertex storage exactly");
        }
        Ok((axis, coordinate))
    }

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
            Self::plane_axis(plane)?;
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
    Rectangles(&'a [Bounds]),
}

impl TerrainWindows<'_> {
    pub(crate) fn checked(
        self,
        mesh: &DisplacementMesh,
        geometry: &BrushGeometry,
        mode: TerrainMode,
        work: &mut grid_clip::Work,
    ) -> Result<(Vec<TerrainWindow>, Option<usize>), EditError> {
        let bounds = match self {
            Self::Single(planes) => {
                let window = TerrainWindow::checked(mesh, planes, mode, work)?;
                work.consume(3 * mesh.positions.len()).map_err(invalid)?;
                let depth = TerrainWindow::window_axis(mesh)
                    .filter(|&axis| planes.iter().all(|plane| plane.normal[axis] == 0.0));
                return Ok((vec![window], depth));
            }
            Self::Rectangles(bounds) => bounds,
        };
        let (source, depth) = Self::source_bounds(mesh, geometry, work)?;
        Self::check_bounds(bounds, source, depth, work)?;
        let mut windows = Vec::with_capacity(bounds.len());
        let mut count = 0;
        for &area in bounds {
            let planes = interior_planes(area, source).collect::<Vec<_>>();
            let window = TerrainWindow::checked(mesh, &planes, mode, work)?;
            count += window.count();
            if count > MAX_TERRAIN_PATCHES {
                return Err(invalid(format!(
                    "Terrain windows exceed the {MAX_TERRAIN_PATCHES} patch limit"
                )));
            }
            windows.push(window);
        }
        Ok((windows, Some(depth)))
    }

    fn source_bounds(
        mesh: &DisplacementMesh,
        geometry: &BrushGeometry,
        work: &mut grid_clip::Work,
    ) -> Result<(Bounds, usize), EditError> {
        work.consume(4 * mesh.positions.len()).map_err(invalid)?;
        let depth = TerrainWindow::window_axis(mesh).ok_or_else(|| {
            invalid("Terrain windows require a rectangular projection with offsets along its depth axis")
        })?;
        let mut source = Bounds {
            mins: geometry.mins,
            maxs: geometry.maxs,
        };
        for point in &mesh.positions {
            source.mins[depth] = source.mins[depth].min(point[depth]);
            source.maxs[depth] = source.maxs[depth].max(point[depth]);
        }
        Ok((source, depth))
    }

    fn check_bounds(
        bounds: &[Bounds],
        source: Bounds,
        depth: usize,
        work: &mut grid_clip::Work,
    ) -> Result<(), EditError> {
        work.consume(bounds.len().pow(2)).map_err(invalid)?;
        let mut previous = Vec::with_capacity(bounds.len());
        for &area in bounds {
            if !area.mins.cmplt(area.maxs).all()
                || area.mins[depth] != source.mins[depth]
                || area.maxs[depth] != source.maxs[depth]
                || !source.contains(area.mins)
                || !source.contains(area.maxs)
            {
                return Err(invalid(
                    "Terrain windows must keep the full depth of the brush and displaced grid",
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
        }
        Ok(())
    }

    pub(crate) fn fragment_cuts(
        self,
        mesh: &DisplacementMesh,
        face: &crate::Face,
        geometry: &BrushGeometry,
        work: &mut grid_clip::Work,
    ) -> Result<(Vec<Vec<TerrainCutPlane>>, usize), EditError> {
        let (source, depth) = Self::source_bounds(mesh, geometry, work)?;
        let base = TerrainWindow::projected_rectangle(&face.vertices, depth).ok_or_else(|| {
            invalid("Terrain fragment windows require a rectangular base projection")
        })?;
        let check = |plane| {
            let (axis, coordinate) = TerrainWindow::axis_cut(base, plane).map_err(invalid)?;
            if axis == depth || face.plane.normal[depth] == 0.0 {
                return Err(invalid(
                    "Terrain fragment windows must keep the full depth of the brush and grid",
                ));
            }
            Ok((axis, coordinate))
        };
        let mut retained = Vec::new();
        match self {
            Self::Single(planes) => {
                let mut area = source;
                for (index, &plane) in planes.iter().enumerate() {
                    if planes[..index]
                        .iter()
                        .any(|other| other.normal == plane.normal)
                    {
                        return Err(invalid(
                            "Terrain fragment windows require distinct boundary planes",
                        ));
                    }
                    let (axis, coordinate) = check(plane)?;
                    if plane.normal[axis] < 0.0 {
                        area.mins[axis] = coordinate;
                    } else {
                        area.maxs[axis] = coordinate;
                    }
                }
                Self::check_bounds(&[area], source, depth, work)?;
                retained.push(planes.iter().copied().map(cutter).collect());
            }
            Self::Rectangles(bounds) => {
                Self::check_bounds(bounds, source, depth, work)?;
                for &area in bounds {
                    let mut cuts = Vec::new();
                    for plane in interior_planes(area, source) {
                        check(plane)?;
                        cuts.push(cutter(plane));
                    }
                    retained.push(cuts);
                }
            }
        }
        Ok((retained, depth))
    }

    fn removed(self, geometry: &BrushGeometry) -> Vec<Vec<TerrainCutPlane>> {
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
            Self::Rectangles(windows) => {
                let domain = Bounds {
                    mins: geometry.mins,
                    maxs: geometry.maxs,
                };
                let mut removed = Vec::new();
                // Only internal slab planes cut this source. The outermost slabs extend to infinity.
                outside(domain, windows, &mut |gap| {
                    removed.push(interior_planes(gap, domain).map(cutter).collect());
                    true
                });
                removed
            }
        }
    }
}

fn interior_planes(area: Bounds, domain: Bounds) -> impl Iterator<Item = Plane> {
    area.planes()
        .into_iter()
        .zip(domain.planes())
        .filter_map(|(plane, outer)| (plane != outer).then_some(plane))
}

fn cutter(plane: Plane) -> TerrainCutPlane {
    TerrainCutPlane {
        plane,
        source: None,
        support: plane_points(plane),
    }
}

pub fn clip_terrain_window(
    tx: &mut Transaction,
    ids: &[ObjectId],
    planes: &[Plane],
    material: &str,
    options: ClipOptions<'_>,
) -> Result<ClipResult, EditError> {
    if !(1..=4).contains(&planes.len())
        || planes
            .iter()
            .any(|&plane| TerrainWindow::plane_axis(plane).is_none())
    {
        return Err(invalid(
            "Terrain windows require one to four finite axis-aligned planes",
        ));
    }
    if options.terrain_mode == TerrainMode::Fragments
        && (planes.len() < 2
            || !matches!(ids, [ObjectId::Solid(id)] if native::terrain_source_is_visible(tx.vmf(), *id)))
    {
        return Err(invalid(
            "Terrain fragment windows require one visible brush and two to four axis-aligned cuts",
        ));
    }
    clip_windows(
        tx,
        ids,
        |_| TerrainWindows::Single(planes),
        material,
        options,
    )
}

pub fn clip_terrain_windows(
    tx: &mut Transaction,
    windows: &BTreeMap<u32, Vec<Bounds>>,
    material: &str,
    options: ClipOptions<'_>,
) -> Result<ClipResult, EditError> {
    if !(1..=MAX_TERRAIN_SOURCES).contains(&windows.len())
        || windows.iter().any(|(&id, areas)| {
            !(1..=MAX_ACTIVE).contains(&areas.len())
                || !native::terrain_source_is_visible(tx.vmf(), id)
        })
    {
        return Err(invalid(format!(
            "Use up to {MAX_TERRAIN_SOURCES} visible terrain brushes and 1 to {MAX_ACTIVE} rectangles per brush"
        )));
    }
    let ids = windows
        .keys()
        .copied()
        .map(ObjectId::Solid)
        .collect::<Vec<_>>();
    clip_windows(
        tx,
        &ids,
        |id| TerrainWindows::Rectangles(&windows[&id]),
        material,
        options,
    )
}

fn clip_windows<'a>(
    tx: &mut Transaction,
    ids: &[ObjectId],
    selection: impl Fn(u32) -> TerrainWindows<'a>,
    material: &str,
    options: ClipOptions<'_>,
) -> Result<ClipResult, EditError> {
    if material.trim().is_empty()
        || options.partition_neighbors
        || options.blend_mode != TerrainBlendMode::Exact
    {
        return Err(invalid(
            "Terrain windows require a cut material and exact fields without neighbor partitioning",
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
        let windows = selection(solid.id);
        let shape = geometry(solid).map_err(|error| source_error(solid.id, error))?;
        let request = flat_clip::PartitionRequest {
            material,
            textures: options.textures,
            blend_mode: options.blend_mode,
        };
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
                request,
                &mut context,
            ),
            TerrainMode::Fragments => flat_clip::fragments::plan_window(
                tx.document(),
                solid,
                &shape,
                windows,
                request,
                &mut context,
            ),
            TerrainMode::Flat => {
                return Err(invalid(
                    "Terrain windows require Grid, Cells or Fragments mode",
                ));
            }
        }
        .map_err(|error| source_error(solid.id, error))?;
        plan.validate_blend(options.blend_mode)?;
        budget.add(tx.document(), options.terrain_context, solid, &plan)?;
        let removed = windows.removed(&shape);
        if removed.is_empty() {
            return Err(source_error(
                solid.id,
                invalid("Terrain window must cut the source"),
            ));
        }
        plans.push((plan, removed));
    }
    let replacements = plans
        .iter()
        .map(|(plan, removed)| TerrainReplacement {
            removed: Some(removed),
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
    let (verified, clears_unselected) =
        certify_terrain_with_clearance(tx.document(), &replacements, &options, &mut context)?;
    if verified.len() != plans.len() {
        return Err(invalid("Terrain window verification lost a source"));
    }
    let mut cuts = Vec::with_capacity(plans.len());
    for ((source, (plan, _)), (neighbors, links, _)) in sources.iter().zip(plans).zip(verified) {
        if (options.terrain_mode == TerrainMode::Fragments
            || matches!(selection(source.solid.id), TerrainWindows::Rectangles(_)))
            && ((neighbors != 0 && !clears_unselected) || links >= sources.len())
        {
            return Err(source_error(
                source.solid.id,
                invalid("Terrain windows must keep links only to the selected terrain"),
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
