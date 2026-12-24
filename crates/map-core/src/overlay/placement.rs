use std::cell::OnceCell;

use glam::DVec3;
use source_formats::vmf::{Entity, Side, Solid, Vmf};

use super::{Definition, Options, material, source_face, terrain, validate_editable_projection};
use crate::{
    EditError, ObjectId, Transaction, brush, checks::SOURCE_COORDINATE_LIMIT, plane::ON_EPSILON,
    surface::FaceId,
};

const WALL_LIMIT: f64 = 0.7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub center: DVec3,
    pub size: [f64; 2],
    pub rotation: f64,
}

impl Placement {
    fn validate(&self) -> Result<(), String> {
        if !self.center.is_finite() {
            return Err("The overlay needs a finite position.".into());
        }
        if self
            .size
            .iter()
            .any(|size| !(1.0..=SOURCE_COORDINATE_LIMIT).contains(size))
        {
            return Err("Make the overlay at least 1 unit wide and high.".into());
        }
        if !self.rotation.is_finite() {
            return Err("Enter the rotation as a number.".into());
        }
        Ok(())
    }

    fn axes(&self, normal: DVec3) -> [DVec3; 2] {
        let [right, up] = upright_axes(normal);
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        [right * cos + up * sin, right * sin - up * cos]
    }
}

pub(super) fn upright_axes(normal: DVec3) -> [DVec3; 2] {
    let upright = if normal.z.abs() < WALL_LIMIT {
        DVec3::Z
    } else {
        DVec3::Y
    };
    let up = (upright - normal * upright.dot(normal)).normalize();
    [up.cross(normal), up]
}

fn faces_same_plane(side: &Side, normal: DVec3, origin: DVec3) -> bool {
    side.displacement.is_none()
        && side
            .plane
            .0
            .iter()
            .all(|point| normal.dot(*point - origin).abs() <= ON_EPSILON)
}

fn visible_supports(vmf: &Vmf) -> impl Iterator<Item = &Solid> {
    let detail = |entity: &&Entity| !entity.hidden && brush::is_detail(entity);
    vmf.world
        .solids
        .iter()
        .chain(
            vmf.entities
                .iter()
                .filter(detail)
                .flat_map(|entity| &entity.solids),
        )
        .filter(|solid| !solid.hidden)
}

pub fn place(
    vmf: &Vmf,
    face: FaceId,
    mut options: Options,
    placement: Placement,
    accepts: impl Fn(FaceId) -> bool,
) -> Result<(Vec<FaceId>, Definition), String> {
    placement.validate()?;
    vmf.validate_ids().map_err(|error| error.to_string())?;
    let prepared = OnceCell::new();
    let source = source_face(vmf, face, &prepared)?;
    let (normal, vertices) = source.frame(source.terrain && source.planar.is_none());
    let origin = vertices[0];
    let center = placement.center - normal * normal.dot(placement.center - origin);
    let [u, v] = placement.axes(normal);
    let [half_width, half_height] = placement.size.map(|size| size * 0.5);
    options.material = material(&options.material)?;
    options.targetname = options.targetname.filter(|name| !name.trim().is_empty());
    let mut definition = Definition {
        options,
        sides: vec![face.side],
        basis_origin: center.to_array(),
        basis_normal: normal.to_array(),
        basis_u: u.to_array(),
        basis_v: v.to_array(),
        uv_points: [
            [-half_width, -half_height, 0.0],
            [-half_width, half_height, 0.0],
            [half_width, half_height, 0.0],
            [half_width, -half_height, 0.0],
        ],
    };
    let mut faces = vec![face];
    if !source.terrain {
        let corners = definition.corners().map(DVec3::from_array);
        let neighbors = visible_supports(vmf)
            .filter(|solid| solid.sides.iter().all(|side| side.displacement.is_none()))
            .flat_map(|solid| {
                solid
                    .sides
                    .iter()
                    .filter(|side| faces_same_plane(side, normal, origin))
                    .map(|side| FaceId {
                        solid: solid.id,
                        side: side.id,
                    })
            })
            .filter(|neighbor| *neighbor != face && accepts(*neighbor))
            .filter(|neighbor| {
                source_face(vmf, *neighbor, &prepared).is_ok_and(|neighbor| {
                    neighbor.normal.dot(normal) > 0.0
                        && terrain::overlapping_interiors(&neighbor.vertices, &corners, normal)
                })
            });
        faces.extend(neighbors);
        super::side_budget(faces.len())?;
        definition.sides = faces.iter().map(|face| face.side).collect();
        definition.sides.sort_unstable();
    }
    definition.validate()?;
    validate_editable_projection(&definition, &definition)?;
    Ok((faces, definition))
}

pub fn create_placed(
    tx: &mut Transaction<'_>,
    definition: &Definition,
) -> Result<ObjectId, EditError> {
    super::create_definition(tx, definition, false)
}
