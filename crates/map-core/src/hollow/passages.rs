use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use glam::{DVec2, DVec3};
use source_formats::vmf::{Side, Solid};

use super::{Opening, Source, SourceFace, Spec, invalid};
use crate::primitive::{Axis, MAX_COORDINATE, MIN_SIZE, PolygonSpec};
use crate::subobject::{EPSILON, MIN_EDGE, roundoff_tolerance};
use crate::surface::FaceId;
use crate::{Document, EditError, ObjectId, Plane, carve, clip};

#[derive(Debug, Copy, Clone, Default, PartialEq)]
pub struct PassageSize {
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub offset: f64,
    pub sill: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Passages {
    pub common: PassageSize,
    pub overrides: BTreeMap<[u32; 2], PassageSize>,
}

impl Passages {
    pub fn customize(&mut self, mut pair: [u32; 2], size: PassageSize) -> Result<(), EditError> {
        pair.sort_unstable();
        let [a, b] = pair;
        if a == b {
            return Err(invalid("A passage needs two different brushes."));
        }
        if self.overrides.len() >= super::MAX_BRUSHES * (super::MAX_BRUSHES - 1) / 2 {
            return Err(invalid("Too many pairs for the selected brushes."));
        }
        let Entry::Vacant(entry) = self.overrides.entry(pair) else {
            return Err(invalid(format!(
                "Specify the passage between brushes {a} and {b} only once."
            )));
        };
        entry.insert(size);
        Ok(())
    }
}

impl PassageSize {
    fn validate(self) -> Result<(), EditError> {
        for (name, value) in [("width", self.width), ("height", self.height)] {
            if value.is_some_and(|v| !v.is_finite() || v <= MIN_EDGE) {
                return Err(invalid(format!(
                    "Passage {name} must exceed {MIN_EDGE} units. Leave it blank to fit."
                )));
            }
        }
        if !self.offset.is_finite() {
            return Err(invalid("The passage offset must be finite."));
        }
        if self.width.is_none() && self.offset != 0.0 {
            return Err(invalid("Set a width before shifting a passage."));
        }
        if !self.sill.is_finite() || (self.sill != 0.0 && self.sill <= MIN_EDGE) {
            return Err(invalid(format!(
                "The passage sill must be zero or higher than {MIN_EDGE} units."
            )));
        }
        Ok(())
    }

    fn fit(self, space: DVec2, roundoff: f64) -> Result<(f64, f64, f64), EditError> {
        let limit = |name: &str, value: f64, maximum: f64| {
            let gap = maximum - value;
            if gap.abs() <= roundoff {
                return Ok(maximum);
            }
            if gap < 0.0 {
                return Err(invalid(format!(
                    "The maximum {name} is about {maximum:.3} units."
                )));
            }
            if gap <= MIN_EDGE {
                return Err(invalid(format!(
                    "The {name} leaves a sliver. Fit the edge or leave more than {MIN_EDGE} units."
                )));
            }
            Ok(value)
        };
        let clear = space.y - self.sill;
        if clear <= MIN_EDGE {
            return Err(invalid(format!(
                "Lower the sill. The clear height before the sill is about {:.3} units.",
                space.y
            )));
        }
        let width = limit("width", self.width.unwrap_or(space.x), space.x)?;
        let height = limit("height above the sill", self.height.unwrap_or(clear), clear)?;
        let offset = limit(
            "offset in either direction",
            self.offset.abs(),
            (space.x - width) * 0.5,
        )?;
        Ok((width, height, offset.copysign(self.offset)))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Passage {
    pub faces: [FaceId; 2],
    pub center: DVec3,
    pub width: f64,
    pub height: f64,
    across: DVec3,
}

const AXIS_EPSILON: f64 = 1e-12;

fn is_vertical_wall(normal: DVec3) -> bool {
    normal.z.abs() <= AXIS_EPSILON
}

impl Passage {
    pub fn pair(&self) -> [u32; 2] {
        self.faces.map(|face| face.solid)
    }

    pub(super) fn opening(&self, solid: u32, thickness: f64) -> Option<Opening> {
        let index = self.faces.iter().position(|f| f.solid == solid)?;
        let normal = self.across.cross(DVec3::Z);
        let inward = if index == 0 { -normal } else { normal };
        Some(Opening {
            side: self.faces[index].side,
            center: self.center + inward * thickness,
            to_brush: Some(self.faces[1 - index].solid),
        })
    }
}

fn separates(a: &Source, b: &Source) -> bool {
    a.faces.iter().any(|face| {
        b.faces
            .iter()
            .flat_map(|f| &f.ring)
            .all(|&p| face.plane.distance_to(p) >= -EPSILON)
    })
}

fn bounds(ring: &[DVec3], across: DVec3) -> (DVec2, DVec2) {
    ring.iter().fold((DVec2::MAX, DVec2::MIN), |(lo, hi), &p| {
        let point = DVec2::new(p.dot(across), p.z);
        (lo.min(point), hi.max(point))
    })
}

fn require_upright(room: &Source) -> Result<(), EditError> {
    if room.faces.iter().any(|face| {
        let n = face.plane.normal;
        !is_vertical_wall(n) && n.truncate().length() > AXIS_EPSILON
    }) {
        return Err(invalid(format!(
            "Brush {} needs vertical walls and a flat top and bottom.",
            room.solid.id
        )));
    }
    Ok(())
}

fn corridor_source(document: &Document, id: u32) -> Result<Source<'_>, EditError> {
    let room = super::source(document, id)?;
    if room.owner != ObjectId::Solid(id) {
        return Err(invalid("Select a wall on a world brush."));
    }
    super::require_flat_faces(room.solid)?;
    require_upright(&room)?;
    Ok(room)
}

pub fn corridor_walls(document: &Document, id: u32) -> Result<Vec<(FaceId, DVec3)>, EditError> {
    Ok(corridor_source(document, id)?
        .faces
        .into_iter()
        .filter(|face| is_vertical_wall(face.plane.normal) && face.ring.len() == 4)
        .map(|face| (face.id, face.plane.normal))
        .collect())
}

pub fn corridor(
    document: &Document,
    wall: FaceId,
    length: f64,
    width: Option<f64>,
    offset: f64,
    material: &str,
) -> Result<PolygonSpec, EditError> {
    let room = corridor_source(document, wall.solid)?;
    let face = room
        .faces
        .iter()
        .find(|f| f.id == wall)
        .ok_or_else(|| invalid(format!("Brush {} has no face {}.", wall.solid, wall.side)))?;
    let normal = face.plane.normal;
    let wrong_wall = || invalid("Select a vertical rectangular wall.");
    if !is_vertical_wall(normal) || face.ring.len() != 4 {
        return Err(wrong_wall());
    }
    let right = normal.cross(DVec3::Z).normalize();
    let (lo, hi) = bounds(&face.ring, right);
    let span = hi.x - lo.x;
    let edge = |x: f64| {
        let bottom = face
            .ring
            .iter()
            .find(|p| (p.z - lo.y).abs() <= EPSILON && (p.dot(right) - x).abs() <= EPSILON)
            .ok_or_else(wrong_wall)?;
        let top = bottom.truncate().extend(hi.y);
        if !face.ring.iter().any(|p| p.abs_diff_eq(top, EPSILON)) {
            return Err(wrong_wall());
        }
        Ok(bottom.truncate())
    };
    let left_end = edge(lo.x)?;
    let right_end = edge(hi.x)?;
    if !offset.is_finite() {
        return Err(invalid("The corridor offset must be finite."));
    }
    let width = width.unwrap_or(span);
    for (name, value) in [("length", length), ("width", width)] {
        if !value.is_finite() || value < MIN_SIZE {
            return Err(invalid(format!(
                "Corridor {name} must be finite and at least {MIN_SIZE} units."
            )));
        }
    }
    let roundoff = roundoff_tolerance(left_end.abs().max(right_end.abs()).max_element());
    if width - span > roundoff {
        return Err(invalid(format!(
            "This wall is about {span:.3} units wide. Reduce the corridor width or leave it blank."
        )));
    }
    let margin = (span - width).max(0.0) * 0.5;
    if offset.abs() - margin > roundoff {
        return Err(invalid(format!(
            "The corridor extends past the wall. The offset limit is about ±{margin:.3} units."
        )));
    }
    let right = right.truncate();
    let inset = |gap: f64| {
        if gap <= roundoff {
            DVec2::ZERO
        } else {
            right * gap
        }
    };
    let a = left_end + inset(margin + offset);
    let b = right_end - inset(margin - offset);
    if (b - a).normalize().distance(right) > AXIS_EPSILON {
        return Err(invalid(
            "Cannot align the corridor precisely. Increase the width or choose another wall.",
        ));
    }
    let travel = normal.truncate() * length;
    Ok(PolygonSpec {
        outline: vec![a, b, b + travel, a + travel],
        axis: Axis::Z,
        base: lo.y,
        depth: hi.y - lo.y,
        material: material.into(),
    })
}

fn contact(
    a: &Source,
    b: &Source,
    spec: &Spec,
    size: PassageSize,
) -> Result<Option<Passage>, EditError> {
    let pair = || format!("Brushes {} and {}", a.solid.id, b.solid.id);
    if !separates(a, b) && !separates(b, a) {
        return Err(invalid(format!(
            "{} overlap. Align their outside walls.",
            pair()
        )));
    }
    for left in &a.faces {
        let normal = left.plane.normal;
        if !is_vertical_wall(normal) {
            continue;
        }
        let across = DVec3::Z.cross(normal).normalize();
        let (min, max) = bounds(&left.ring, across);
        for right in &b.faces {
            if (normal + right.plane.normal).length() > AXIS_EPSILON
                || right
                    .ring
                    .iter()
                    .any(|&p| left.plane.distance_to(p).abs() > EPSILON)
            {
                continue;
            }
            let (other_min, other_max) = bounds(&right.ring, across);
            if (max.min(other_max) - min.max(other_min)).min_element() <= EPSILON {
                continue;
            }
            let roundoff = roundoff_tolerance(
                left.ring
                    .iter()
                    .chain(&right.ring)
                    .map(|p| p.abs().max_element())
                    .fold(0.0, f64::max),
            );
            let mut ring = left.ring.clone();
            for (room, wall) in [(a, left), (b, right)] {
                if spec.open_faces.contains(&wall.id) {
                    return Err(invalid(format!(
                        "Brush {}: clear face {} under Leave open before cutting a passage.",
                        wall.id.solid, wall.id.side
                    )));
                }
                ring = through_wall(ring, room, wall, spec, roundoff);
            }
            let (lo, hi) = bounds(&ring, across);
            let space = hi - lo;
            if space.min_element() <= MIN_EDGE {
                return Err(invalid(format!(
                    "{} have no clear passage. Reduce the wall thickness or extend the contact.",
                    pair()
                )));
            }
            let (width, height, offset) = size
                .fit(space, roundoff)
                .map_err(|e| invalid(format!("{}: {e}", pair())))?;
            // Sources are sorted by brush ID. Across points left looking out of the first room.
            let center = normal * left.plane.dist
                + across * (lo.x + space.x * 0.5 - offset)
                + DVec3::Z * (lo.y + size.sill + height * 0.5);
            return Ok(Some(Passage {
                faces: [left.id, right.id],
                center,
                width,
                height,
                across,
            }));
        }
    }
    Ok(None)
}

fn through_wall(
    mut ring: Vec<DVec3>,
    room: &Source,
    wall: &SourceFace,
    spec: &Spec,
    roundoff: f64,
) -> Vec<DVec3> {
    let travel = -wall.plane.normal * spec.thickness;
    for face in &room.faces {
        if face.id == wall.id {
            continue;
        }
        let mut limit = face.plane;
        if !spec.open_faces.contains(&face.id) {
            limit.dist -= spec.thickness;
        }
        // The opening must fit at both ends of the wall, including at angled corners.
        limit.dist -= limit.normal.dot(travel).max(0.0);
        ring = limit.clip_behind_with_epsilon(&ring, roundoff);
    }
    ring
}

pub(super) fn plan(
    sources: &[Source],
    spec: &Spec,
    settings: &Passages,
) -> Result<Vec<Passage>, EditError> {
    if spec.outward {
        return Err(invalid("Use Inside walls to cut passages."));
    }
    if sources.len() < 2 {
        return Err(invalid(
            "Select at least two touching brushes to cut passages.",
        ));
    }
    settings.common.validate()?;
    for ([a, b], size) in &settings.overrides {
        size.validate()
            .map_err(|e| invalid(format!("Brushes {a} and {b}: {e}")))?;
    }
    for room in sources {
        require_upright(room)?;
    }
    let mut passages = Vec::new();
    for (i, room) in sources.iter().enumerate() {
        for other in &sources[i + 1..] {
            let pair = [room.solid.id, other.solid.id];
            let size = settings
                .overrides
                .get(&pair)
                .copied()
                .unwrap_or(settings.common);
            if let Some(passage) = contact(room, other, spec, size)? {
                passages.push(passage);
            }
        }
    }
    if let Some([a, b]) = settings
        .overrides
        .keys()
        .find(|&&pair| !passages.iter().any(|p| p.pair() == pair))
    {
        return Err(invalid(format!(
            "No passage between brushes {a} and {b}. Select both brushes and join their walls."
        )));
    }
    let mut linked = BTreeSet::from([sources[0].solid.id]);
    loop {
        let before = linked.len();
        for passage in &passages {
            let ends = passage.pair();
            if ends.iter().any(|id| linked.contains(id)) {
                linked.extend(ends);
            }
        }
        if linked.len() == before {
            break;
        }
    }
    if let Some(room) = sources.iter().find(|room| !linked.contains(&room.solid.id)) {
        return Err(invalid(format!(
            "Brush {} is disconnected. Join the selected brushes along vertical walls.",
            room.solid.id
        )));
    }
    Ok(passages)
}

fn jamb(solid: &Solid, plane: Plane, wall: &Side) -> Result<Solid, clip::HalfError> {
    let mut part = clip::checked_half(solid, plane, &wall.material)?;
    part.sides.last_mut().unwrap().lightmap_scale = wall.lightmap_scale;
    Ok(part)
}

pub(super) fn cut_wall(
    part: Solid,
    wall: &Side,
    passages: &[Passage],
    parts: &mut Vec<Solid>,
    remaining: usize,
) -> Result<(), EditError> {
    let face = FaceId {
        solid: part.id,
        side: wall.id,
    };
    let mut pieces = vec![part];
    let limit =
        || invalid("Hollowing would create more than 256 wall brushes. Use a smaller selection.");
    let mut openings = passages.iter().filter(|p| p.faces.contains(&face));
    while let Some(passage) = openings.next() {
        let mut next = Vec::new();
        let mut axes = [(passage.across, passage.width), (DVec3::Z, passage.height)];
        // Separate stacked openings before a jamb can split the next opening.
        if openings.clone().any(|other| {
            (other.center - passage.center).dot(passage.across).abs()
                < (passage.width + other.width) * 0.5
        }) && openings.clone().all(|other| {
            (other.center.z - passage.center.z).abs() >= (passage.height + other.height) * 0.5
        }) {
            axes.swap(0, 1);
        }
        let planes = axes.into_iter().flat_map(|(axis, size)| {
            [axis, -axis].map(|normal| {
                (
                    Plane {
                        normal,
                        dist: normal.dot(passage.center) + size * 0.5,
                    },
                    wall,
                )
            })
        });
        for piece in &pieces {
            let cut = carve::subtract_planes(
                piece,
                planes.clone(),
                roundoff_tolerance(MAX_COORDINATE),
                jamb,
            )
            .map_err(|error| {
                let [a, b] = passage.pair();
                invalid(format!(
                    "Passage between brushes {a} and {b}, wall {}: {error}",
                    face.side
                ))
            })?;
            next.extend(cut);
            if parts.len() + next.len() > remaining {
                return Err(limit());
            }
        }
        pieces = next;
    }
    if parts.len() + pieces.len() > remaining {
        return Err(limit());
    }
    parts.extend(pieces);
    Ok(())
}
