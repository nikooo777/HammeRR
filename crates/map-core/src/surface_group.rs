use std::collections::BTreeSet;

use glam::{DVec2, DVec3};
use source_formats::vmf::{Side, UvAxis};

use crate::plane::BASE_WINDING_EXTENT;
use crate::subobject::roundoff_tolerance;
use crate::surface::{self, EDGE_EPSILON, FaceId, Projection, SurfaceEdit};
use crate::texture_chain::MAX_FACES;
use crate::{BrushGeometry, Document, EditError, ObjectId, Plane, query};

#[derive(Debug, Clone, Copy)]
pub enum Basis {
    Face(FaceId),
    View { right: DVec3, up: DVec3 },
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

fn same_plane(reference: Plane, target: Plane) -> bool {
    reference.normal.dot(target.normal) >= 1.0 - 1e-6
        && (reference.dist - target.dist).abs() <= EDGE_EPSILON
}

struct FlatFace {
    id: FaceId,
    plane: Plane,
    vertices: Vec<DVec3>,
    mins: DVec3,
    maxs: DVec3,
}

impl FlatFace {
    fn lies_in(&self, plane: Plane, epsilon: f64) -> bool {
        self.vertices
            .iter()
            .all(|&p| plane.distance_to(p).abs() <= epsilon)
    }

    fn adjoins(&self, other: &Self, epsilon: f64) -> bool {
        let gap = self.mins.max(other.mins) - self.maxs.min(other.maxs);
        gap.max_element() <= epsilon
            && surface::adjoining_edges(&self.vertices, &other.vertices, epsilon)
    }
}

pub fn connected_faces(
    document: &Document,
    seed: FaceId,
    mut visible: impl FnMut(u32, &Side) -> bool,
) -> Result<Vec<FaceId>, EditError> {
    let vmf = document.vmf();
    vmf.validate_ids().map_err(|e| invalid(e.to_string()))?;
    let solids = match document.owner_of_solid(seed.solid) {
        Some(ObjectId::Solid(_)) => &vmf.world.solids,
        Some(ObjectId::Entity(id)) => {
            let entity = document
                .entity(id)
                .ok_or(EditError::NotFound(ObjectId::Entity(id)))?;
            if entity.hidden {
                return Err(invalid(
                    "Show the brush entity before selecting connected faces.",
                ));
            }
            &entity.solids
        }
        None => return Err(EditError::NotFound(ObjectId::Solid(seed.solid))),
    };
    let side = surface::side(document, seed)
        .ok_or_else(|| invalid("The starting face does not exist."))?;
    let plane = Plane::from_points(side.plane.0)
        .ok_or_else(|| invalid("The starting face has an invalid plane."))?;
    let mut pending = Vec::new();
    for solid in solids {
        if solid.hidden || solid.sides.iter().any(|side| side.displacement.is_some()) {
            continue;
        }
        let candidates: Vec<_> = solid
            .sides
            .iter()
            .enumerate()
            .filter_map(|(index, side)| {
                let target = Plane::from_points(side.plane.0)?;
                (same_plane(plane, target) && visible(solid.id, side)).then_some(index)
            })
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let geometry = BrushGeometry::from_solid(solid)
            .map_err(|error| invalid(format!("Brush {}: {error}", solid.id)))?;
        for face in geometry
            .faces
            .into_iter()
            .filter(|face| candidates.contains(&face.side))
        {
            let (mins, maxs) = query::union(face.vertices.iter().map(|&p| (p, p)))
                .ok_or_else(|| invalid("The face has no corners."))?;
            pending.push(FlatFace {
                id: FaceId {
                    solid: solid.id,
                    side: solid.sides[face.side].id,
                },
                plane: face.plane,
                vertices: face.vertices,
                mins,
                maxs,
            });
        }
    }
    let index = pending
        .iter()
        .position(|face| face.id == seed)
        .ok_or_else(|| invalid("Start on a visible flat face of a brush without terrain."))?;
    let seed = pending.swap_remove(index);
    let epsilon = roundoff_tolerance(BASE_WINDING_EXTENT);
    pending.retain(|face| face.lies_in(seed.plane, epsilon) && seed.lies_in(face.plane, epsilon));
    let mut connected = vec![seed];
    let mut cursor = 0;
    while cursor < connected.len() {
        let mut i = 0;
        while i < pending.len() {
            if connected[cursor].adjoins(&pending[i], epsilon) {
                if connected.len() >= MAX_FACES {
                    return Err(invalid(format!(
                        "Select at most {MAX_FACES} connected faces. Hide some brushes first."
                    )));
                }
                connected.push(pending.swap_remove(i));
            } else {
                i += 1;
            }
        }
        cursor += 1;
    }
    if connected.len() == 1 {
        return Err(invalid(
            "No visible face in the same plane shares an edge with this face.",
        ));
    }
    Ok(connected.into_iter().map(|face| face.id).collect())
}

pub fn project(
    document: &Document,
    faces: &[FaceId],
    basis: Basis,
    size: [u32; 2],
    repeats: DVec2,
) -> Result<Vec<(FaceId, SurfaceEdit)>, EditError> {
    if faces.is_empty() {
        return Err(invalid("Select at least one face"));
    }
    if size.contains(&0)
        || !repeats.is_finite()
        || repeats.min_element() <= 0.0
        || repeats.max_element() > 1024.0
    {
        return Err(invalid(
            "Texture dimensions must be positive and tile repeats must be greater than 0 and at most 1024",
        ));
    }
    let faces: BTreeSet<_> = faces.iter().copied().collect();
    let (mut projection, plane) = match basis {
        Basis::Face(reference) => {
            if !faces.contains(&reference) {
                return Err(invalid(
                    "The reference face must belong to the target selection",
                ));
            }
            let side = surface::side(document, reference)
                .ok_or_else(|| invalid("Reference face does not exist"))?;
            let plane = Plane::from_points(side.plane.0)
                .ok_or_else(|| invalid("Reference face has an invalid plane"))?;
            (
                Projection {
                    u: side.u_axis,
                    v: side.v_axis,
                    rotation: side.rotation,
                },
                Some(plane),
            )
        }
        Basis::View { right, up } => {
            if !right.is_finite()
                || !up.is_finite()
                || right.length_squared() < 1e-12
                || up.length_squared() < 1e-12
            {
                return Err(invalid("View axes must be finite and nonzero"));
            }
            let right = right.normalize();
            let down = -up.normalize();
            if right.dot(down).abs() > 1e-6 {
                return Err(invalid("View axes must be perpendicular"));
            }
            (
                Projection {
                    u: UvAxis {
                        axis: right,
                        offset: 0.0,
                        scale: 1.0,
                    },
                    v: UvAxis {
                        axis: down,
                        offset: 0.0,
                        scale: 1.0,
                    },
                    rotation: 0.0,
                },
                None,
            )
        }
    };
    if !projection.u.axis.is_finite()
        || !projection.v.axis.is_finite()
        || !projection.rotation.is_finite()
        || !projection.u.scale.is_finite()
        || !projection.v.scale.is_finite()
        || projection.u.scale.abs() < 1e-8
        || projection.v.scale.abs() < 1e-8
    {
        return Err(invalid(
            "Reference projection is invalid; align that face first",
        ));
    }
    let mut points = Vec::new();
    for face in &faces {
        let side =
            surface::side(document, *face).ok_or_else(|| invalid("Target face does not exist"))?;
        let target = Plane::from_points(side.plane.0)
            .ok_or_else(|| invalid("Target face has an invalid plane"))?;
        if let Some(plane) = plane
            && !same_plane(plane, target)
        {
            return Err(invalid(
                "These faces do not lie in one plane, facing the same way. Project from the view instead.",
            ));
        }
        let area = projection
            .u
            .axis
            .cross(projection.v.axis)
            .dot(target.normal)
            .abs();
        if area < 1e-8 * projection.u.axis.length() * projection.v.axis.length() || area < 1e-12 {
            return Err(invalid(
                "A target face is edge-on to this projection; change the view or choose different faces",
            ));
        }
        points.extend(surface::face_vertices(document, *face)?);
    }
    for (axis, pixels, repeats) in [
        (&mut projection.u, size[0], repeats.x),
        (&mut projection.v, size[1], repeats.y),
    ] {
        let (lo, hi) = points
            .iter()
            .map(|point| point.dot(axis.axis))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), value| {
                (lo.min(value), hi.max(value))
            });
        if !lo.is_finite() || !hi.is_finite() || hi - lo < 1e-8 {
            return Err(invalid("Texture axis does not span the selected faces"));
        }
        let sign = axis.scale.signum();
        axis.scale = sign * (hi - lo) / (f64::from(pixels) * repeats);
        axis.offset = if sign > 0.0 {
            -lo / axis.scale
        } else {
            -hi / axis.scale
        };
        if !axis.scale.is_finite() || axis.scale.abs() < 1e-8 || !axis.offset.is_finite() {
            return Err(invalid(
                "Tile repeats produce a texture scale outside the supported range",
            ));
        }
    }
    Ok(faces
        .into_iter()
        .map(|face| {
            (
                face,
                SurfaceEdit {
                    projection: Some(projection.clone()),
                    ..Default::default()
                },
            )
        })
        .collect())
}
