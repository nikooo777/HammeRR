use std::collections::BTreeSet;

use glam::{DQuat, DVec2, DVec3};
use source_formats::vmf::{Side, Solid, UvAxis};

use crate::{BrushGeometry, Document, EditError, ObjectId, Plane, Transaction};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FaceId {
    pub solid: u32,
    pub side: u32,
}

pub fn side_reference_field(key: &str, class: Option<&source_formats::fgd::Class>) -> bool {
    key.eq_ignore_ascii_case("sides")
        || key.eq_ignore_ascii_case("sides2")
        || class
            .and_then(|class| class.property(key))
            .is_some_and(|property| {
                matches!(property.kind.as_str(), "side" | "sidelist" | "side_list")
            })
}

pub(crate) fn receiver_side_ids(entity: &source_formats::vmf::Entity) -> impl Iterator<Item = u32> {
    entity
        .properties
        .iter()
        .filter_map(|(key, value)| side_reference_field(key, None).then_some(value))
        .chain(crate::overlay::water::side_lists(entity))
        .flat_map(str::split_whitespace)
        .filter_map(|value| value.parse().ok())
}

#[derive(Debug, Clone, Default)]
pub struct SurfaceEdit {
    pub terrain: Option<crate::displacement::Operation>,
    pub material: Option<String>,
    pub shift_u: Option<f64>,
    pub shift_v: Option<f64>,
    pub scale_u: Option<f64>,
    pub scale_v: Option<f64>,
    pub rotation: Option<f64>,
    pub rotation_delta: Option<f64>,
    pub u_axis: Option<[Option<f64>; 3]>,
    pub v_axis: Option<[Option<f64>; 3]>,
    pub fit: Option<[u32; 2]>,
    pub projection: Option<Projection>,
    pub alignment: Option<Alignment>,
    pub justify_u: Option<(Justify, u32)>,
    pub justify_v: Option<(Justify, u32)>,
    pub lightmap_scale: Option<u32>,
    pub smoothing_groups: Option<u32>,
    pub smoothing_add: u32,
    pub smoothing_remove: u32,
}

impl SurfaceEdit {
    pub fn changes_only_lighting(&self) -> bool {
        self.terrain.is_none()
            && self.material.is_none()
            && self.shift_u.is_none()
            && self.shift_v.is_none()
            && self.scale_u.is_none()
            && self.scale_v.is_none()
            && self.rotation.is_none()
            && self.rotation_delta.is_none()
            && self.u_axis.is_none()
            && self.v_axis.is_none()
            && self.fit.is_none()
            && self.projection.is_none()
            && self.alignment.is_none()
            && self.justify_u.is_none()
            && self.justify_v.is_none()
    }
}

pub const MAX_LIGHTMAP_SCALE: u32 = 1024;
pub const HARD_EDGE_GROUPS: u32 = 0xff00_0000;

pub fn texture_tangents(
    normal: DVec3,
    s: DVec3,
    left_handed: bool,
) -> Result<(DVec3, DVec3, DVec3), String> {
    let normal = normal
        .try_normalize()
        .ok_or("Normal-map lighting needs a finite nonzero sample normal")?;
    let bitangent = normal.cross(s).try_normalize().ok_or("Normal-map lighting tangent is parallel to its sample normal; adjust face mapping or smoothing")?;
    let tangent = bitangent.cross(normal).normalize();
    let bitangent = if left_handed { -bitangent } else { bitangent };
    Ok((tangent, bitangent, normal))
}

pub fn smoothing_mask(groups: &[u32]) -> Result<u32, EditError> {
    groups.iter().try_fold(0, |mask, &group| {
        if !(1..=32).contains(&group) {
            Err(invalid("Smoothing group numbers must be between 1 and 32"))
        } else {
            Ok(mask | (1 << (group - 1)))
        }
    })
}

pub fn smoothing_numbers(mask: u32) -> Vec<u32> {
    (1..=32)
        .filter(|group| mask & (1 << (group - 1)) != 0)
        .collect()
}

pub fn lightmap_uv(side: &Side, point: DVec3) -> Option<DVec2> {
    if side.lightmap_scale == 0 {
        return None;
    }
    let normal = Plane::from_points(side.plane.0)?.normal;
    if !side.u_axis.axis.is_finite()
        || !side.v_axis.axis.is_finite()
        || side.u_axis.axis.cross(side.v_axis.axis).dot(normal).abs() < 1e-8
    {
        return None;
    }
    let uv = DVec2::new(
        point.dot(side.u_axis.axis) + side.u_axis.scale * side.u_axis.offset,
        point.dot(side.v_axis.axis) + side.v_axis.scale * side.v_axis.offset,
    ) / f64::from(side.lightmap_scale);
    uv.is_finite().then_some(uv)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Projection {
    pub u: UvAxis,
    pub v: UvAxis,
    pub rotation: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alignment {
    World,
    Face,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceSample {
    pub face: FaceId,
    pub material: String,
    pub projection: Projection,
    pub normal: DVec3,
    pub vertices: Vec<DVec3>,
    pub displaced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintMode {
    Material,
    Projection,
    Wrap,
}

pub fn face_vertices(doc: &Document, face: FaceId) -> Result<Vec<DVec3>, EditError> {
    let brush = solid(doc, face.solid).ok_or_else(|| invalid("brush does not exist"))?;
    let index = brush
        .sides
        .iter()
        .position(|side| side.id == face.side)
        .ok_or_else(|| invalid("face does not belong to this brush"))?;
    BrushGeometry::from_solid(brush)
        .map_err(|error| invalid(&error.to_string()))?
        .faces
        .into_iter()
        .find(|face| face.side == index)
        .map(|face| face.vertices)
        .ok_or_else(|| invalid("face has no visible surface"))
}

pub fn sample(doc: &Document, face: FaceId) -> Result<SurfaceSample, EditError> {
    let side = side(doc, face).ok_or_else(|| invalid("face does not exist"))?;
    Ok(SurfaceSample {
        face,
        material: side.material.clone(),
        projection: Projection {
            u: side.u_axis,
            v: side.v_axis,
            rotation: side.rotation,
        },
        normal: Plane::from_points(side.plane.0)
            .ok_or_else(|| invalid("face has an invalid plane"))?
            .normal,
        vertices: face_vertices(doc, face)?,
        displaced: side.displacement.is_some(),
    })
}

pub(crate) const EDGE_EPSILON: f64 = 1e-4;

fn edges(vertices: &[DVec3]) -> impl Iterator<Item = [DVec3; 2]> {
    vertices
        .iter()
        .zip(vertices.iter().cycle().skip(1))
        .map(|(&a, &b)| [a, b])
}

fn overlap(
    [a, b]: [DVec3; 2],
    mut candidates: impl Iterator<Item = [DVec3; 2]>,
    epsilon: f64,
) -> Option<[DVec3; 2]> {
    let length = a.distance(b);
    if length <= epsilon {
        return None;
    }
    let direction = (b - a) / length;
    let on_line = |p: DVec3| (p - a).cross(direction).length_squared() <= epsilon * epsilon;
    candidates.find_map(|[c, d]| {
        if !on_line(c) || !on_line(d) {
            return None;
        }
        let c = (c - a).dot(direction);
        let d = (d - a).dot(direction);
        let lo = c.min(d).max(0.0);
        let hi = c.max(d).min(length);
        (hi - lo > epsilon).then(|| [a + direction * lo, a + direction * hi])
    })
}

pub(crate) fn adjoining_edges(first: &[DVec3], second: &[DVec3], epsilon: f64) -> bool {
    let overlaps = |ab, cd| overlap(ab, std::iter::once(cd), epsilon).is_some();
    edges(first).any(|ab @ [a, b]| {
        edges(second)
            .any(|cd @ [c, d]| (b - a).dot(d - c) < 0.0 && overlaps(ab, cd) && overlaps(cd, ab))
    })
}

// At a hollow inside corner one wall continues behind the other's exposed edge.
fn butt_joint(end: &SurfaceSample, wall: &SurfaceSample) -> Option<[DVec3; 2]> {
    let origin = *wall.vertices.first()?;
    let depth = |p: DVec3| (p - origin).dot(wall.normal);
    if end.vertices.iter().any(|&p| depth(p) < -EDGE_EPSILON)
        || !end.vertices.iter().any(|&p| depth(p) > EDGE_EPSILON)
    {
        return None;
    }
    let edge =
        edges(&end.vertices).find(|pair| pair.iter().all(|&p| depth(p).abs() <= EDGE_EPSILON))?;
    let distance = |p: DVec3| (p - edge[0]).dot(end.normal);
    if !wall.vertices.iter().any(|&p| distance(p) < -EDGE_EPSILON)
        || !wall.vertices.iter().any(|&p| distance(p) > EDGE_EPSILON)
    {
        return None;
    }
    let mut crossings = edges(&wall.vertices).filter_map(|[a, b]| {
        let (da, db) = (distance(a), distance(b));
        ((da < 0.0) != (db < 0.0)).then(|| a.lerp(b, da / (da - db)))
    });
    let chord = [crossings.next()?, crossings.next()?];
    overlap(edge, std::iter::once(chord), EDGE_EPSILON)
}

pub(crate) fn shared_edge(source: &SurfaceSample, target: &SurfaceSample) -> Option<[DVec3; 2]> {
    edges(&source.vertices)
        .find_map(|edge| overlap(edge, edges(&target.vertices), EDGE_EPSILON))
        .or_else(|| butt_joint(source, target))
        .or_else(|| butt_joint(target, source))
}

pub(crate) fn wrapped_projection(
    sample: &SurfaceSample,
    normal: DVec3,
    [start, end]: [DVec3; 2],
) -> Projection {
    let edge = (end - start).normalize();
    let angle = edge
        .dot(sample.normal.cross(normal))
        .atan2(sample.normal.dot(normal));
    let turn = DQuat::from_axis_angle(edge, angle);
    let anchor = (start + end) * 0.5;
    let mut projection = sample.projection.clone();
    for axis in [&mut projection.u, &mut projection.v] {
        let old = axis.axis;
        axis.axis = turn * old;
        axis.offset += anchor.dot(old - axis.axis) / axis.scale;
    }
    projection
}

pub fn paint_edit(
    doc: &Document,
    target: FaceId,
    sample: &SurfaceSample,
    mode: PaintMode,
) -> Result<SurfaceEdit, EditError> {
    let mut edit = SurfaceEdit {
        material: Some(sample.material.clone()),
        ..Default::default()
    };
    if mode == PaintMode::Material {
        return Ok(edit);
    }
    edit.projection = Some(if mode == PaintMode::Wrap {
        let target = self::sample(doc, target)?;
        if sample.displaced || target.displaced {
            return Err(invalid(
                "Terrain faces cannot be wrapped. Line up the texture instead.",
            ));
        }
        let edge = shared_edge(sample, &target).ok_or_else(|| {
            invalid("These faces do not meet along an edge. Use Line up for parallel faces.")
        })?;
        wrapped_projection(sample, target.normal, edge)
    } else {
        sample.projection.clone()
    });
    Ok(edit)
}

pub fn solid(doc: &Document, id: u32) -> Option<&Solid> {
    doc.vmf().solids().find(|solid| solid.id == id)
}

pub fn side(doc: &Document, face: FaceId) -> Option<&Side> {
    solid(doc, face.solid)?
        .sides
        .iter()
        .find(|side| side.id == face.side)
}

fn invalid(message: &str) -> EditError {
    EditError::Invalid(message.into())
}

pub(crate) fn update(
    side: &mut Side,
    edit: &SurfaceEdit,
    points: &[glam::DVec3],
) -> Result<(), EditError> {
    if let Some(scale) = edit.lightmap_scale {
        side.lightmap_scale = scale;
    }
    if edit.smoothing_groups.is_some() || edit.smoothing_add != 0 || edit.smoothing_remove != 0 {
        side.smoothing_groups = Some(
            (edit
                .smoothing_groups
                .unwrap_or(side.smoothing_groups.unwrap_or(0))
                | edit.smoothing_add)
                & !edit.smoothing_remove,
        );
    }
    let normal = Plane::from_points(side.plane.0)
        .ok_or_else(|| invalid("face has an invalid plane"))?
        .normal;
    if let Some(projection) = &edit.projection {
        side.u_axis = projection.u;
        side.v_axis = projection.v;
        side.rotation = projection.rotation;
    }
    for (axis, components) in [
        (&mut side.u_axis.axis, edit.u_axis),
        (&mut side.v_axis.axis, edit.v_axis),
    ] {
        if let Some(components) = components {
            for (index, value) in components.into_iter().enumerate() {
                if let Some(value) = value {
                    axis[index] = value;
                }
            }
        }
    }
    if let Some(alignment) = edit.alignment {
        let (mut u, mut v) = crate::edit::world_texture_axes(normal);
        if alignment == Alignment::Face {
            u = (u - normal * normal.dot(u)).normalize();
            let tangent = normal.cross(u).normalize();
            v = tangent * tangent.dot(v).signum();
        }
        side.u_axis.axis = u;
        side.v_axis.axis = v;
        side.rotation = 0.0;
    }
    if let Some(material) = &edit.material {
        if material.trim().is_empty() {
            return Err(invalid("material must not be empty"));
        }
        source_formats::keyvalues::validate_string(material)
            .map_err(|error| invalid(&error.to_string()))?;
        side.material = material.trim().to_ascii_uppercase();
    }
    let delta = edit
        .rotation_delta
        .map(|degrees| degrees % 360.0)
        .filter(|degrees| *degrees != 0.0);
    if let Some(degrees) = delta.or_else(|| edit.rotation.map(|angle| angle - side.rotation)) {
        let turn = DQuat::from_axis_angle(normal, degrees.to_radians());
        side.u_axis.axis = turn * side.u_axis.axis;
        side.v_axis.axis = turn * side.v_axis.axis;
        side.rotation = edit
            .rotation
            .unwrap_or_else(|| (side.rotation % 360.0 + degrees).rem_euclid(360.0));
    }
    for (axis, shift, scale) in [
        (&mut side.u_axis, edit.shift_u, edit.scale_u),
        (&mut side.v_axis, edit.shift_v, edit.scale_v),
    ] {
        if let Some(shift) = shift {
            axis.offset = shift;
        }
        if let Some(scale) = scale {
            axis.scale = scale;
        }
    }
    let projection = placed_projection(
        &Projection {
            u: side.u_axis,
            v: side.v_axis,
            rotation: side.rotation,
        },
        points,
        edit.fit,
        [edit.justify_u, edit.justify_v],
    )?;
    side.u_axis = projection.u;
    side.v_axis = projection.v;
    validate_projection(side, normal, points)
}

pub fn validate_lightmap_scale(scale: u32) -> Result<(), EditError> {
    if scale == 0 {
        return Err(invalid("lightmap scale must be nonzero"));
    }
    Ok(())
}

pub fn validate_projection(side: &Side, normal: DVec3, points: &[DVec3]) -> Result<(), EditError> {
    if !side.u_axis.axis.is_finite()
        || !side.v_axis.axis.is_finite()
        || !side.u_axis.offset.is_finite()
        || !side.v_axis.offset.is_finite()
        || !side.u_axis.scale.is_finite()
        || !side.v_axis.scale.is_finite()
        || side.u_axis.scale.abs() < 1e-8
        || side.v_axis.scale.abs() < 1e-8
        || !side.rotation.is_finite()
    {
        return Err(invalid(
            "texture projection must have finite axes and nonzero scales",
        ));
    }
    let [u, v] = [side.u_axis, side.v_axis].map(|axis| {
        let vector = axis.axis / axis.scale;
        vector / vector.abs().max_element()
    });
    let area = u.cross(v).dot(normal).abs();
    if !area.is_finite() || area < 1e-8 * u.length() * v.length() {
        return Err(invalid(
            "The texture would be squashed flat on this face. Align it to the face or wrap it around the edge.",
        ));
    }
    if points
        .iter()
        .any(|point| !crate::texel_uv(side, *point).is_finite())
    {
        return Err(invalid(
            "texture vectors produce non-finite texel coordinates on this face",
        ));
    }
    Ok(())
}

pub fn placed_projection(
    projection: &Projection,
    points: &[DVec3],
    fit: Option<[u32; 2]>,
    justify: [Option<(Justify, u32)>; 2],
) -> Result<Projection, EditError> {
    if fit.is_none() && justify.iter().all(Option::is_none) {
        return Ok(projection.clone());
    }
    if points.len() < 3 || points.iter().any(|point| !point.is_finite()) {
        return Err(invalid("Texture placement needs a finite polygon loop"));
    }
    if fit.is_some_and(|size| size.contains(&0))
        || justify.iter().flatten().any(|(_, pixels)| *pixels == 0)
    {
        return Err(invalid("texture dimensions must be positive"));
    }
    let mut result = projection.clone();
    for (index, axis) in [&mut result.u, &mut result.v].into_iter().enumerate() {
        if fit.is_none() && justify[index].is_none() {
            continue;
        }
        let (lo, hi) = points
            .iter()
            .map(|point| point.dot(axis.axis))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), value| {
                (lo.min(value), hi.max(value))
            });
        if !lo.is_finite() || !hi.is_finite() || hi - lo < 1e-8 {
            return Err(invalid("texture axis does not span the face"));
        }
        if let Some(size) = fit {
            let sign = axis.scale.signum();
            axis.scale = sign * (hi - lo) / f64::from(size[index]);
            axis.offset = if sign > 0.0 {
                -lo / axis.scale
            } else {
                -hi / axis.scale
            };
        }
        if !axis.scale.is_finite() || axis.scale.abs() < 1e-8 || !axis.offset.is_finite() {
            return Err(invalid(
                "texture projection must have finite axes and nonzero scales",
            ));
        }
        if let Some((placement, pixels)) = justify[index] {
            let a = lo / axis.scale + axis.offset;
            let b = hi / axis.scale + axis.offset;
            let (lo, hi) = (a.min(b), a.max(b));
            axis.offset += match placement {
                Justify::Start => -lo,
                Justify::Center => (f64::from(pixels) - lo - hi) * 0.5,
                Justify::End => f64::from(pixels) - hi,
            };
        }
    }
    Ok(result)
}

pub fn edit_faces(
    tx: &mut Transaction,
    faces: &[FaceId],
    edit: &SurfaceEdit,
) -> Result<usize, EditError> {
    if faces.is_empty() {
        return Err(invalid("select at least one face"));
    }
    if [
        edit.shift_u,
        edit.shift_v,
        edit.scale_u,
        edit.scale_v,
        edit.rotation,
        edit.rotation_delta,
    ]
    .into_iter()
    .flatten()
    .any(|value| !value.is_finite())
    {
        return Err(invalid("texture values must be finite"));
    }
    let replaces_rotation =
        edit.rotation.is_some() || edit.alignment.is_some() || edit.projection.is_some();
    if edit.rotation_delta.is_some() && replaces_rotation {
        return Err(invalid(
            "Relative rotation cannot be combined with absolute rotation, alignment or copied projection",
        ));
    }
    if edit.u_axis.is_some() || edit.v_axis.is_some() {
        if replaces_rotation || edit.rotation_delta.is_some() {
            return Err(invalid(
                "Direct texture vectors cannot be combined with alignment, copied projection or rotation",
            ));
        }
        if [edit.u_axis, edit.v_axis]
            .into_iter()
            .flatten()
            .flatten()
            .flatten()
            .any(|value| !value.is_finite())
        {
            return Err(invalid("texture vector components must be finite"));
        }
    }
    if edit.fit.is_some_and(|size| size.contains(&0)) {
        return Err(invalid("texture dimensions must be positive"));
    }
    if edit
        .lightmap_scale
        .is_some_and(|scale| !(1..=MAX_LIGHTMAP_SCALE).contains(&scale))
    {
        return Err(invalid(
            "Lightmap scale must be 1–1024 world units per lighting pixel",
        ));
    }
    if edit.smoothing_add & edit.smoothing_remove != 0 {
        return Err(invalid(
            "A smoothing group cannot be added and removed in the same edit",
        ));
    }
    let mut changed = 0;
    for face in faces.iter().copied().collect::<BTreeSet<_>>() {
        let owner = tx
            .document()
            .owner_of_solid(face.solid)
            .ok_or(EditError::NotFound(ObjectId::Solid(face.solid)))?;
        let brush =
            solid(tx.document(), face.solid).ok_or_else(|| invalid("brush does not exist"))?;
        let geometry =
            BrushGeometry::from_solid(brush).map_err(|error| invalid(&error.to_string()))?;
        let index = brush
            .sides
            .iter()
            .position(|side| side.id == face.side)
            .ok_or_else(|| invalid("face does not belong to this brush"))?;
        let points = geometry
            .faces
            .iter()
            .find(|face| face.side == index)
            .ok_or_else(|| invalid("face has no visible surface"))?
            .vertices
            .clone();
        let brush = match owner {
            ObjectId::Solid(id) => tx.solid_mut(id)?,
            ObjectId::Entity(id) => tx
                .entity_mut(id)?
                .solids
                .iter_mut()
                .find(|solid| solid.id == face.solid)
                .ok_or_else(|| invalid("brush does not exist"))?,
        };
        let side = &mut brush.sides[index];
        let before = side.clone();
        update(side, edit, &points)?;
        if let Some(operation) = &edit.terrain {
            let geometry = crate::brush::Face {
                side: index,
                plane: Plane::from_points(side.plane.0)
                    .ok_or_else(|| invalid("Terrain base plane is degenerate"))?,
                vertices: points,
            };
            let info = side
                .displacement
                .as_ref()
                .ok_or_else(|| invalid("Every target must contain terrain"))?;
            side.displacement = Some(match operation {
                crate::displacement::Operation::Sewn(info)
                | crate::displacement::Operation::Subdivided(info) => (**info).clone(),
                crate::displacement::Operation::Masked {
                    operation,
                    vertices,
                } => crate::displacement::brush::masked(&geometry, info, operation, vertices)?,
                crate::displacement::Operation::Collision(settings) => {
                    crate::displacement::collision::apply(info, *settings)
                }
                crate::displacement::Operation::Smoothing(angle) => {
                    crate::displacement::smoothing::edit(info, *angle)?
                }
                crate::displacement::Operation::TriangleTags {
                    triangles,
                    settings,
                } => {
                    let mesh = crate::DisplacementMesh::build(&geometry, info)
                        .map_err(|error| invalid(&error.to_string()))?;
                    crate::displacement::triangles::edit(info, &mesh, triangles, *settings)?
                }
                crate::displacement::Operation::Resolution(power) => {
                    crate::displacement::resample::change(&geometry, info, *power)?
                }
                crate::displacement::Operation::Sculpt { brush, operation } => {
                    crate::displacement::brush::sculpt(&geometry, info, *brush, *operation)?
                }
                crate::displacement::Operation::Blend { brush, operation } => {
                    crate::displacement::brush::blend(&geometry, info, *brush, *operation)?
                }
                crate::displacement::Operation::Stroke { spec, points } => {
                    crate::displacement::stroke::apply(&geometry, info, *spec, points, None)?
                }
                crate::displacement::Operation::VertexMove { vertices, offset } => {
                    crate::displacement::brush::move_vertices(&geometry, info, vertices, *offset)?
                }
                crate::displacement::Operation::VertexSet { vertices } => {
                    crate::displacement::brush::set_vertices(&geometry, info, vertices)?
                }
            });
        }
        changed += usize::from(*side != before);
    }
    Ok(changed)
}
