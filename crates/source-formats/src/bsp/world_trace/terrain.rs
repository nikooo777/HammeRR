use std::collections::VecDeque;
use std::io;

use super::{
    Bounds, BrushIntersection, DISPLACEMENT_LEAF_PADDING, DIST_EPSILON, Node, Plane, Segment,
    WorldTree, consume, dot,
};
use crate::bsp::{Displacements, NativeDisplacementProfile, NativeDisplacementRounding};

const MIN_TRIANGLE_DETERMINANT: f64 = 1e-6;
const POINT_TRIANGLE_ENDPOINT_TOLERANCE: f32 = 0.001;
const TRIANGLE_WORK: usize = 16;
const LEAF_LINK_QUEUE_CAPACITY: usize = 1024;

pub(super) struct RegularDisplacement {
    positions: Box<[[f32; 3]]>,
    triangles: Box<[[u16; 3]]>,
    leaves: Box<[u16]>,
    bounds: Bounds,
    projection: GridProjection,
}

enum GridProjection {
    Flat,
    Sloped { ray_axes: u8 },
}

impl RegularDisplacement {
    pub(super) fn prepare(
        data: &Displacements,
        quad: [[f32; 3]; 4],
        tree: WorldTree<'_>,
        remaining: &mut usize,
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<Option<Self>> {
        let profile = |rounding| NativeDisplacementProfile::CssLinux64Build25338318 { rounding };
        let Ok(positions) =
            data.native_positions(0, quad, profile(NativeDisplacementRounding::NearestEven))
        else {
            return Ok(None);
        };
        let Some(projection) = regular_grid(&positions, data.infos[0].grid_size()?) else {
            return Ok(None);
        };
        if !data
            .positions(0, quad)
            .is_ok_and(|display| display == positions)
        {
            return Ok(None);
        }
        for mode in NativeDisplacementRounding::ALL.into_iter().skip(1) {
            checkpoint()?;
            let Ok(alternative) = data.native_positions(0, quad, profile(mode)) else {
                return Ok(None);
            };
            if positions != alternative {
                return Ok(None);
            }
        }
        let triangles = data.infos[0]
            .collision_triangle_indices()?
            .into_iter()
            .map(|[a, b, c]| [a as u16, c as u16, b as u16])
            .collect();
        let mut bounds = point_bounds(&positions);
        bounds.mins = bounds
            .mins
            .map(|value| value - DISPLACEMENT_LEAF_PADDING as f32);
        bounds.maxs = bounds
            .maxs
            .map(|value| value + DISPLACEMENT_LEAF_PADDING as f32);
        let Some(leaves) = linked_leaves(tree, bounds, remaining, checkpoint)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            positions: positions.into_boxed_slice(),
            triangles,
            leaves,
            bounds,
            projection,
        }))
    }

    pub(super) fn retained_bytes(&self) -> usize {
        size_of_val(&*self.positions) + size_of_val(&*self.triangles) + size_of_val(&*self.leaves)
    }

    pub(super) fn linked_to(&self, leaf: usize) -> bool {
        u16::try_from(leaf).is_ok_and(|leaf| self.leaves.binary_search(&leaf).is_ok())
    }

    pub(super) fn proven_hit(
        &self,
        segment: Segment,
        remaining: &mut usize,
    ) -> io::Result<Option<f32>> {
        consume(remaining, 1)?;
        if let GridProjection::Sloped { ray_axes } = self.projection {
            // An axial ray preserves the facing sign of the native normalized plane.
            let axes = segment
                .delta
                .iter()
                .enumerate()
                .fold(0_u8, |mask, (axis, &delta)| {
                    mask | (u8::from(delta != 0.0) << axis)
                });
            if !axes.is_power_of_two() || axes & ray_axes == 0 {
                return Ok(None);
            }
        }
        if matches!(
            self.bounds.brush_intersection(segment)?,
            BrushIntersection::Outside
        ) {
            return Ok(None);
        }
        let inverse = segment.delta.map(|value| {
            if value == 0.0 {
                f32::MAX
            } else {
                value.recip()
            }
        });
        if inverse.iter().any(|value| !value.is_finite()) {
            return Ok(None);
        }
        let mut hit = None;
        for indices in &self.triangles {
            consume(remaining, TRIANGLE_WORK)?;
            let points = indices.map(|index| self.positions[usize::from(index)]);
            if !cell_intersects(point_bounds(&points), segment.start, inverse) {
                continue;
            }
            let Some([fraction, u, v]) = triangle_crossing(segment, points) else {
                return Ok(None);
            };
            if !(0.0..=1.0).contains(&u) || v < 0.0 || u + v > 1.0 {
                continue;
            }
            if u == 0.0 || v == 0.0 || u + v == 1.0 || hit.is_some() {
                return Ok(None);
            }
            hit = Some(fraction);
        }
        Ok(hit)
    }
}

fn regular_grid(positions: &[[f32; 3]], width: usize) -> Option<GridProjection> {
    let first = positions[0].map(f64::from);
    let col_step: [f64; 3] =
        std::array::from_fn(|axis| f64::from(positions[1][axis]) - first[axis]);
    let row_step: [f64; 3] =
        std::array::from_fn(|axis| f64::from(positions[width][axis]) - first[axis]);
    if !positions.iter().enumerate().all(|(index, position)| {
        position.iter().enumerate().all(|(axis, &value)| {
            let expected = first[axis]
                + col_step[axis] * (index % width) as f64
                + row_step[axis] * (index / width) as f64;
            value.abs() <= super::COORDINATE_LIMIT && f64::from(value) == expected
        })
    }) {
        return None;
    }
    let mut ray_axes = 0;
    for height in 0..3 {
        let a = (height + 1) % 3;
        let b = (height + 2) % 3;
        let axial = |col: usize, row: usize| {
            col_step[col].abs() >= 1.0
                && row_step[row].abs() >= 1.0
                && col_step[row] == 0.0
                && row_step[col] == 0.0
        };
        if !axial(a, b) && !axial(b, a) {
            continue;
        }
        // Each triangle must span the same height interval as its native cell.
        match (col_step[height] != 0.0, row_step[height] != 0.0) {
            (false, false) => return Some(GridProjection::Flat),
            (true, true) => {}
            _ => ray_axes |= 1 << height,
        }
    }
    (ray_axes != 0).then_some(GridProjection::Sloped { ray_axes })
}

fn linked_leaves(
    tree: WorldTree<'_>,
    bounds: Bounds,
    remaining: &mut usize,
    checkpoint: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<Option<Box<[u16]>>> {
    let mut pending = VecDeque::from([tree.root]);
    let mut leaves = Vec::new();
    while let Some(reference) = pending.pop_front() {
        checkpoint()?;
        if *remaining == 0 {
            return Ok(None);
        }
        *remaining -= 1;
        if reference < 0 {
            let Ok(index) = u16::try_from(!reference) else {
                return Ok(None);
            };
            leaves.push(index);
            continue;
        }
        let Node {
            plane, children, ..
        } = tree.nodes[reference as usize];
        let Plane { kind, dist, .. } = tree.planes[plane as usize];
        if kind >= 3 {
            return Ok(None);
        }
        let axis = kind as usize;
        if bounds.mins[axis] >= dist {
            pending.push_back(children[0]);
        } else if bounds.maxs[axis] <= dist {
            pending.push_back(children[1]);
        } else {
            pending.extend(children);
        }
        if pending.len() >= LEAF_LINK_QUEUE_CAPACITY {
            return Ok(None);
        }
    }
    leaves.sort_unstable();
    leaves.dedup();
    Ok(Some(leaves.into_boxed_slice()))
}

fn triangle_crossing(segment: Segment, [a, b, c]: [[f32; 3]; 3]) -> Option<[f32; 3]> {
    let first = difference(b, a);
    let second = difference(c, a);
    let normal = cross(first, second);
    if dot(normal, segment.delta) >= 0.0 {
        return None;
    }
    let p = cross(segment.delta, second);
    let determinant = dot(p, first);
    if !determinant.is_finite() || f64::from(determinant.abs()) < MIN_TRIANGLE_DETERMINANT {
        return None;
    }
    let inverse = determinant.recip();
    let from_vertex = difference(segment.start, a);
    let q = cross(from_vertex, first);
    let fraction = dot(q, second) * inverse;
    if !(POINT_TRIANGLE_ENDPOINT_TOLERANCE..1.0 - POINT_TRIANGLE_ENDPOINT_TOLERANCE)
        .contains(&fraction)
    {
        return None;
    }
    let u = dot(p, from_vertex) * inverse;
    let [x, y, z] = segment.delta;
    let v = ((z * q[2] + x * q[0]) + y * q[1]) * inverse;
    (u.is_finite() && v.is_finite()).then_some([fraction, u, v])
}

fn difference(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn point_bounds(points: &[[f32; 3]]) -> Bounds {
    let mut bounds = Bounds {
        mins: points[0],
        maxs: points[0],
    };
    for point in &points[1..] {
        for (axis, &value) in point.iter().enumerate() {
            bounds.mins[axis] = bounds.mins[axis].min(value);
            bounds.maxs[axis] = bounds.maxs[axis].max(value);
        }
    }
    bounds
}

fn cell_intersects(bounds: Bounds, start: [f32; 3], inverse: [f32; 3]) -> bool {
    let mut first = 0.0_f32;
    let mut last = 1.0_f32;
    for axis in 0..3 {
        let min = (bounds.mins[axis] - (start[axis] + DIST_EPSILON)) * inverse[axis];
        let max = (bounds.maxs[axis] + (DIST_EPSILON - start[axis])) * inverse[axis];
        first = first.max(min.min(max));
        last = last.min(min.max(max));
    }
    first <= last
}
