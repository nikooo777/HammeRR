use std::collections::BTreeSet;

use glam::{DVec2, DVec3};
use source_formats::vmf::{Side, Solid};

use super::{Opening, Source, SourceFace, Spec, invalid};
use crate::primitive::{Axis, MIN_SIZE, PolygonSpec};
use crate::subobject::{EPSILON, MIN_EDGE, roundoff_tolerance};
use crate::surface::FaceId;
use crate::{Document, EditError, ObjectId, Plane, carve, clip};

#[derive(Debug, Copy, Clone, PartialEq)]
pub struct PassageSize {
    pub width: Option<f64>,
    pub height: Option<f64>,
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
            let mut ring = left.ring.clone();
            for (room, wall) in [(a, left), (b, right)] {
                if spec.open_faces.contains(&wall.id) {
                    return Err(invalid(format!(
                        "Brush {}: clear face {} under Leave open before cutting a passage.",
                        wall.id.solid, wall.id.side
                    )));
                }
                ring = through_wall(ring, room, wall, spec);
            }
            let (lo, hi) = bounds(&ring, across);
            let space = hi - lo;
            if space.min_element() <= MIN_EDGE {
                return Err(invalid(format!(
                    "{} have no clear passage. Reduce the wall thickness or extend the contact.",
                    pair()
                )));
            }
            let width = size.width.unwrap_or(space.x);
            let height = size.height.unwrap_or(space.y);
            if width > space.x + EPSILON || height > space.y + EPSILON {
                return Err(invalid(format!(
                    "{} have about {:.3} × {:.3} units. Reduce the size or leave it blank to fit.",
                    pair(),
                    space.x,
                    space.y
                )));
            }
            let center = normal * left.plane.dist
                + across * (lo.x + space.x * 0.5)
                + DVec3::Z * (lo.y + height * 0.5);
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

fn through_wall(mut ring: Vec<DVec3>, room: &Source, wall: &SourceFace, spec: &Spec) -> Vec<DVec3> {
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
        ring = limit.clip_behind_with_epsilon(&ring, EPSILON);
    }
    ring
}

pub(super) fn plan(
    sources: &[Source],
    spec: &Spec,
    size: PassageSize,
) -> Result<Vec<Passage>, EditError> {
    if spec.outward {
        return Err(invalid("Use Inside walls to cut passages."));
    }
    if sources.len() < 2 {
        return Err(invalid(
            "Select at least two touching brushes to cut passages.",
        ));
    }
    for (name, value) in [("width", size.width), ("height", size.height)] {
        if value.is_some_and(|v| !v.is_finite() || v <= MIN_EDGE) {
            return Err(invalid(format!(
                "Passage {name} must exceed {MIN_EDGE} units. Leave it blank to fit."
            )));
        }
    }
    for room in sources {
        require_upright(room)?;
    }
    let mut passages = Vec::new();
    for (i, room) in sources.iter().enumerate() {
        for other in &sources[i + 1..] {
            if let Some(passage) = contact(room, other, spec, size)? {
                passages.push(passage);
            }
        }
    }
    let mut linked = BTreeSet::from([sources[0].solid.id]);
    loop {
        let before = linked.len();
        for passage in &passages {
            let ends = passage.faces.map(|face| face.solid);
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
    for passage in passages.iter().filter(|p| p.faces.contains(&face)) {
        let mut next = Vec::new();
        let planes = [(passage.across, passage.width), (DVec3::Z, passage.height)]
            .into_iter()
            .flat_map(|(axis, size)| {
                [axis, -axis].map(|normal| {
                    (
                        Plane {
                            normal,
                            dist: normal.dot(passage.center) + size * 0.5,
                        },
                        wall,
                    )
                })
            })
            .collect::<Vec<_>>();
        for piece in &pieces {
            next.extend(carve::subtract_planes(
                piece,
                planes.iter().copied(),
                EPSILON,
                jamb,
            )?);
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
