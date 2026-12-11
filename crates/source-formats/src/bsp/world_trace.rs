use std::io;
use std::ops::Range;

use bytemuck::Pod;

use super::{
    Brush, BrushSide, Bsp, DISPLACEMENT_NO_RAY, DisplacementInfo, DisplacementTriangle,
    DisplacementVertex, Displacements, Edge, Face, LEAF_V0_SIZE, Leaf, MAX_DISPLACEMENT_TRIANGLES,
    MAX_DISPLACEMENT_VERTICES, MAX_DISPLACEMENTS, MAX_LIGHTING_FACES, MAX_POINT_LEAF_RECORDS,
    Model, Node, Plane, Record, TexData, TexInfo, areas::bounded_data, contents, invalid, lump,
    point_leaf::walk_point_leaf, surf,
};

mod terrain;
use terrain::RegularDisplacement;

pub(super) const MASK_OPAQUE: i32 = contents::SOLID | contents::MOVEABLE | contents::OPAQUE;
const DIST_EPSILON: f32 = 1.0 / 32.0;
const COORDINATE_LIMIT: f32 = 65_536.0;
const MAX_BRUSHES: usize = u16::MAX as usize + 1;
const MAX_BRUSH_SIDES: usize = u16::MAX as usize + 1;
const MAX_LEAF_BRUSHES: usize = 2 * MAX_BRUSHES;
const MAX_PREPARED_REFERENCES: usize = 1_048_576;
const MAX_TERRAIN_REFERENCE_BYTES: usize = 16 * 1024 * 1024;
const DISPLACEMENT_LEAF_PADDING: f64 = 1.0;
const MAX_STATIONARY_LEAVES: usize = 1024;
const MAX_COLLISION_TEXDATA: usize = 2048;
const MAX_COLLISION_TEXINFO: usize = 12_288;
const SKY_TRACE_LENGTH: f32 = 57_016.32;

pub(super) struct WorldOpaqueTrace {
    root: i32,
    nodes: Box<[Node]>,
    planes: Box<[Plane]>,
    leaves: Box<[Leaf]>,
    leaf_brushes: Box<[u16]>,
    brushes: Box<[Option<WorldBrush>]>,
    sides: Box<[BrushSide]>,
    displacement_bounds: Box<[DisplacementBounds]>,
    sky_texinfos: Option<Box<[bool]>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WorldOpaqueHit {
    pub fraction: f32,
    pub start_solid: bool,
    pub all_solid: bool,
}

struct WorldBrush {
    bounds: Option<Bounds>,
    sides: Range<usize>,
}

#[derive(Clone, Copy)]
struct Bounds {
    mins: [f32; 3],
    maxs: [f32; 3],
}

struct DisplacementBounds {
    bounds: Bounds,
    no_ray: bool,
    regular: Option<RegularDisplacement>,
}

#[derive(Clone, Copy)]
struct WorldTree<'a> {
    root: i32,
    nodes: &'a [Node],
    planes: &'a [Plane],
}

struct DisplacementCandidate<'a> {
    displacement: &'a DisplacementBounds,
    status: DisplacementStatus,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DisplacementStatus {
    Unvisited,
    Unsupported,
    Resolved,
}

#[derive(Clone, Copy)]
struct Segment {
    start: [f32; 3],
    end: [f32; 3],
    delta: [f32; 3],
}

#[derive(Clone, Copy)]
struct Span {
    reference: i32,
    start: [f32; 3],
    end: [f32; 3],
    first: f32,
    last: f32,
}

struct TraceState {
    hit: WorldOpaqueHit,
    left_solid: f32,
    surface: Option<(usize, EnterSide)>,
    axial_only: bool,
}

#[derive(Clone, Copy)]
enum EnterSide {
    Plane(i16),
    Axial(usize),
}

enum BrushIntersection {
    Outside,
    Enter {
        fraction: f32,
        leave: f32,
        all_solid: bool,
        side: EnterSide,
    },
    Inside {
        leave: f32,
        all_solid: bool,
    },
}

impl Bsp {
    pub(super) fn world_opaque_trace_controlled(
        &self,
        qualify_sky: bool,
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<WorldOpaqueTrace> {
        checkpoint()?;
        let models =
            bounded_data::<Model>(self, lump::MODELS, MAX_POINT_LEAF_RECORDS, Model::VERSION)?;
        let world = read_at::<Model>(models, 0)?;
        if world.origin != [0.0; 3] {
            return Err(invalid(
                "World opaque trace requires Model0 at the world origin",
            ));
        }
        let root = world.head_node;
        let nodes = trace_records::<Node>(self, MAX_POINT_LEAF_RECORDS)?;
        let planes = trace_records::<Plane>(self, MAX_POINT_LEAF_RECORDS)?;
        let leaf_version = self.lump(lump::LEAFS).version;
        match leaf_version {
            0 => bounded_data::<u8>(self, lump::LEAFS, MAX_POINT_LEAF_RECORDS * LEAF_V0_SIZE, 0)?,
            Leaf::VERSION => {
                bounded_data::<Leaf>(self, lump::LEAFS, MAX_POINT_LEAF_RECORDS, Leaf::VERSION)?
            }
            _ => return Err(invalid("Unsupported world opaque trace leaf version")),
        };
        let leaves = self.records::<Leaf>()?.into_boxed_slice();
        let leaf_brushes = bounded_data::<u16>(self, lump::LEAFBRUSHES, MAX_LEAF_BRUSHES, 0)?;
        let leaf_brushes = boxed_records::<u16>(leaf_brushes);
        let raw_brushes = bounded_data::<Brush>(self, lump::BRUSHES, MAX_BRUSHES, Brush::VERSION)?;
        let sides = trace_records::<BrushSide>(self, MAX_BRUSH_SIDES)?;
        let mut brushes = (0..raw_brushes.len() / size_of::<Brush>())
            .map(|_| None)
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let mut brush_seen = vec![false; brushes.len()];
        let mut node_seen = vec![false; nodes.len()];
        let mut leaf_seen = vec![false; leaves.len()];
        let mut pending = vec![root];
        let mut reference_budget = MAX_PREPARED_REFERENCES;
        while let Some(reference) = pending.pop() {
            checkpoint()?;
            if reference >= 0 {
                let index = reference as usize;
                let node = nodes
                    .get(index)
                    .ok_or_else(|| invalid("World BSP node is out of range"))?;
                if std::mem::replace(&mut node_seen[index], true) {
                    return Err(invalid(
                        "World BSP nodes form a cycle or have multiple parents",
                    ));
                }
                let plane = checked_plane(&planes, node.plane as usize)?;
                if plane.kind < 3 && plane.normal[plane.kind as usize] != 1.0 {
                    return Err(invalid("World BSP axial split must face its positive axis"));
                }
                pending.extend(node.children);
                continue;
            }
            let index = !reference as usize;
            let leaf = leaves
                .get(index)
                .ok_or_else(|| invalid("World BSP leaf is out of range"))?;
            if std::mem::replace(&mut leaf_seen[index], true) {
                continue;
            }
            let references = leaf_references(&leaf_brushes, leaf)?;
            consume(&mut reference_budget, references.len())?;
            for &index in references {
                checkpoint()?;
                let index = usize::from(index);
                let seen = brush_seen
                    .get_mut(index)
                    .ok_or_else(|| invalid("World BSP brush is out of range"))?;
                if !std::mem::replace(seen, true) {
                    let brush = read_at::<Brush>(raw_brushes, index)?;
                    if brush.contents & MASK_OPAQUE != 0 && brush.side_count != 0 {
                        let count = usize::try_from(brush.side_count)
                            .map_err(|_| invalid("World opaque brush side count is negative"))?;
                        consume(&mut reference_budget, count)?;
                        brushes[index] =
                            Some(WorldBrush::prepare(brush, &sides, &planes, checkpoint)?);
                    }
                }
            }
        }
        let terrain_tree = WorldTree {
            root,
            nodes: &nodes,
            planes: &planes,
        };
        let displacement_bounds =
            opaque_displacement_bounds(self, world, terrain_tree, checkpoint)?;
        let sky_texinfos = qualify_sky
            .then(|| sky_collision_texinfos(self, checkpoint))
            .transpose()?;
        checkpoint()?;
        Ok(WorldOpaqueTrace {
            root,
            nodes,
            planes,
            leaves,
            leaf_brushes,
            brushes,
            sides,
            displacement_bounds,
            sky_texinfos,
        })
    }
}

impl WorldOpaqueTrace {
    pub(super) fn leaf(&self, ordinal: usize) -> io::Result<&Leaf> {
        self.leaves
            .get(ordinal)
            .ok_or_else(|| invalid("World trace references an unknown leaf"))
    }

    pub(super) fn world_tree(&self) -> (i32, &[Node], &[Plane]) {
        (self.root, &self.nodes, &self.planes)
    }

    pub(super) fn leaf_at(&self, point: [f32; 3], remaining: &mut usize) -> io::Result<usize> {
        check_point(point)?;
        walk_point_leaf(
            point,
            self.root,
            self.nodes.len(),
            self.leaves.len(),
            &mut || consume(remaining, 1),
            |index| {
                let node = self.nodes[index];
                let plane = self.planes[node.plane as usize];
                Ok(node.children[usize::from(split_distance(plane, point, true) < 0.0)])
            },
        )
        .map(|leaf| leaf.ordinal)
    }

    pub(super) fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + size_of_val(&*self.nodes)
            + size_of_val(&*self.planes)
            + size_of_val(&*self.leaves)
            + size_of_val(&*self.leaf_brushes)
            + size_of_val(&*self.brushes)
            + size_of_val(&*self.sides)
            + size_of_val(&*self.displacement_bounds)
            + self
                .displacement_bounds
                .iter()
                .filter_map(|displacement| displacement.regular.as_ref())
                .map(RegularDisplacement::retained_bytes)
                .sum::<usize>()
            + self.sky_texinfos.as_deref().map_or(0, size_of_val)
    }

    pub(super) fn trace_segment(
        &self,
        start: [f32; 3],
        end: [f32; 3],
        remaining: &mut usize,
    ) -> io::Result<WorldOpaqueHit> {
        check_point(start)?;
        check_point(end)?;
        let delta = std::array::from_fn(|axis| end[axis] - start[axis]);
        let end = std::array::from_fn(|axis| start[axis] + delta[axis]);
        check_point(end)?;
        Ok(self.trace(Segment { start, end, delta }, remaining)?.hit)
    }

    pub(super) fn trace_reaches_sky(
        &self,
        start: [f32; 3],
        toward_sky: [f32; 3],
        remaining: &mut usize,
    ) -> io::Result<bool> {
        let sky_texinfos = self
            .sky_texinfos
            .as_deref()
            .ok_or_else(|| invalid("World trace has no collision sky surfaces"))?;
        check_point(start)?;
        let delta = toward_sky.map(|component| component * SKY_TRACE_LENGTH);
        let end = std::array::from_fn(|axis| start[axis] + delta[axis]);
        if !end.iter().all(|value| value.is_finite()) {
            return Err(invalid("World sky trace has a nonfinite endpoint"));
        }
        let state = self.trace(Segment { start, end, delta }, remaining)?;
        let Some((brush_index, side)) = state.surface else {
            return Ok(false);
        };
        let texinfo = match side {
            EnterSide::Plane(texinfo) => texinfo,
            EnterSide::Axial(ordinal) => {
                let brush = self.brushes[brush_index].as_ref().unwrap();
                let sides = &self.sides[brush.sides.clone()];
                consume(remaining, sides.len())?;
                let axis = ordinal % 3;
                sides
                    .iter()
                    .find(|side| {
                        let plane = self.planes[usize::from(side.plane)];
                        plane.kind as usize == axis && (plane.normal[axis] > 0.0) == (ordinal >= 3)
                    })
                    .ok_or_else(|| invalid("World sky trace axial hit has no matching brush side"))?
                    .texinfo
            }
        };
        if texinfo < 0 {
            return Ok(false);
        }
        sky_texinfos
            .get(texinfo as usize)
            .copied()
            .ok_or_else(|| invalid("World sky trace hit an invalid brush side texture"))
    }

    fn trace(&self, segment: Segment, remaining: &mut usize) -> io::Result<TraceState> {
        if self.displacement_bounds.is_empty() {
            return self.trace_brushes(segment, &mut [], &mut [], remaining);
        }
        let start = segment.start.map(f64::from);
        let delta = segment.delta.map(f64::from);
        // Enclose both the native raw delta and the rounded endpoint path.
        let drift = std::array::from_fn(|axis| {
            (f64::from(segment.end[axis]) - start[axis] - delta[axis]).abs()
        });
        let moving = dot(segment.delta, segment.delta) != 0.0;
        let mut crossed = Vec::new();
        for displacement in &self.displacement_bounds {
            consume(remaining, 1)?;
            if moving && displacement.no_ray {
                continue;
            }
            let bounds = &displacement.bounds;
            if bounds.ray_interval(start, delta, 1.0, drift).is_some() {
                crossed.push(DisplacementCandidate {
                    displacement,
                    status: if displacement.regular.is_some() {
                        DisplacementStatus::Unvisited
                    } else {
                        DisplacementStatus::Unsupported
                    },
                });
            }
        }
        if crossed.is_empty() {
            return self.trace_brushes(segment, &mut [], &mut [], remaining);
        }
        if !moving {
            return Err(unsupported_displacement());
        }
        consume(remaining, self.leaves.len())?;
        let mut visited = vec![false; self.leaves.len()];
        let state = self.trace_brushes(segment, &mut visited, &mut crossed, remaining)?;
        if !state.axial_only || state.hit.start_solid {
            return Err(unsupported_displacement());
        }
        crossed.retain(|terrain| terrain.status == DisplacementStatus::Unsupported);
        if crossed.is_empty() {
            return Ok(state);
        }
        let Some((index, EnterSide::Axial(_))) = state.surface else {
            return Err(unsupported_displacement());
        };
        let fraction = f64::from(state.hit.fraction);
        if state.hit.all_solid || !(0.0 < fraction && fraction < 1.0) {
            return Err(unsupported_displacement());
        }
        let bounds = self.brushes[index]
            .as_ref()
            .and_then(|brush| brush.bounds)
            .ok_or_else(unsupported_displacement)?;
        let Some([entry, exit]) =
            bounds.ray_interval(start, delta, 1.0, [-f64::from(DIST_EPSILON); 3])
        else {
            return Err(unsupported_displacement());
        };
        let through_brush = entry.max(fraction).next_up();
        if entry <= 0.0 || through_brush >= exit {
            return Err(unsupported_displacement());
        }
        for terrain in crossed {
            let bounds = terrain.displacement.bounds;
            consume(remaining, 1)?;
            if bounds
                .ray_interval(start, delta, through_brush, drift)
                .is_some()
                || self.displacement_links_visited_leaf(bounds, &visited, remaining)?
            {
                return Err(unsupported_displacement());
            }
        }
        Ok(state)
    }

    fn trace_brushes(
        &self,
        segment: Segment,
        visited: &mut [bool],
        terrains: &mut [DisplacementCandidate<'_>],
        remaining: &mut usize,
    ) -> io::Result<TraceState> {
        if dot(segment.delta, segment.delta) == 0.0 {
            return self.stationary(segment.start, remaining);
        }
        let mut state = TraceState::new();
        let mut seen = vec![false; self.brushes.len()];
        let mut pending = vec![Span {
            reference: self.root,
            start: segment.start,
            end: segment.end,
            first: 0.0,
            last: 1.0,
        }];
        while let Some(span) = pending.pop() {
            consume(remaining, 1)?;
            if state.hit.fraction <= span.first {
                continue;
            }
            if span.reference >= 0 {
                let node = self.nodes[span.reference as usize];
                let plane = self.planes[node.plane as usize];
                state.axial_only &= plane.kind < 3;
                span.descend(node, plane, &mut pending);
                continue;
            }
            let leaf_index = !span.reference as usize;
            if let Some(seen) = visited.get_mut(leaf_index) {
                *seen = true;
            }
            let leaf = &self.leaves[leaf_index];
            for &index in leaf_references(&self.leaf_brushes, leaf)? {
                consume(remaining, 1)?;
                let index = usize::from(index);
                if std::mem::replace(&mut seen[index], true) {
                    continue;
                }
                if let Some(brush) = &self.brushes[index] {
                    state.axial_only &= brush.bounds.is_some();
                    let intersection =
                        brush.intersection(segment, &self.sides, &self.planes, remaining)?;
                    state.apply(index, intersection);
                    if state.hit.fraction == 0.0 {
                        return Ok(state);
                    }
                }
            }
            if state.axial_only && !state.hit.start_solid {
                for terrain in &mut *terrains {
                    consume(remaining, 1)?;
                    if terrain.status != DisplacementStatus::Unvisited {
                        continue;
                    }
                    let regular = terrain.displacement.regular.as_ref().unwrap();
                    if !regular.linked_to(leaf_index) {
                        continue;
                    }
                    let Some(fraction) = regular.proven_fraction(segment, remaining)? else {
                        terrain.status = DisplacementStatus::Unsupported;
                        continue;
                    };
                    terrain.status = DisplacementStatus::Resolved;
                    if fraction < state.hit.fraction {
                        state.hit.fraction = fraction;
                        state.surface = None;
                    }
                }
            }
        }
        Ok(state)
    }

    fn displacement_links_visited_leaf(
        &self,
        bounds: Bounds,
        visited: &[bool],
        remaining: &mut usize,
    ) -> io::Result<bool> {
        let mut pending = vec![self.root];
        while let Some(reference) = pending.pop() {
            consume(remaining, 1)?;
            if reference < 0 {
                if visited[!reference as usize] {
                    return Ok(true);
                }
                continue;
            }
            let node = self.nodes[reference as usize];
            let plane = self.planes[node.plane as usize];
            if plane.kind < 3 {
                let axis = plane.kind as usize;
                let dist = f64::from(plane.dist);
                if f64::from(bounds.mins[axis]) > dist {
                    pending.push(node.children[0]);
                    continue;
                }
                if f64::from(bounds.maxs[axis]) < dist {
                    pending.push(node.children[1]);
                    continue;
                }
            }
            pending.extend(node.children);
        }
        Ok(false)
    }

    fn stationary(&self, point: [f32; 3], remaining: &mut usize) -> io::Result<TraceState> {
        let mut state = TraceState::new();
        let mut seen = vec![false; self.brushes.len()];
        let mut pending = std::collections::VecDeque::from([self.root]);
        let mut visits = 0;
        let mut open = false;
        while let Some(mut reference) = pending.pop_front() {
            while reference >= 0 {
                consume(remaining, 1)?;
                let node = self.nodes[reference as usize];
                let plane = self.planes[node.plane as usize];
                let [nx, ny, nz] = plane.normal;
                let extent = (ny.abs() + nx.abs()) + nz.abs();
                let distance = split_distance(plane, point, false);
                if distance >= extent {
                    reference = node.children[0];
                } else {
                    if distance >= -extent {
                        if pending.len() >= MAX_STATIONARY_LEAVES {
                            return Err(invalid(
                                "World opaque stationary trace exceeds the leaf budget",
                            ));
                        }
                        pending.push_back(node.children[0]);
                    }
                    reference = node.children[1];
                }
            }
            visits += 1;
            consume(remaining, 1)?;
            if visits > MAX_STATIONARY_LEAVES {
                return Err(invalid(
                    "World opaque stationary trace exceeds the leaf budget",
                ));
            }
            let leaf = &self.leaves[!reference as usize];
            open |= leaf.contents & contents::SOLID == 0;
            for &index in leaf_references(&self.leaf_brushes, leaf)? {
                consume(remaining, 1)?;
                let index = usize::from(index);
                if std::mem::replace(&mut seen[index], true) {
                    continue;
                }
                if let Some(brush) = &self.brushes[index]
                    && brush.contains(point, &self.sides, &self.planes, remaining)?
                {
                    state.mark_all_solid();
                    return Ok(state);
                }
            }
        }
        if !open {
            state.mark_all_solid();
        }
        Ok(state)
    }
}

impl Span {
    fn descend(self, node: Node, plane: Plane, pending: &mut Vec<Self>) {
        let [first, last] = [self.start, self.end].map(|point| split_distance(plane, point, true));
        if first > 0.0 && last > 0.0 {
            pending.push(Self {
                reference: node.children[0],
                ..self
            });
        } else if first < 0.0 && last < 0.0 {
            pending.push(Self {
                reference: node.children[1],
                ..self
            });
        } else {
            let (side, near_end, far_start) = if first == last {
                (0, 1.0, 0.0)
            } else {
                let inverse = 1.0 / (first - last);
                if first < last {
                    (
                        1,
                        (first - DIST_EPSILON) * inverse,
                        (first + DIST_EPSILON) * inverse,
                    )
                } else {
                    (
                        0,
                        (first + DIST_EPSILON) * inverse,
                        (first - DIST_EPSILON) * inverse,
                    )
                }
            };
            let near = self.cut(near_end.clamp(0.0, 1.0));
            let far = self.cut(far_start.clamp(0.0, 1.0));
            pending.push(Self {
                reference: node.children[side ^ 1],
                start: far.0,
                first: far.1,
                ..self
            });
            pending.push(Self {
                reference: node.children[side],
                end: near.0,
                last: near.1,
                ..self
            });
        }
    }

    fn cut(self, fraction: f32) -> ([f32; 3], f32) {
        let point = std::array::from_fn(|axis| {
            self.start[axis] + (self.end[axis] - self.start[axis]) * fraction
        });
        (point, self.first + (self.last - self.first) * fraction)
    }
}

impl TraceState {
    fn new() -> Self {
        Self {
            hit: WorldOpaqueHit {
                fraction: 1.0,
                start_solid: false,
                all_solid: false,
            },
            left_solid: 0.0,
            surface: None,
            axial_only: true,
        }
    }

    fn mark_all_solid(&mut self) {
        self.hit = WorldOpaqueHit {
            fraction: 0.0,
            start_solid: true,
            all_solid: true,
        };
        self.left_solid = 1.0;
        self.surface = None;
    }

    fn apply(&mut self, brush_index: usize, intersection: BrushIntersection) {
        match intersection {
            BrushIntersection::Outside => {}
            BrushIntersection::Enter {
                fraction,
                leave,
                all_solid,
                side,
            } => {
                if fraction < self.left_solid {
                    self.mark_inside(leave, all_solid);
                } else if fraction < self.hit.fraction {
                    self.hit.fraction = fraction;
                    self.surface = Some((brush_index, side));
                }
            }
            BrushIntersection::Inside { leave, all_solid } => self.mark_inside(leave, all_solid),
        }
    }

    fn mark_inside(&mut self, leave: f32, all_solid: bool) {
        if all_solid {
            self.mark_all_solid();
            return;
        }
        self.hit.start_solid = true;
        if leave > self.left_solid {
            self.left_solid = leave;
            if leave >= self.hit.fraction {
                self.hit.fraction = 1.0;
                self.surface = None;
            }
        }
    }
}

impl WorldBrush {
    fn prepare(
        brush: Brush,
        sides: &[BrushSide],
        planes: &[Plane],
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        let range = checked_range(brush.first_side, brush.side_count as usize, sides.len())?;
        let mut axial = range.len() == 6;
        let mut mins = [None; 3];
        let mut maxs = [None; 3];
        let mut point_sides = 0;
        let mut duplicate_axis = false;
        for side in &sides[range.clone()] {
            checkpoint()?;
            let plane = checked_plane(planes, usize::from(side.plane))?;
            point_sides += usize::from(side.bevel == 0 && side.thin == 0);
            if plane.kind >= 3 {
                axial = false;
                continue;
            }
            let axis = plane.kind as usize;
            let value = if plane.normal[axis] < 0.0 {
                mins[axis].replace(-plane.dist)
            } else {
                maxs[axis].replace(plane.dist)
            };
            duplicate_axis |= value.is_some();
        }
        let bounds = if axial {
            if duplicate_axis {
                return Err(invalid("World opaque box has duplicate sides"));
            }
            let bounds = Bounds {
                mins: mins.map(Option::unwrap),
                maxs: maxs.map(Option::unwrap),
            };
            if (0..3).any(|axis| bounds.mins[axis] >= bounds.maxs[axis]) {
                return Err(invalid("World opaque box has invalid bounds"));
            }
            Some(bounds)
        } else {
            if point_sides < 4 {
                return Err(invalid(
                    "World opaque brush has fewer than four point collision planes",
                ));
            }
            None
        };
        Ok(Self {
            bounds,
            sides: range,
        })
    }

    fn contains(
        &self,
        point: [f32; 3],
        sides: &[BrushSide],
        planes: &[Plane],
        remaining: &mut usize,
    ) -> io::Result<bool> {
        if let Some(bounds) = self.bounds {
            return Ok(
                (0..3).all(|axis| (bounds.mins[axis]..=bounds.maxs[axis]).contains(&point[axis]))
            );
        }
        for side in &sides[self.sides.clone()] {
            consume(remaining, 1)?;
            let plane = planes[usize::from(side.plane)];
            if (point[0] * plane.normal[0] + point[1] * plane.normal[1])
                + (point[2] * plane.normal[2] - plane.dist)
                > 0.0
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn intersection(
        &self,
        segment: Segment,
        sides: &[BrushSide],
        planes: &[Plane],
        remaining: &mut usize,
    ) -> io::Result<BrushIntersection> {
        if let Some(bounds) = self.bounds {
            return bounds.brush_intersection(segment);
        }
        let mut enter = None::<(f32, i16)>;
        let mut leave = 1.0_f32;
        let mut ends_outside = false;
        for side in &sides[self.sides.clone()] {
            consume(remaining, 1)?;
            if side.bevel != 0 || side.thin != 0 {
                continue;
            }
            let plane = planes[usize::from(side.plane)];
            let start_dot = dot(plane.normal, segment.start);
            let end_dot = dot(plane.normal, segment.end);
            let first = start_dot - plane.dist;
            let last = end_dot - plane.dist;
            if first > 0.0 && last > 0.0 {
                return Ok(BrushIntersection::Outside);
            }
            if first > 0.0 {
                let fraction = (first - DIST_EPSILON).max(0.0) / (start_dot - end_dot);
                if enter.is_none_or(|(old, _)| fraction > old) {
                    enter = Some((fraction, side.texinfo));
                }
            } else if last > 0.0 {
                ends_outside = true;
                let fraction =
                    (f64::from(first) + f64::from(DIST_EPSILON)) / f64::from(start_dot - end_dot);
                leave = leave.min(fraction as f32);
            }
        }
        Ok(match enter {
            Some((fraction, texinfo)) if fraction < leave => BrushIntersection::Enter {
                fraction,
                leave,
                all_solid: !ends_outside,
                side: EnterSide::Plane(texinfo),
            },
            Some(_) => BrushIntersection::Outside,
            None => BrushIntersection::Inside {
                leave,
                all_solid: !ends_outside,
            },
        })
    }
}

impl Bounds {
    fn brush_intersection(self, segment: Segment) -> io::Result<BrushIntersection> {
        let mut raw_enter = 0.0_f32;
        let mut raw_leave = 1.0_f32;
        let mut enter = 0.0_f32;
        let mut leave = 1.0_f32;
        let mut start_outside = false;
        let mut side_enter = f32::NEG_INFINITY;
        let mut enter_side = 0;
        for axis in 0..3 {
            let low = self.mins[axis] - segment.start[axis];
            let high = self.maxs[axis] - segment.start[axis];
            let delta = segment.delta[axis];
            let below_start = 0.0 < low;
            let below_end = delta < low;
            let above_start = high < 0.0;
            let above_end = high < delta;
            if (below_start && below_end) || (above_start && above_end) {
                return Ok(BrushIntersection::Outside);
            }
            start_outside |= below_start || above_start;
            if below_start != below_end || above_start != above_end {
                let inverse = 1.0 / delta;
                if !inverse.is_finite() {
                    return Err(invalid("World opaque trace inverse delta overflow"));
                }
                let near = low * inverse;
                let far = high * inverse;
                raw_enter = raw_enter.max(near.min(far));
                raw_leave = raw_leave.min(near.max(far));
                let near = (low - DIST_EPSILON) * inverse;
                let far = (high + DIST_EPSILON) * inverse;
                let axis_enter = near.min(far);
                enter = enter.max(axis_enter);
                if axis_enter >= side_enter {
                    side_enter = axis_enter;
                    enter_side = axis + 3 * usize::from(near > far);
                }
                leave = leave.min(near.max(far));
            }
        }
        Ok(if raw_enter > raw_leave || enter > leave {
            BrushIntersection::Outside
        } else if start_outside {
            BrushIntersection::Enter {
                fraction: enter,
                leave,
                all_solid: leave == 1.0,
                side: EnterSide::Axial(enter_side),
            }
        } else {
            BrushIntersection::Inside {
                leave,
                all_solid: leave == 1.0,
            }
        })
    }

    fn ray_interval(
        self,
        start: [f64; 3],
        delta: [f64; 3],
        limit: f64,
        margins: [f64; 3],
    ) -> Option<[f64; 2]> {
        let mut first = 0.0_f64;
        let mut last = limit;
        for axis in 0..3 {
            let start = start[axis];
            let delta = delta[axis];
            let min = f64::from(self.mins[axis]) - margins[axis];
            let max = f64::from(self.maxs[axis]) + margins[axis];
            if min > max {
                return None;
            }
            if delta == 0.0 {
                if start < min || start > max {
                    return None;
                }
            } else {
                let near = (min - start) / delta;
                let far = (max - start) / delta;
                first = first.max(near.min(far));
                last = last.min(near.max(far));
                if first > last {
                    return None;
                }
            }
        }
        Some([first, last])
    }
}

fn unsupported_displacement() -> io::Error {
    invalid("World opaque trace crosses bounds of an unsupported masked displacement")
}

fn check_point(point: [f32; 3]) -> io::Result<()> {
    if point
        .into_iter()
        .all(|value| value.abs() <= COORDINATE_LIMIT)
    {
        Ok(())
    } else {
        Err(invalid(
            "World opaque trace coordinates must be finite within 65,536 units",
        ))
    }
}

fn leaf_references<'a>(table: &'a [u16], leaf: &Leaf) -> io::Result<&'a [u16]> {
    let range = checked_range(
        i32::from(leaf.first_leaf_brush),
        usize::from(leaf.leaf_brush_count),
        table.len(),
    )?;
    Ok(&table[range])
}

fn split_distance(plane: Plane, point: [f32; 3], axial: bool) -> f32 {
    if axial && plane.kind < 3 {
        point[plane.kind as usize] - plane.dist
    } else {
        (point[0] * plane.normal[0] + point[1] * plane.normal[1])
            + (point[2] * plane.normal[2] - plane.dist)
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn checked_plane(planes: &[Plane], index: usize) -> io::Result<Plane> {
    let plane = *planes
        .get(index)
        .ok_or_else(|| invalid("World opaque BSP plane is out of range"))?;
    if !plane.dist.is_finite()
        || plane.dist.abs() > COORDINATE_LIMIT
        || !(0..=5).contains(&plane.kind)
        || plane.normal.into_iter().any(|value| !value.is_finite())
        || (dot(plane.normal, plane.normal) - 1.0).abs() > 0.001
    {
        return Err(invalid(
            "World opaque trace needs a finite normalized BSP plane",
        ));
    }
    if plane.kind < 3 {
        let axis = plane.kind as usize;
        if plane.normal[axis].abs() != 1.0
            || (0..3).any(|other| other != axis && plane.normal[other] != 0.0)
        {
            return Err(invalid(
                "World opaque trace axial plane does not match its axis",
            ));
        }
    }
    Ok(plane)
}

fn consume(remaining: &mut usize, units: usize) -> io::Result<()> {
    *remaining = remaining
        .checked_sub(units)
        .ok_or_else(|| invalid("World opaque trace work budget exhausted"))?;
    Ok(())
}

fn checked_range(start: i32, count: usize, len: usize) -> io::Result<Range<usize>> {
    let start =
        usize::try_from(start).map_err(|_| invalid("World opaque record offset is negative"))?;
    let end = start
        .checked_add(count)
        .filter(|&end| end <= len)
        .ok_or_else(|| invalid("World opaque record range is out of bounds"))?;
    Ok(start..end)
}

fn read_at<T: Pod>(bytes: &[u8], index: usize) -> io::Result<T> {
    let item = index
        .checked_mul(size_of::<T>())
        .and_then(|start| bytes.get(start..)?.get(..size_of::<T>()));
    item.map(bytemuck::pod_read_unaligned)
        .ok_or_else(|| invalid("World opaque native record is out of bounds"))
}

fn boxed_records<T: Pod>(bytes: &[u8]) -> Box<[T]> {
    bytemuck::pod_collect_to_vec(bytes).into_boxed_slice()
}

fn trace_records<T: Record>(bsp: &Bsp, limit: usize) -> io::Result<Box<[T]>> {
    bounded_data::<T>(bsp, T::LUMP, limit, T::VERSION).map(boxed_records)
}

fn sky_collision_texinfos(
    bsp: &Bsp,
    checkpoint: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<Box<[bool]>> {
    if bsp.version != 20 {
        return Err(invalid("World sky trace requires BSP version 20"));
    }
    let texdata =
        bounded_data::<TexData>(bsp, lump::TEXDATA, MAX_COLLISION_TEXDATA, TexData::VERSION)?;
    let texinfos =
        bounded_data::<TexInfo>(bsp, lump::TEXINFO, MAX_COLLISION_TEXINFO, TexInfo::VERSION)?;
    if texdata.is_empty() || texinfos.is_empty() {
        return Err(invalid("World sky trace requires collision texture data"));
    }
    let mut material_sky = vec![false; texdata.len() / size_of::<TexData>()];
    let mut materials = Vec::with_capacity(texinfos.len() / size_of::<TexInfo>());
    for record in texinfos.as_chunks::<{ size_of::<TexInfo>() }>().0 {
        checkpoint()?;
        let texinfo: TexInfo = bytemuck::pod_read_unaligned(record);
        let material = usize::try_from(texinfo.texdata)
            .map_err(|_| invalid("World sky trace has an invalid texture data index"))?;
        let sky = material_sky
            .get_mut(material)
            .ok_or_else(|| invalid("World sky trace has an invalid texture data index"))?;
        *sky |= texinfo.flags & surf::SKY != 0;
        materials.push(material);
    }
    Ok(materials
        .into_iter()
        .map(|index| material_sky[index])
        .collect())
}

fn opaque_displacement_bounds(
    bsp: &Bsp,
    model: Model,
    tree: WorldTree<'_>,
    checkpoint: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<Box<[DisplacementBounds]>> {
    let infos = bounded_data::<DisplacementInfo>(
        bsp,
        lump::DISPINFO,
        MAX_DISPLACEMENTS,
        DisplacementInfo::VERSION,
    )?;
    let vertices = bounded_data::<DisplacementVertex>(
        bsp,
        lump::DISP_VERTS,
        MAX_DISPLACEMENT_VERTICES,
        DisplacementVertex::VERSION,
    )?;
    if infos.is_empty() {
        if !vertices.is_empty() {
            return Err(invalid(
                "World opaque displacement vertices have no owning info records",
            ));
        }
        return Ok(Box::default());
    }

    let face_slot = if bsp.lump(lump::FACES_HDR).data.is_empty() {
        lump::FACES
    } else {
        lump::FACES_HDR
    };
    let version = bsp.lump(face_slot).version;
    if ![0, Face::VERSION].contains(&version) {
        return Err(invalid(
            "Unsupported world opaque displacement face version",
        ));
    }
    let faces = bounded_data::<Face>(bsp, face_slot, MAX_LIGHTING_FACES, version)?;
    let surfedges = displacement_ranges::<i32>(bsp, lump::SURFEDGES)?;
    let edges = displacement_ranges::<Edge>(bsp, lump::EDGES)?;
    let corners = displacement_ranges::<[f32; 3]>(bsp, lump::VERTEXES)?;
    let triangle_count = if bsp.version == 20 {
        let triangles = bounded_data::<DisplacementTriangle>(
            bsp,
            lump::DISP_TRIS,
            MAX_DISPLACEMENT_TRIANGLES,
            DisplacementTriangle::VERSION,
        )?;
        Some(triangles.len() / size_of::<DisplacementTriangle>())
    } else {
        None
    };
    let face_count = usize::try_from(model.face_count)
        .map_err(|_| invalid("World opaque trace has an invalid world face count"))?;
    let world_faces = checked_range(
        model.first_face,
        face_count,
        faces.len() / size_of::<Face>(),
    )?;
    let mut bounds = Vec::new();
    let mut link_work = MAX_PREPARED_REFERENCES;
    let mut next_vertex = Some(0);
    let mut next_triangle = Some(0);
    for (ordinal, bytes) in infos
        .as_chunks::<{ size_of::<DisplacementInfo>() }>()
        .0
        .iter()
        .enumerate()
    {
        checkpoint()?;
        let info: DisplacementInfo = bytemuck::pod_read_unaligned(bytes);
        let native_ranges = next_vertex == usize::try_from(info.vertex_start).ok()
            && next_triangle == usize::try_from(info.triangle_start).ok()
            && next_vertex.is_some()
            && next_triangle.is_some();
        next_vertex = next_vertex
            .filter(|_| native_ranges)
            .and_then(|start| start.checked_add(info.vertex_count().ok()?));
        next_triangle = next_triangle
            .filter(|_| native_ranges)
            .and_then(|start| start.checked_add(info.triangle_count().ok()?));
        if info.contents & MASK_OPAQUE == 0 {
            continue;
        }
        let face = read_at::<Face>(faces, usize::from(info.face))?;
        if face.edge_count != 4 || usize::try_from(face.dispinfo) != Ok(ordinal) {
            return Err(invalid(
                "World opaque displacement base must be its owning quad",
            ));
        }
        let range = checked_range(face.first_edge, 4, surfedges.len() / size_of::<i32>())?;
        let mut base_min = [f64::INFINITY; 3];
        let mut base_max = [f64::NEG_INFINITY; 3];
        let mut starts = [0; 4];
        let mut ends = [0; 4];
        let mut quad = [[0.0; 3]; 4];
        for (corner, index) in range.enumerate() {
            let index = read_at::<i32>(surfedges, index)?;
            let edge = read_at::<Edge>(edges, index.unsigned_abs() as usize)?;
            starts[corner] = edge.0[usize::from(index < 0)];
            ends[corner] = edge.0[usize::from(index >= 0)];
            let point = read_at::<[f32; 3]>(corners, usize::from(starts[corner]))?;
            check_point(point)?;
            quad[corner] = point;
            expand_bounds(&mut base_min, &mut base_max, point.map(f64::from));
        }
        if (0..4).any(|corner| ends[corner] != starts[(corner + 1) % 4]) {
            return Err(invalid(
                "World opaque displacement base edges are not a closed quad",
            ));
        }
        let range = checked_range(
            info.vertex_start,
            info.vertex_count()?,
            vertices.len() / size_of::<DisplacementVertex>(),
        )?;
        let no_ray = info
            .flags()
            .is_some_and(|flags| flags & DISPLACEMENT_NO_RAY != 0);
        let mut active_vertices = None;
        if !no_ray
            && native_ranges
            && matches!(info.power, 2 | 3)
            && world_faces.contains(&usize::from(info.face))
            && triangle_count
                .zip(next_triangle)
                .is_some_and(|(count, end)| end <= count)
        {
            active_vertices = Some(Vec::with_capacity(range.len()));
        }
        let mut offset_min = [f64::INFINITY; 3];
        let mut offset_max = [f64::NEG_INFINITY; 3];
        for index in range {
            checkpoint()?;
            let vertex = read_at::<DisplacementVertex>(vertices, index)?;
            if let Some(vertices) = &mut active_vertices {
                vertices.push(vertex);
            }
            let offset = vertex
                .direction
                .map(|direction| f64::from(direction) * f64::from(vertex.distance));
            if offset
                .into_iter()
                .any(|value| !value.is_finite() || value.abs() > f64::from(COORDINATE_LIMIT))
            {
                return Err(invalid(
                    "World opaque displacement offset is outside finite Source bounds",
                ));
            }
            expand_bounds(&mut offset_min, &mut offset_max, offset);
        }
        let regular = if let Some(vertices) = active_vertices {
            let data = Displacements {
                infos: vec![DisplacementInfo {
                    vertex_start: 0,
                    ..info
                }],
                vertices,
                triangles: Vec::new(),
            };
            RegularDisplacement::prepare(&data, quad, tree, &mut link_work, checkpoint)?
        } else {
            None
        };
        // A displaced vertex starts within the quad's convex bounds. Include
        // every stored offset, native tree padding, trace epsilon and f32 rounding.
        let margins: [f64; 3] = std::array::from_fn(|axis| {
            let base = base_min[axis].abs().max(base_max[axis].abs());
            let offset = offset_min[axis].abs().max(offset_max[axis].abs());
            DISPLACEMENT_LEAF_PADDING
                + f64::from(DIST_EPSILON)
                + 16.0 * f64::from(f32::EPSILON) * (base + offset)
        });
        bounds.push(DisplacementBounds {
            bounds: Bounds {
                mins: std::array::from_fn(|axis| {
                    (base_min[axis] + offset_min[axis] - margins[axis]) as f32
                }),
                maxs: std::array::from_fn(|axis| {
                    (base_max[axis] + offset_max[axis] + margins[axis]) as f32
                }),
            },
            no_ray,
            regular,
        });
    }
    Ok(bounds.into_boxed_slice())
}

fn displacement_ranges<T: Pod>(bsp: &Bsp, slot: usize) -> io::Result<&[u8]> {
    bounded_data::<T>(bsp, slot, MAX_TERRAIN_REFERENCE_BYTES / size_of::<T>(), 0)
}

fn expand_bounds(mins: &mut [f64; 3], maxs: &mut [f64; 3], point: [f64; 3]) {
    for axis in 0..3 {
        mins[axis] = mins[axis].min(point[axis]);
        maxs[axis] = maxs[axis].max(point[axis]);
    }
}
