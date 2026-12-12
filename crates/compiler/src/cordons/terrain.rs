use std::collections::{BTreeMap, BTreeSet};

use glam::{DVec3, Vec3};
use map_core::{
    BrushGeometry, Document, Face, ObjectId, Plane,
    clip::{self, Keep, TerrainMode},
    compile_region::{Bounds, Scope},
    displacement::{native, neighbors},
    surface::FaceId,
};
use source_formats::{
    bsp,
    vmf::{DispInfo, Entity, Solid, Vmf},
};

use crate::{Control, materials::Materials};

use super::{MAX_SIDES_PER_BRUSH, SHELL_MATERIAL, Selection, TerrainSideAliases};

const MAX_BASE_WORK: usize = 16_000_000;

pub(super) struct Cut<'a> {
    pub solid: &'a Solid,
    face: FaceId,
    base_bounds: [Vec3; 2],
    base_extents: [DVec3; 2],
    isolated: bool,
    steps: Vec<Step>,
    source_power: u32,
    layout: Layout,
    tiles: Option<Layout>,
    windows: Vec<Window>,
}

struct Window {
    bounds: Bounds,
    grid: Option<clip::TerrainWindow>,
}

impl Window {
    fn mode<'a>(windows: impl Iterator<Item = &'a Self>) -> TerrainMode {
        let mut mode = TerrainMode::Grid;
        for window in windows {
            let Some(grid) = window.grid else {
                return TerrainMode::Fragments;
            };
            if grid.mode() == TerrainMode::Cells {
                mode = TerrainMode::Cells;
            }
        }
        mode
    }

    fn grid_for(&self, mode: TerrainMode) -> Option<clip::TerrainWindow> {
        self.grid.map(|area| area.for_mode(mode))
    }
}

struct Step {
    plane: Plane,
    bounds: Bounds,
}

#[derive(Clone, Copy)]
enum Coverage<'a> {
    Intermediate(Bounds),
    Region(&'a Scope),
}

pub(super) struct Pieces {
    pub solids: Vec<u32>,
    pub aliases: TerrainSideAliases,
}

pub(super) struct BatchCut<'a, 'source> {
    pub cut: &'a Cut<'source>,
    layout: Layout,
    expected_links: usize,
    whole_neighbor: Option<WholeNeighbor<'source>>,
    omitted: Vec<(FaceId, [Vec3; 2])>,
}

#[derive(Clone, Copy)]
struct WholeNeighbor<'a> {
    solid: &'a Solid,
    face: FaceId,
    base_bounds: [Vec3; 2],
    partition: Option<Layout>,
}

struct ExpectedPieces<'a> {
    face: FaceId,
    base_bounds: [Vec3; 2],
    power: u32,
    layout: Layout,
    partitioned: bool,
    links: usize,
    uncut: usize,
    omitted: &'a BTreeMap<FaceId, [Vec3; 2]>,
    coverage: Coverage<'a>,
    windows: &'a [Window],
}

#[derive(Clone, Copy)]
enum Layout {
    Grid {
        power_two: usize,
        power_three: usize,
    },
    Cells(usize),
    Fragments(usize),
    PlannedFragments,
    Window(clip::TerrainWindow),
    Flat(usize),
}

impl Layout {
    fn windows(windows: &[Window], mode: TerrainMode) -> Self {
        if mode == TerrainMode::Fragments {
            return Self::PlannedFragments;
        }
        if let [window] = windows {
            return Self::Window(window.grid_for(mode).unwrap());
        }
        let (mut power_two, mut power_three) = (0, 0);
        for window in windows {
            let area = window.grid_for(mode).unwrap();
            if area.power() == 3 {
                power_three += area.count();
            } else {
                power_two += area.count();
            }
        }
        if mode == TerrainMode::Cells {
            Self::Cells(power_two)
        } else {
            Self::Grid {
                power_two,
                power_three,
            }
        }
    }

    fn band(power: u32, retained: usize) -> Self {
        match (power, retained) {
            (3, 4) => Self::Grid {
                power_two: 2,
                power_three: 0,
            },
            (4, 8) => Self::Grid {
                power_two: 0,
                power_three: 2,
            },
            (4, 4) => Self::Grid {
                power_two: 4,
                power_three: 0,
            },
            (4, 12) => Self::Grid {
                power_two: 4,
                power_three: 2,
            },
            _ if retained << power <= clip::MAX_TERRAIN_PATCHES => Self::Cells(retained << power),
            _ => Self::Flat(1),
        }
    }

    fn mode(self) -> TerrainMode {
        match self {
            Self::Window(area) => area.mode(),
            Self::Grid { .. } => TerrainMode::Grid,
            Self::Cells(_) => TerrainMode::Cells,
            Self::Fragments(_) | Self::PlannedFragments => TerrainMode::Fragments,
            Self::Flat(_) => TerrainMode::Flat,
        }
    }

    fn counts(self, window_patches: usize) -> (usize, usize) {
        match self {
            Self::Grid {
                power_two,
                power_three,
            } => (power_two, power_three),
            Self::Window(area) if area.power() == 3 => (0, area.count()),
            Self::Window(area) => (area.count(), 0),
            Self::Cells(count) | Self::Fragments(count) | Self::Flat(count) => (count, 0),
            Self::PlannedFragments => (window_patches, 0),
        }
    }

    fn minimum_patches(self) -> usize {
        let (two, three) = self.counts(1);
        two + three
    }

    fn matches(self, cut: &clip::TerrainCut) -> bool {
        let (two, three) = self.counts(cut.faces.len());
        (1..=clip::MAX_TERRAIN_PATCHES).contains(&cut.faces.len())
            && cut.faces.len() == two + three
            && cut.face_powers.len() == cut.faces.len()
            && cut.face_powers.iter().filter(|&&power| power == 2).count() == two
            && cut.face_powers.iter().filter(|&&power| power == 3).count() == three
            && cut.vertices == two * 25 + three * 81
            && cut.triangles == two * 32 + three * 128
    }
}

impl<'a> Cut<'a> {
    pub(super) fn prepare(
        solid: &'a Solid,
        geometry: &BrushGeometry,
        [mins, maxs]: [DVec3; 2],
        scope: &Scope,
        materials: &mut Materials<'_>,
        control: &Control,
    ) -> Result<Self, String> {
        let unsupported = |reason: &str| {
            format!(
                "Terrain crosses a compile-region boundary (solid:{}): {reason}. Include the complete base and displaced grid or disable the region",
                solid.id
            )
        };
        control.checkpoint()?;
        let intersections = match scope.boxes() {
            [bounds] => vec![*bounds],
            _ => scope.rectangular_intersections(mins, maxs).ok_or_else(|| {
                unsupported(
                    "each connected terrain area must be a rectangular window with positive height",
                )
            })?,
        };
        let mut faces = geometry.faces.iter().filter_map(|face| {
            let side = &solid.sides[face.side];
            side.displacement.as_ref().map(|info| (face, side.id, info))
        });
        let Some((face, side, info)) = faces.next() else {
            return Err(unsupported("a cut requires one displacement per brush"));
        };
        if faces.next().is_some() || !(2..=4).contains(&info.power) {
            return Err(unsupported(
                "a cut requires one power-2, power-3 or power-4 displacement per brush",
            ));
        }
        let (base, mesh) = native::checked_mesh(face, info)?;
        let [base_min, base_max] = clip::TerrainWindow::base_extents(&base);
        let mut isolated = !clip::TerrainWindow::rectangular_xy(&base, [base_min, base_max])
            || face.plane.normal.z == 0.0
            || !mesh.offsets_are_vertical();

        let mut steps = Vec::new();
        let mut windows = Vec::with_capacity(intersections.len());
        for &bounds in &intersections {
            let begin = steps.len();
            let mut current = Bounds {
                mins: bounds.mins.min(mins),
                maxs: bounds.maxs.max(maxs),
            };
            for plane in bounds.planes() {
                if plane.distance_to(mins) <= 0.0 && plane.distance_to(maxs) <= 0.0 {
                    continue;
                }
                let (axis, coordinate) =
                    clip::TerrainWindow::lateral_cut([base_min, base_max], plane)
                        .map_err(unsupported)?;
                isolated |= face.plane.normal[axis] != 0.0;
                if isolated {
                    if intersections.len() != 1 || !steps.is_empty() {
                        return Err(unsupported(
                            "this terrain requires a single lateral cut and clearance from other terrain",
                        ));
                    }
                    if mesh
                        .positions
                        .iter()
                        .zip(&mesh.base_positions)
                        .any(|(point, base)| point[axis] != base[axis])
                    {
                        return Err(unsupported(
                            "terrain offsets must run parallel to the cut plane",
                        ));
                    }
                }
                if plane.normal[axis] < 0.0 {
                    current.mins[axis] = coordinate;
                } else {
                    current.maxs[axis] = coordinate;
                }
                steps.push(Step {
                    plane,
                    bounds: current,
                });
            }
            if steps.len() == begin {
                return Err(unsupported("a cut requires a crossing side boundary"));
            }
            let planes = steps[begin..]
                .iter()
                .map(|step| step.plane)
                .collect::<Vec<_>>();
            windows.push(Window {
                bounds: Bounds {
                    mins: bounds.mins.max(mins),
                    maxs: bounds.maxs.min(maxs),
                },
                grid: clip::TerrainWindow::from_planes(&mesh, &planes),
            });
        }
        let mut cut = Self {
            solid,
            face: FaceId {
                solid: solid.id,
                side,
            },
            base_bounds: native::stored_base_bounds(face)?,
            base_extents: [base_min, base_max],
            isolated,
            steps,
            source_power: info.power,
            layout: Layout::Flat(1),
            tiles: None,
            windows,
        };
        if cut.windows.len() > 1 {
            cut.layout = Layout::windows(&cut.windows, Window::mode(cut.windows.iter()));
            return Ok(cut);
        }
        let steps = &cut.steps;
        cut.tiles = cut.windows[0].grid.map(Layout::Window);
        cut.layout = match steps.as_slice() {
            [step] if isolated => {
                if let Some(Layout::Window(area)) = cut.tiles
                    && area.mode() == TerrainMode::Grid
                {
                    Layout::Window(area)
                } else {
                    let count = match step.plane.clip_behind_exact(&base).len() {
                        4 => 1,
                        n @ (3 | 5) => n,
                        _ => {
                            return Err(unsupported(
                                "the lateral cut must retain a convex terrain polygon",
                            ));
                        }
                    };
                    cut.tiles = Some(Layout::PlannedFragments);
                    Layout::Flat(count)
                }
            }
            [step] => {
                let plane = step.plane;
                let axis = usize::from(plane.normal.x == 0.0);
                let sign = plane.normal[axis];
                let cells = mesh.size - 1;
                let width = (base_max[axis] - base_min[axis]) / cells as f64;
                let edge = if sign < 0.0 {
                    base_max[axis]
                } else {
                    base_min[axis]
                };
                let line = |n: usize| sign * edge + n as f64 * width;
                let full = (1..cells).take_while(|&n| line(n) <= plane.dist).count();
                if full != 0 && line(full) == plane.dist {
                    Layout::band(info.power, full)
                } else {
                    // Four quarters per intact cell. The two cut triangles make fans of three and four.
                    cut.tiles = Some(Layout::Fragments(cells * (4 * full + 7)));
                    Layout::Flat(1)
                }
            }
            _ => {
                cut.tiles.get_or_insert(Layout::PlannedFragments);
                Layout::Flat(1)
            }
        };
        if matches!(cut.layout, Layout::Flat(_))
            && let Some(split) = cut.tiles
        {
            let material = materials.load(&solid.sides[face.side].material)?;
            if !clip::prefers_flat_terrain(
                &mesh,
                info,
                split.minimum_patches(),
                materials.get(material).surface_prop2.is_some(),
            )
            .map_err(|error| unsupported(&error.to_string()))?
            {
                cut.layout = split;
            }
        }
        Ok(cut)
    }

    fn shares_cut_contact(&self, other: &Self) -> bool {
        let [min, max] = self.base_extents;
        let [other_min, other_max] = other.base_extents;
        let touches = |axis: usize| max[axis] == other_min[axis] || other_max[axis] == min[axis];
        let matches = |axis: usize| min[axis] == other_min[axis] && max[axis] == other_max[axis];
        horizontal_integral(self.base_extents)
            && horizontal_integral(other.base_extents)
            && min.z == other_min.z
            && ((touches(0) && (matches(1) || touches(1))) || (touches(1) && matches(0)))
    }

    fn retains_contact(&self, other: &Self) -> bool {
        self.windows.iter().any(|a| {
            other
                .windows
                .iter()
                .any(|b| a.bounds.intersects(b.bounds.mins, b.bounds.maxs))
        })
    }

    fn shares_far_edge(&self, face: &Face, info: &DispInfo) -> bool {
        let [step] = self.steps.as_slice() else {
            return false;
        };
        let plane = step.plane;
        let compatible = match self.layout {
            Layout::Window(_) | Layout::PlannedFragments => false,
            Layout::Fragments(_) => info.power == 2 && self.source_power == 2,
            Layout::Flat(_) => (2..=4).contains(&info.power),
            Layout::Grid { .. } => (3..=4).contains(&info.power),
            Layout::Cells(_) => info.power == self.source_power && info.power <= 3,
        };
        if !compatible || !horizontal_integral(self.base_extents) {
            return false;
        }
        let Some([other_min, other_max]) = clip::TerrainWindow::projected_rectangle(&face.vertices)
            .filter(|&base| horizontal_integral(base))
        else {
            return false;
        };
        let axis = usize::from(plane.normal.x == 0.0);
        let tangent = 1 - axis;
        let [min, max] = self.base_extents;
        min.z == other_min.z
            && min[tangent] == other_min[tangent]
            && max[tangent] == other_max[tangent]
            && if plane.normal[axis] < 0.0 {
                max[axis] == other_min[axis]
            } else {
                min[axis] == other_max[axis]
            }
    }

    fn pieces(
        vmf: &Vmf,
        result: &clip::ClipResult,
        expected: ExpectedPieces<'_>,
        control: &Control,
    ) -> Result<Pieces, String> {
        let unexpected = || {
            format!(
                "Compile region terrain cut did not produce its exact pieces (solid:{})",
                expected.face.solid
            )
        };
        let terrain = result
            .terrain
            .iter()
            .find(|terrain| terrain.source == expected.face)
            .ok_or_else(unexpected)?;
        let cut = result
            .cuts
            .iter()
            .find(|cut| cut.source == expected.face.solid)
            .ok_or_else(unexpected)?;
        let [original, pieces @ ..] = terrain.faces.as_slice() else {
            return Err(unexpected());
        };
        if terrain.partitioned != expected.partitioned
            || terrain.source_power != expected.power
            || *original != expected.face
            || !cut
                .solids
                .iter()
                .copied()
                .eq(terrain.faces.iter().map(|face| face.solid))
            || result
                .side_mapping
                .get(&expected.face.side)
                .is_none_or(|sides| {
                    !sides
                        .iter()
                        .copied()
                        .eq(terrain.faces.iter().map(|face| face.side))
                })
            || pieces
                .iter()
                .any(|piece| piece.side == original.side || piece.solid == original.solid)
            || !expected.layout.matches(terrain)
        {
            return Err(unexpected());
        }
        let mut window_counts = vec![0; expected.windows.len()];
        for (&face, &power) in terrain.faces.iter().zip(&terrain.face_powers) {
            control.checkpoint()?;
            let center = validate_piece(vmf, face, &expected, control)?;
            if !expected.windows.is_empty() {
                let index = expected
                    .windows
                    .iter()
                    .position(|w| w.bounds.contains(center))
                    .ok_or_else(unexpected)?;
                if !matches!(expected.layout, Layout::PlannedFragments)
                    && expected.windows[index]
                        .grid_for(expected.layout.mode())
                        .is_none_or(|area| area.power() != power)
                {
                    return Err(unexpected());
                }
                window_counts[index] += 1;
            }
        }
        for (window, count) in expected.windows.iter().zip(window_counts) {
            if count == 0
                || (!matches!(expected.layout, Layout::PlannedFragments)
                    && window
                        .grid_for(expected.layout.mode())
                        .is_none_or(|area| area.count() != count))
            {
                return Err(unexpected());
            }
        }
        // Verified neighbors cover the original component. Links describe this step's output.
        let temporary = match expected.coverage {
            Coverage::Intermediate(_) => expected.omitted.len(),
            Coverage::Region(_) => 0,
        };
        if terrain.verified_neighbors < expected.uncut
            || (expected.omitted.is_empty() && terrain.verified_neighbors != expected.uncut)
            || !(expected.links..=expected.links + temporary).contains(&terrain.preserved_links)
        {
            return Err(unexpected());
        }
        Ok(Pieces {
            solids: cut.solids.clone(),
            aliases: TerrainSideAliases {
                original_side: original.side,
                piece_sides: pieces.iter().map(|piece| piece.side).collect(),
            },
        })
    }
}

impl BatchCut<'_, '_> {
    pub(super) fn diagnostic(&self, result: &Pieces) -> String {
        let pieces = match self.layout.counts(result.solids.len()) {
            (1, 0) => "one power-2 piece".to_owned(),
            (0, 1) => "one power-3 piece".to_owned(),
            (0, count) => format!("{count} power-3 pieces"),
            (count, 0) => format!("{count} power-2 pieces"),
            (two, three) => format!("{two} power-2 pieces and {three} power-3 pieces"),
        };
        format!(
            "Compile region retains {pieces} of this power-{} displacement using {:?}",
            self.cut.source_power,
            self.layout.mode()
        )
    }
}

pub(super) fn affected_sides(batches: &[Vec<BatchCut<'_, '_>>]) -> BTreeMap<u32, u32> {
    let mut cuts = BTreeMap::new();
    for item in batches.iter().flatten() {
        let partition = item
            .whole_neighbor
            .filter(|whole| whole.partition.is_some());
        for solid in std::iter::once(item.cut.solid).chain(partition.map(|whole| whole.solid)) {
            cuts.extend(solid.sides.iter().map(|side| (side.id, solid.id)));
        }
    }
    cuts
}

pub(super) fn apply(
    cuts: &[BatchCut<'_, '_>],
    document: &mut Document,
    selected: &Selection,
    materials: &mut Materials<'_>,
    control: &Control,
    scope: &Scope,
) -> Result<Vec<Pieces>, String> {
    control.checkpoint()?;
    let first = cuts[0].cut;
    let partition = cuts[0]
        .whole_neighbor
        .and_then(|whole| whole.partition.map(|layout| (whole, layout)));
    let mut ids = cuts
        .iter()
        .map(|planned| ObjectId::Solid(planned.cut.solid.id))
        .collect::<Vec<_>>();
    if let Some((whole, _)) = partition {
        ids.push(ObjectId::Solid(whole.solid.id));
    }
    let layout = cuts[0].layout;
    let terrain_mode = layout.mode();
    let mappings = if terrain_mode != TerrainMode::Grid {
        let faces = cuts
            .iter()
            .map(|planned| planned.cut.face)
            .chain(partition.map(|(whole, _)| whole.face))
            .collect::<Vec<_>>();
        Some(
            materials
                .terrain_mappings(document, &faces, control)
                .map_err(|error| {
                    format!(
                        "Compile region terrain mapping (solid:{}): {error}",
                        first.solid.id
                    )
                })?,
        )
    } else {
        None
    };
    let mut pieces = Vec::with_capacity(ids.len());
    let omitted = cuts
        .iter()
        .flat_map(|planned| planned.omitted.iter().copied())
        .collect::<BTreeMap<_, _>>();
    let mut windows = BTreeMap::new();
    let mut planes = Vec::new();
    if per_source_windows(cuts) {
        for planned in cuts {
            let cut = planned.cut;
            windows.insert(
                cut.solid.id,
                cut.windows.iter().map(|window| window.bounds).collect(),
            );
        }
    } else {
        for step in cuts.iter().flat_map(|planned| &planned.cut.steps) {
            if !planes.contains(&step.plane) {
                planes.push(step.plane);
            }
        }
    }
    let one_operation = matches!(layout, Layout::Window(_))
        || (terrain_mode == TerrainMode::Fragments && planes.len() > 1);
    let steps = if !windows.is_empty() || one_operation {
        first.steps.last_chunk::<1>().unwrap().as_slice()
    } else {
        first.steps.as_slice()
    };
    for (index, step) in steps.iter().enumerate() {
        let coverage = if index + 1 == steps.len() {
            Coverage::Region(scope)
        } else {
            Coverage::Intermediate(step.bounds)
        };
        // Keep the original neighborhood for the clipper's topology and LOD certificates.
        let context = if omitted.is_empty() {
            retained_context(document.vmf(), selected)
        } else {
            None
        };
        let result = document
            .edit("compile region terrain", |tx| {
                let options = clip::ClipOptions {
                    terrain_mode,
                    blend_mode: clip::TerrainBlendMode::Exact,
                    partition_neighbors: partition.is_some(),
                    textures: mappings.as_ref().map(|mapping| &mapping.textures),
                    terrain_context: context.as_ref(),
                };
                if !windows.is_empty() {
                    clip::clip_terrain_windows(tx, &windows, SHELL_MATERIAL, options)
                } else if one_operation {
                    clip::clip_terrain_window(tx, &ids, &planes, SHELL_MATERIAL, options)
                } else {
                    clip::clip_with_options(
                        tx,
                        &ids,
                        step.plane,
                        Keep::Back,
                        Some(SHELL_MATERIAL),
                        options,
                    )
                }
            })
            .map_err(|error| {
                format!(
                    "Compile region terrain cut (solid:{}): {error}",
                    first.solid.id
                )
            })?;
        control.checkpoint()?;
        if result.cuts.len() != ids.len()
            || result.terrain.len() != ids.len()
            || !result.unchanged.is_empty()
        {
            return Err(format!(
                "Compile region terrain cut returned unexpected source brushes (solid:{})",
                first.solid.id
            ));
        }
        pieces.clear();
        for planned in cuts {
            let whole = planned
                .whole_neighbor
                .filter(|whole| whole.partition.is_none());
            if let Some(whole) = whole
                && document
                    .vmf()
                    .solids()
                    .find(|solid| solid.id == whole.solid.id)
                    != Some(whole.solid)
            {
                return Err(format!(
                    "Compile region terrain cut changed its whole neighbor (solid:{})",
                    whole.solid.id
                ));
            }
            pieces.push(Cut::pieces(
                document.vmf(),
                &result,
                ExpectedPieces {
                    face: planned.cut.face,
                    base_bounds: planned.cut.base_bounds,
                    power: if index == 0 {
                        planned.cut.source_power
                    } else {
                        2
                    },
                    layout: planned.layout,
                    partitioned: false,
                    links: planned.expected_links,
                    uncut: usize::from(whole.is_some()),
                    omitted: &omitted,
                    windows: if windows.is_empty() {
                        &[]
                    } else {
                        &planned.cut.windows
                    },
                    coverage,
                },
                control,
            )?);
        }
        if let Some((whole, layout)) = partition {
            pieces.push(Cut::pieces(
                document.vmf(),
                &result,
                ExpectedPieces {
                    face: whole.face,
                    base_bounds: whole.base_bounds,
                    power: first.source_power,
                    layout,
                    partitioned: true,
                    links: 1,
                    uncut: 0,
                    omitted: &omitted,
                    windows: &[],
                    coverage,
                },
                control,
            )?);
        }
    }
    Ok(pieces)
}

fn retained_context(vmf: &Vmf, selected: &Selection) -> Option<Vmf> {
    let terrain = |solid: &&Solid| {
        !solid.hidden && solid.sides.iter().any(|side| side.displacement.is_some())
    };
    let world = vmf.world.solids.iter().filter(terrain);
    let entities = vmf.entities.iter().filter(|entity| !entity.hidden);
    let omitted = world
        .clone()
        .any(|solid| !selected.solids.contains(&solid.id))
        || entities.clone().any(|entity| {
            entity
                .solids
                .iter()
                .filter(terrain)
                .any(|solid| !selected.includes(entity, solid.id))
        });
    if !omitted {
        return None;
    }
    let mut context = Document::empty().into_vmf();
    context.world.id = vmf.world.id;
    context.world.solids.extend(
        world
            .filter(|solid| selected.solids.contains(&solid.id))
            .cloned(),
    );
    for entity in entities {
        let solids = entity
            .solids
            .iter()
            .filter(terrain)
            .filter(|solid| selected.includes(entity, solid.id))
            .cloned()
            .collect::<Vec<_>>();
        if !solids.is_empty() {
            let mut owner = Entity::new(entity.id, entity.classname().unwrap_or(""));
            owner.solids = solids;
            context.entities.push(owner);
        }
    }
    Some(context)
}

pub(super) fn batches<'a, 'source>(
    vmf: &'source Vmf,
    cuts: &'a [Cut<'source>],
    retained_solids: &BTreeSet<u32>,
    scope: &Scope,
    control: &Control,
) -> Result<Vec<Vec<BatchCut<'a, 'source>>>, String> {
    if cuts.is_empty() {
        return Ok(Vec::new());
    }
    let mut peers = vec![Vec::new(); cuts.len()];
    let mut omitted = vec![Vec::new(); cuts.len()];
    let mut work = 0usize;
    let mut bases = Vec::new();
    let mut whole_by_cut = Vec::new();
    whole_by_cut.resize_with(cuts.len(), || None);
    for (solid, supported) in native::visible_terrain_sources(vmf) {
        control.checkpoint()?;
        if solid.sides.len() > MAX_SIDES_PER_BRUSH {
            return Err(format!(
                "Compile region cannot check terrain isolation above {MAX_SIDES_PER_BRUSH} sides per brush (solid:{})",
                solid.id
            ));
        }
        work = work
            .checked_add(solid.sides.len().pow(3))
            .filter(|&work| work <= MAX_BASE_WORK)
            .ok_or_else(|| {
                format!(
                    "Compile region terrain isolation exceeds its geometry work limit (solid:{})",
                    solid.id
                )
            })?;
        let geometry = BrushGeometry::from_solid(solid).map_err(|error| {
            format!(
                "Compile region cannot check terrain isolation (solid:{}): {error}",
                solid.id
            )
        })?;
        for face in &geometry.faces {
            let side = &solid.sides[face.side];
            let Some(info) = &side.displacement else {
                continue;
            };
            if bases.len() == bsp::MAX_DISPLACEMENTS {
                return Err(format!(
                    "Compile region terrain isolation exceeds the native displacement limit (solid:{}, side:{})",
                    solid.id, side.id
                ));
            }
            let other = FaceId {
                solid: solid.id,
                side: side.id,
            };
            let base = native::stored_base_bounds(face)?;
            bases.push((other, base));
            let other_index = cuts.iter().position(|source| source.face == other);
            for (index, cut) in cuts.iter().enumerate().filter(|(_, cut)| {
                cut.face != other && neighbors::native_bounds_touch(cut.base_bounds, base)
            }) {
                if cut.isolated
                    || (other_index.is_none()
                        && (cut.windows.len() > 1
                            || matches!(cut.layout, Layout::PlannedFragments)))
                {
                    return Err(format!(
                        "This cut requires an isolated terrain base (solid:{}, side:{} touches solid:{}, side:{})",
                        cut.face.solid, cut.face.side, other.solid, other.side
                    ));
                }
                let Some(other_index) = other_index else {
                    if supported && !retained_solids.contains(&solid.id) {
                        omitted[index].push((other, base));
                        continue;
                    }
                    if whole_by_cut[index].is_some()
                        || !retained_solids.contains(&solid.id)
                        || !cut.shares_far_edge(face, info)
                        || solid
                            .sides
                            .iter()
                            .filter(|side| side.displacement.is_some())
                            .count()
                            != 1
                    {
                        return Err(format!(
                            "Compile region cut requires clearance or one compatible whole world or func_detail neighbor along the complete far retained edge (single crossing only, Grid: powers 3–4, Cells: matching power 2 or 3, Fragments: both power 2, Flat: powers 2–4) (cut solid:{}, side:{}, other solid:{}, side:{})",
                            cut.face.solid, cut.face.side, other.solid, other.side
                        ));
                    }
                    let partition = match cut.layout {
                        Layout::Cells(_) => Some(Layout::Cells(1 << (2 * info.power))),
                        Layout::Fragments(_) => Some(Layout::Fragments(4 << (2 * info.power))),
                        Layout::Grid {
                            power_two: 4,
                            power_three: 0,
                        } => {
                            let (_, mesh) = native::checked_mesh(face, info)?;
                            if info.power != 4 || mesh.positions != mesh.base_positions {
                                return Err(format!(
                                    "Compile region short power-4 quarter cuts can partition only a flat whole power-4 far neighbor (cut solid:{}, side:{}, other solid:{}, side:{})",
                                    cut.face.solid, cut.face.side, other.solid, other.side
                                ));
                            }
                            Some(Layout::Grid {
                                power_two: 0,
                                power_three: 4,
                            })
                        }
                        Layout::Grid { .. }
                        | Layout::Flat(_)
                        | Layout::Window(_)
                        | Layout::PlannedFragments => None,
                    };
                    validate_contained(
                        &geometry,
                        face,
                        info,
                        other,
                        Coverage::Region(scope),
                        control,
                    )?;
                    whole_by_cut[index] = Some(WholeNeighbor {
                        solid,
                        face: other,
                        base_bounds: base,
                        partition,
                    });
                    continue;
                };
                if !cut.shares_cut_contact(&cuts[other_index]) {
                    return Err(format!(
                        "Compile region connected cuts require horizontal bases with integer corners and a complete shared edge or corner at the same height (cut solid:{}, side:{}, other solid:{}, side:{})",
                        cut.face.solid, cut.face.side, other.solid, other.side
                    ));
                }
                peers[index].push(other_index);
            }
        }
    }
    for (index, whole) in whole_by_cut.iter().enumerate() {
        let Some(whole) = whole else {
            continue;
        };
        let cut = &cuts[index];
        if let Some(&third) = peers[index].first() {
            return Err(format!(
                "Compile region cut with a whole neighbor must clear every third terrain base (cut solid:{}, side:{}, other solid:{}, side:{})",
                cut.face.solid, cut.face.side, cuts[third].face.solid, cuts[third].face.side
            ));
        }
        for &(other, base) in &bases {
            if other != whole.face
                && other != cut.face
                && neighbors::native_bounds_touch(whole.base_bounds, base)
            {
                return Err(format!(
                    "Compile region whole neighbor must clear every third terrain base (whole solid:{}, side:{}, other solid:{}, side:{})",
                    whole.face.solid, whole.face.side, other.solid, other.side
                ));
            }
        }
    }
    let mut seen = vec![false; cuts.len()];
    let mut batches = Vec::new();
    for source in 0..cuts.len() {
        if seen[source] {
            continue;
        }
        let mut batch = vec![source];
        seen[source] = true;
        let mut cursor = 0;
        while let Some(&index) = batch.get(cursor) {
            for &neighbor in &peers[index] {
                if !seen[neighbor] {
                    seen[neighbor] = true;
                    batch.push(neighbor);
                }
            }
            cursor += 1;
        }
        batch.sort_unstable();
        let mut planned = batch
            .into_iter()
            .map(|index| {
                let whole_neighbor = whole_by_cut[index];
                BatchCut {
                    cut: &cuts[index],
                    layout: cuts[index].layout,
                    expected_links: peers[index]
                        .iter()
                        .filter(|&&other| cuts[index].retains_contact(&cuts[other]))
                        .count()
                        + usize::from(whole_neighbor.is_some()),
                    whole_neighbor,
                    omitted: std::mem::take(&mut omitted[index]),
                }
            })
            .collect::<Vec<_>>();
        if planned.len() > 1 {
            plan_connected(&mut planned)?;
        } else if !planned[0].omitted.is_empty()
            && planned[0].cut.steps.len() > 1
            && let Some(Layout::Window(area)) = planned[0].cut.tiles
            && area.count() <= clip::MAX_TERRAIN_PATCHES
        {
            // One exact window avoids creating a temporary partial edge with an omitted neighbor.
            planned[0].layout = Layout::Window(area);
        }
        let total: usize = planned
            .iter()
            .flat_map(|item| {
                std::iter::once(item.layout)
                    .chain(item.whole_neighbor.and_then(|whole| whole.partition))
            })
            .map(Layout::minimum_patches)
            .sum();
        if total > clip::MAX_TERRAIN_PATCHES {
            return Err(format!(
                "Compile region terrain cut needs at least {total} patches, above the {} patch limit (solid:{}). Keep a smaller area or align the cut with the grid",
                clip::MAX_TERRAIN_PATCHES,
                planned[0].cut.solid.id
            ));
        }
        batches.push(planned);
    }
    Ok(batches)
}

fn common_plane(batch: &[BatchCut<'_, '_>]) -> bool {
    let plane = batch[0].cut.steps[0].plane;
    batch
        .iter()
        .all(|item| matches!(item.cut.steps.as_slice(), [step] if step.plane == plane))
}

fn per_source_windows(batch: &[BatchCut<'_, '_>]) -> bool {
    batch.iter().any(|item| item.cut.windows.len() > 1)
        || (batch.len() > 1
            && !common_plane(batch)
            && batch.iter().all(|item| item.omitted.is_empty()))
}

fn plan_connected(batch: &mut [BatchCut<'_, '_>]) -> Result<(), String> {
    let first = batch[0].cut;
    let same_boundary = common_plane(batch);
    if same_boundary
        && batch
            .iter()
            .any(|item| matches!(item.layout, Layout::Fragments(_)))
        && batch
            .iter()
            .all(|item| matches!(item.cut.tiles, Some(Layout::Fragments(_))))
    {
        for item in batch {
            item.layout = item.cut.tiles.unwrap();
        }
        return Ok(());
    }
    let single_plane = same_boundary
        && batch.iter().all(|item| {
            item.layout.mode() == first.layout.mode() && !matches!(item.layout, Layout::Window(_))
        });
    if !single_plane {
        let mode = Window::mode(batch.iter().flat_map(|item| &item.cut.windows));
        let local = per_source_windows(batch);
        if (local || mode == TerrainMode::Fragments)
            && let Some(item) = batch.iter().find(|item| !item.omitted.is_empty())
        {
            return Err(format!(
                "Compile region connected terrain windows require clearance from omitted terrain (solid:{}, side:{})",
                item.cut.face.solid, item.cut.face.side
            ));
        }
        if !local && !same_boundary {
            for item in batch.iter() {
                let kept = item.cut.windows[0].bounds;
                if let Some(other) = batch.iter().find(|other| {
                    other.cut.steps.iter().any(|step| {
                        step.plane.distance_to(kept.mins) > 0.0
                            || step.plane.distance_to(kept.maxs) > 0.0
                    })
                }) {
                    return Err(format!(
                        "Compile region boundary for solid:{} would remove selected terrain on connected solid:{}. Align the region boundaries or include both bases",
                        other.cut.solid.id, item.cut.solid.id
                    ));
                }
            }
        }
        for item in batch.iter_mut() {
            item.layout = Layout::windows(&item.cut.windows, mode);
        }
    }
    if batch
        .iter()
        .any(|item| item.layout.mode() == TerrainMode::Cells)
    {
        for item in batch {
            if item.cut.source_power != first.source_power {
                return Err(format!(
                    "Compile region connected Cells cuts need matching terrain powers (solid:{}, solid:{})",
                    first.face.solid, item.cut.face.solid
                ));
            }
        }
    }
    Ok(())
}

fn horizontal_integral([min, max]: [DVec3; 2]) -> bool {
    min.z == max.z
        && [min, max]
            .into_iter()
            .flat_map(|point| point.to_array())
            .all(|value| value.fract() == 0.0)
}

fn validate_piece(
    vmf: &Vmf,
    id: FaceId,
    expected: &ExpectedPieces<'_>,
    control: &Control,
) -> Result<DVec3, String> {
    let missing = || {
        format!(
            "Compile region terrain cut lost a retained displacement (solid:{}, side:{})",
            id.solid, id.side
        )
    };
    let solid = vmf
        .solids()
        .find(|solid| solid.id == id.solid && !solid.hidden)
        .ok_or_else(missing)?;
    let geometry = BrushGeometry::from_solid(solid).map_err(|error| error.to_string())?;
    let (face, info) = geometry
        .faces
        .iter()
        .find_map(|face| {
            let side = &solid.sides[face.side];
            if side.id != id.side {
                return None;
            }
            side.displacement.as_ref().map(|info| (face, info))
        })
        .ok_or_else(missing)?;
    let source = expected.face;
    let [min, max] = native::stored_base_bounds(face)?;
    if !min.cmpge(expected.base_bounds[0]).all() || !max.cmple(expected.base_bounds[1]).all() {
        return Err(format!(
            "Compile region terrain piece exceeds its source native base bounds (piece solid:{}, side:{}, source solid:{}, side:{})",
            id.solid, id.side, source.solid, source.side
        ));
    }
    if matches!(expected.coverage, Coverage::Region(_)) {
        for (other, &base) in expected.omitted {
            if neighbors::native_bounds_touch([min, max], base) {
                return Err(format!(
                    "Compile region terrain cut needs clearance from the omitted terrain after native vertex storage (cut solid:{}, side:{}, omitted solid:{}, side:{})",
                    source.solid, source.side, other.solid, other.side
                ));
            }
        }
    }
    validate_contained(&geometry, face, info, id, expected.coverage, control)?;
    Ok(geometry.center())
}

fn validate_contained(
    geometry: &BrushGeometry,
    face: &Face,
    info: &DispInfo,
    id: FaceId,
    coverage: Coverage<'_>,
    control: &Control,
) -> Result<(), String> {
    let (base, mesh) = native::checked_mesh(face, info)?;
    let mut mins = geometry.mins.min(native::stored_vertex(geometry.mins));
    let mut maxs = geometry.maxs.max(native::stored_vertex(geometry.maxs));
    for &point in &mesh.positions {
        mins = mins.min(point);
        maxs = maxs.max(point);
    }

    let data = bsp::Displacements {
        infos: vec![bsp::DisplacementInfo {
            start: native::stored_vertex(mesh.base_positions[0])
                .as_vec3()
                .to_array(),
            power: info.power as i32,
            ..Default::default()
        }],
        vertices: native::vertices(&mesh),
        triangles: Vec::new(),
    };
    let base = base.map(|point| native::stored_vertex(point).as_vec3().to_array());
    let mut include = |point: [f32; 3]| {
        let point = DVec3::from_array(point.map(f64::from));
        if !point.is_finite() {
            return Err(format!(
                "Compile region terrain grid has a nonfinite native position (solid:{}, side:{})",
                id.solid, id.side
            ));
        }
        mins = mins.min(point);
        maxs = maxs.max(point);
        Ok(())
    };
    data.positions(0, base)
        .map_err(|error| error.to_string())?
        .into_iter()
        .try_for_each(&mut include)?;
    for rounding in bsp::NativeDisplacementRounding::ALL {
        control.checkpoint()?;
        let profile = bsp::NativeDisplacementProfile::CssLinux64Build25338318 { rounding };
        data.native_positions(0, base, profile)
            .map_err(|error| error.to_string())?
            .into_iter()
            .try_for_each(&mut include)?;
    }
    let contained = match coverage {
        Coverage::Intermediate(bounds) => bounds.contains(mins) && bounds.contains(maxs),
        Coverage::Region(scope) => scope.covers(mins, maxs),
    };
    if !contained {
        return Err(format!(
            "Compile region terrain cage or grid lies outside the region (solid:{}, side:{}, bounds {mins} to {maxs}). Include the complete height and check the cut coordinates",
            id.solid, id.side
        ));
    }
    Ok(())
}
