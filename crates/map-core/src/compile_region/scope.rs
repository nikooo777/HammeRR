use glam::DVec3;

use super::{Bounds, SHELL_THICKNESS, invalid};
use crate::plane::{BSP_DIST_EPSILON, BSP_MIN_EDGE};
use crate::{EditError, displacement::native::stored_vertex};

pub const MAX_ACTIVE: usize = 8;
const MAX_FRAGMENTS: usize = 4096;
const MAX_SHELL_BRUSHES: usize = 512;

#[derive(Debug, Clone, PartialEq)]
pub struct Scope {
    boxes: Vec<Bounds>,
    envelope: Bounds,
    shell: Vec<Bounds>,
}

impl Scope {
    pub fn new(boxes: Vec<Bounds>) -> Result<Self, EditError> {
        if boxes.len() > MAX_ACTIVE {
            return Err(invalid(format!(
                "enable at most {MAX_ACTIVE} regions for a build"
            )));
        }
        for bounds in &boxes {
            bounds.validate()?;
        }
        let envelope = envelope(&boxes).ok_or_else(|| invalid("select at least one region"))?;
        let shell = if covered(envelope, &boxes) {
            envelope
                .shell()
                .map(|(mins, maxs)| Bounds { mins, maxs })
                .into()
        } else {
            union_shell(&boxes)?
        };
        validate_shell(&shell)?;
        Ok(Self {
            boxes,
            envelope,
            shell,
        })
    }

    pub fn visit_gaps(&self, domain: Bounds, mut visit: impl FnMut(Bounds) -> bool) -> bool {
        outside(domain, &self.boxes, &mut visit)
    }

    pub fn boxes(&self) -> &[Bounds] {
        &self.boxes
    }

    pub fn envelope(&self) -> Bounds {
        self.envelope
    }

    pub fn shell(&self) -> &[Bounds] {
        &self.shell
    }

    pub fn contains(&self, point: DVec3) -> bool {
        self.boxes.iter().any(|bounds| bounds.contains(point))
    }

    pub fn intersects(&self, mins: DVec3, maxs: DVec3) -> bool {
        mins.is_finite()
            && maxs.is_finite()
            && mins.cmple(maxs).all()
            && self
                .boxes
                .iter()
                .any(|bounds| bounds.intersects(mins, maxs))
    }

    pub fn covers(&self, mins: DVec3, maxs: DVec3) -> bool {
        mins.cmple(maxs).all()
            && self.envelope.contains(mins)
            && self.envelope.contains(maxs)
            && covered(Bounds { mins, maxs }, &self.boxes)
    }

    pub fn rectangular_intersection(&self, mins: DVec3, maxs: DVec3) -> Option<Bounds> {
        match self.rectangular_intersections(mins, maxs)?.as_slice() {
            [piece] => Some(*piece),
            _ => None,
        }
    }

    pub fn rectangular_intersections(&self, mins: DVec3, maxs: DVec3) -> Option<Vec<Bounds>> {
        self.sheet_intersections(mins, maxs, 2)
    }

    pub fn sheet_intersections(
        &self,
        mins: DVec3,
        maxs: DVec3,
        normal_axis: usize,
    ) -> Option<Vec<Bounds>> {
        let mut pieces = Vec::<Bounds>::new();
        for mut piece in self.intersections(mins, maxs, normal_axis)? {
            while let Some(index) = pieces
                .iter()
                .position(|other| other.intersects(piece.mins, piece.maxs))
            {
                piece = enclose(piece, pieces.swap_remove(index));
            }
            pieces.push(piece);
        }
        if pieces.iter().any(|piece| {
            piece.mins[normal_axis] == piece.maxs[normal_axis] || !covered(*piece, &self.boxes)
        }) {
            return None;
        }
        sort_bounds(&mut pieces);
        Some(pieces)
    }

    fn intersections(&self, mins: DVec3, maxs: DVec3, normal_axis: usize) -> Option<Vec<Bounds>> {
        if normal_axis >= 3 || !mins.is_finite() || !maxs.is_finite() || !mins.cmplt(maxs).all() {
            return None;
        }
        let [u, v] = crate::plane::tangent_axes(normal_axis);
        let mut pieces = Vec::new();
        for bounds in &self.boxes {
            let mins = mins.max(bounds.mins);
            let maxs = maxs.min(bounds.maxs);
            // A face contact can select a terrain sheet or liquid top.
            if mins[u] < maxs[u] && mins[v] < maxs[v] && mins[normal_axis] <= maxs[normal_axis] {
                pieces.push(Bounds { mins, maxs });
            }
        }
        (!pieces.is_empty()).then_some(pieces)
    }

    pub fn volume_intersections(
        &self,
        mins: DVec3,
        maxs: DVec3,
        normal_axis: usize,
    ) -> Result<Vec<Bounds>, EditError> {
        if let Some(rectangles) = self.sheet_intersections(mins, maxs, normal_axis) {
            return Ok(rectangles);
        }
        let intersections = self
            .intersections(mins, maxs, normal_axis)
            .ok_or_else(|| invalid("keep a positive brush volume"))?;
        let (mut volumes, contacts): (Vec<_>, Vec<_>) = intersections
            .into_iter()
            .partition(|b| b.mins[normal_axis] < b.maxs[normal_axis]);
        if contacts.iter().any(|&face| !covered(face, &volumes)) {
            return Err(invalid(
                "a region touches a face without keeping the volume. Move the boundary clear of that face",
            ));
        }
        sort_bounds(&mut volumes);
        let mut pieces = Vec::new();
        for (index, &volume) in volumes.iter().enumerate() {
            if !outside(volume, &volumes[..index], &mut |part| {
                if pieces.len() == MAX_FRAGMENTS {
                    return false;
                }
                pieces.push(part);
                true
            }) {
                return Err(invalid(format!(
                    "volume cuts exceed {MAX_FRAGMENTS} fragments. Simplify the active regions"
                )));
            }
        }
        coalesce(&mut pieces);
        sort_bounds(&mut pieces);
        Ok(pieces)
    }
}

fn enclose(a: Bounds, b: Bounds) -> Bounds {
    Bounds {
        mins: a.mins.min(b.mins),
        maxs: a.maxs.max(b.maxs),
    }
}

pub(super) fn envelope(boxes: &[Bounds]) -> Option<Bounds> {
    boxes.iter().copied().reduce(enclose)
}

fn covered(query: Bounds, boxes: &[Bounds]) -> bool {
    outside(query, boxes, &mut |_| false)
}

// Peel off slabs at each cutter face. Only a degenerate query axis needs
// inclusive overlap, since a face contact cannot cover a positive interval.
pub(crate) fn outside(
    mut part: Bounds,
    cutters: &[Bounds],
    visit: &mut impl FnMut(Bounds) -> bool,
) -> bool {
    let Some((index, cut)) = cutters.iter().enumerate().find(|(_, cut)| {
        (0..3).all(|axis| {
            if part.mins[axis] == part.maxs[axis] {
                cut.mins[axis] <= part.mins[axis] && part.maxs[axis] <= cut.maxs[axis]
            } else {
                cut.mins[axis] < part.maxs[axis] && part.mins[axis] < cut.maxs[axis]
            }
        })
    }) else {
        return visit(part);
    };
    let rest = &cutters[index + 1..];
    for axis in 0..3 {
        if part.mins[axis] < cut.mins[axis] {
            let mut slab = part;
            slab.maxs[axis] = cut.mins[axis];
            if !outside(slab, rest, visit) {
                return false;
            }
            part.mins[axis] = cut.mins[axis];
        }
        if part.maxs[axis] > cut.maxs[axis] {
            let mut slab = part;
            slab.mins[axis] = cut.maxs[axis];
            if !outside(slab, rest, visit) {
                return false;
            }
            part.maxs[axis] = cut.maxs[axis];
        }
    }
    true
}

fn sort_bounds(boxes: &mut [Bounds]) {
    boxes.sort_unstable_by(|a, b| {
        let key = |bounds: &Bounds| (bounds.mins.to_array(), (-bounds.maxs).to_array());
        key(a).partial_cmp(&key(b)).unwrap()
    });
}

fn union_shell(boxes: &[Bounds]) -> Result<Vec<Bounds>, EditError> {
    let mut cutters = boxes.to_vec();
    sort_bounds(&mut cutters);
    let mut shell = Vec::new();
    let margin = DVec3::splat(SHELL_THICKNESS);
    for index in 0..cutters.len() {
        let expanded = Bounds {
            mins: cutters[index].mins - margin,
            maxs: cutters[index].maxs + margin,
        };
        if !outside(expanded, &cutters, &mut |slab| {
            if shell.len() == MAX_FRAGMENTS {
                return false;
            }
            shell.push(slab);
            true
        }) {
            return Err(invalid(format!(
                "sealing exceeds {MAX_FRAGMENTS} fragments; simplify the active regions"
            )));
        }
        // Later expansions must exclude both this box and its completed shell.
        cutters[index] = expanded;
    }
    coalesce(&mut shell);
    if shell.len() > MAX_SHELL_BRUSHES {
        return Err(invalid(format!(
            "sealing needs more than {MAX_SHELL_BRUSHES} brushes; simplify the active regions"
        )));
    }
    Ok(shell)
}

fn coalesce(pieces: &mut Vec<Bounds>) {
    loop {
        let before = pieces.len();
        for axis in (0..3).rev() {
            let [i, j] = crate::plane::tangent_axes(axis);
            let face = |b: &Bounds| [b.mins[i], b.maxs[i], b.mins[j], b.maxs[j]];
            pieces.sort_unstable_by(|a, b| {
                face(a)
                    .partial_cmp(&face(b))
                    .unwrap()
                    .then_with(|| a.mins[axis].total_cmp(&b.mins[axis]))
            });
            pieces.dedup_by(|next, previous| {
                if previous.maxs[axis] == next.mins[axis] && face(previous) == face(next) {
                    previous.maxs[axis] = next.maxs[axis];
                    return true;
                }
                false
            });
        }
        if before == pieces.len() {
            return;
        }
    }
}

fn validate_shell(shell: &[Bounds]) -> Result<(), EditError> {
    for slab in shell {
        for point in [slab.mins, slab.maxs] {
            let stored = stored_vertex(point);
            for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                let coord = point[axis];
                if stored[axis] != coord
                    || (coord != coord.round() && (coord - coord.round()).abs() < BSP_DIST_EPSILON)
                {
                    return Err(invalid(format!(
                        "the seal at {name} = {coord} would move at BSP precision. Align the region to the grid"
                    )));
                }
            }
        }
    }
    for axis in 0..3 {
        let mut planes = shell
            .iter()
            .flat_map(|slab| [slab.mins[axis], slab.maxs[axis]])
            .collect::<Vec<_>>();
        planes.sort_unstable_by(f64::total_cmp);
        if planes
            .windows(2)
            .any(|pair| pair[0] != pair[1] && pair[1] - pair[0] <= BSP_MIN_EDGE)
        {
            return Err(invalid(format!(
                "distinct sealing planes need more than {BSP_MIN_EDGE} units of separation for BSP portals; align nearby region boundaries or separate them"
            )));
        }
    }
    Ok(())
}
