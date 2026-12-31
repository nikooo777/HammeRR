//! Editing operations. Each runs inside a [`Transaction`], so callers group
//! them into undoable steps with [`crate::Document::edit`].

use std::collections::HashMap;

use glam::DVec3;
use source_formats::vmf::{Entity, Plane, Side, Solid, UvAxis, format_vec3, parse_vec3};

use crate::document::{Document, EditError, Object, ObjectId, Transaction};
use crate::instance_order;

pub use crate::transform::{Transform, transform, transform_each};

/// Hammer's default texture scale for new faces.
pub const DEFAULT_TEXTURE_SCALE: f64 = 0.25;
pub const DEFAULT_LIGHTMAP_SCALE: u32 = 16;

/// A face, or all faces of an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceTarget {
    Object(ObjectId),
    Side { solid: u32, side: u32 },
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

/// World-aligned texture axes for a face normal, as Hammer assigns them:
/// floors and ceilings map X/-Y, walls map their horizontal axis and -Z.
pub fn world_texture_axes(normal: DVec3) -> (DVec3, DVec3) {
    let a = normal.abs();
    if a.z >= a.x && a.z >= a.y {
        (DVec3::X, DVec3::NEG_Y)
    } else if a.x >= a.y {
        (DVec3::Y, DVec3::NEG_Z)
    } else {
        (DVec3::X, DVec3::NEG_Z)
    }
}

/// A new side on the plane through `points` (VMF winding), with
/// world-aligned texturing.
pub fn new_side(
    tx: &mut Transaction,
    points: [DVec3; 3],
    material: &str,
) -> Result<Side, EditError> {
    source_formats::keyvalues::validate_string(material)
        .map_err(|error| invalid(error.to_string()))?;
    let plane =
        crate::Plane::from_points(points).ok_or_else(|| invalid("collinear plane points"))?;
    let (u, v) = world_texture_axes(plane.normal);
    let axis = |axis| UvAxis {
        axis,
        offset: 0.0,
        scale: DEFAULT_TEXTURE_SCALE,
    };
    Ok(Side {
        id: tx.new_side_id()?,
        plane: Plane(points),
        material: material.to_ascii_uppercase(),
        u_axis: axis(u),
        v_axis: axis(v),
        rotation: 0.0,
        lightmap_scale: DEFAULT_LIGHTMAP_SCALE,
        smoothing_groups: Some(0),
        displacement: None,
        extra_properties: Default::default(),
        extra: Vec::new(),
    })
}

/// An axis-aligned box brush with every face using `material`.
pub fn block_solid(
    tx: &mut Transaction,
    mins: DVec3,
    maxs: DVec3,
    material: &str,
) -> Result<Solid, EditError> {
    if !(mins.cmplt(maxs).all()) {
        return Err(invalid(format!(
            "block mins {mins} must be below maxs {maxs} on every axis"
        )));
    }
    if material.trim().is_empty() {
        return Err(invalid("material must not be empty"));
    }
    let id = tx.new_object_id()?;
    let mut sides = Vec::with_capacity(6);
    for normal in [
        DVec3::Z,
        DVec3::NEG_Z,
        DVec3::NEG_X,
        DVec3::X,
        DVec3::Y,
        DVec3::NEG_Y,
    ] {
        // Pick in-plane directions a, b with a × b = normal and start from the
        // corner that keeps p1 + a and p1 + b on the box, so all three points
        // are box corners.
        let a = if normal.z != 0.0 {
            DVec3::NEG_X * normal.z
        } else {
            DVec3::Z
        };
        let b = normal.cross(a);
        let corner = |dir: DVec3, axis: usize| {
            if dir[axis] > 0.0 {
                mins[axis]
            } else {
                maxs[axis]
            }
        };
        let mut p1 = DVec3::ZERO;
        for axis in 0..3 {
            p1[axis] = if normal[axis] > 0.0 {
                maxs[axis]
            } else if normal[axis] < 0.0 {
                mins[axis]
            } else if a[axis] != 0.0 {
                corner(a, axis)
            } else {
                corner(b, axis)
            };
        }
        let size = maxs - mins;
        let p0 = p1 + a * size;
        let p2 = p1 + b * size;
        sides.push(new_side(tx, [p0, p1, p2], material)?);
    }
    Ok(new_solid(id, sides))
}

/// Copy only the shape of a world brush into a new, independent volume.
pub fn copy_brush_volume(
    tx: &mut Transaction,
    source: u32,
    material: &str,
) -> Result<Solid, EditError> {
    let brush = tx
        .document()
        .solid(source)
        .ok_or(EditError::NotFound(ObjectId::Solid(source)))?;
    if brush.sides.iter().any(|side| side.displacement.is_some()) {
        return Err(invalid(format!("Brush {source} has a displacement")));
    }
    let planes: Vec<_> = brush
        .sides
        .iter()
        .map(|side| {
            let vertices = side
                .extra
                .iter()
                .filter(|block| source_formats::vmf::is_precise_vertices_key(&block.key))
                .cloned()
                .collect();
            (side.plane.0, vertices)
        })
        .collect();
    let id = tx.new_object_id()?;
    let mut sides = Vec::with_capacity(planes.len());
    for (points, vertices) in planes {
        let mut side = new_side(tx, points, material)?;
        side.extra = vertices;
        sides.push(side);
    }
    Ok(new_solid(id, sides))
}

fn new_solid(id: u32, sides: Vec<Side>) -> Solid {
    Solid {
        id,
        sides,
        editor: Some(default_editor(None)),
        hidden: false,
        extra_properties: Default::default(),
        extra: Vec::new(),
    }
}

/// The `editor` block Hammer writes for new objects.
fn default_editor(color: Option<&str>) -> source_formats::vmf::Properties {
    let color = color.map_or_else(|| random_brush_color().to_string(), str::to_owned);
    source_formats::vmf::Properties(vec![
        ("color".into(), color),
        ("visgroupshown".into(), "1".into()),
        ("visgroupautoshown".into(), "1".into()),
    ])
}

fn random_brush_color() -> source_formats::vmf::Color {
    use std::time::{SystemTime, UNIX_EPOCH};
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let channel = |shift: u32| 100 + ((seed >> shift) % 156) as u8;
    source_formats::vmf::Color([channel(0), channel(8), channel(16)])
}

pub fn create_block(
    tx: &mut Transaction,
    mins: DVec3,
    maxs: DVec3,
    material: &str,
) -> Result<ObjectId, EditError> {
    let solid = block_solid(tx, mins, maxs, material)?;
    tx.add_solid(solid)
}

/// Creates a point entity, or a brush entity when `solids` are given.
pub fn create_entity(
    tx: &mut Transaction,
    classname: &str,
    origin: Option<DVec3>,
    properties: &[(String, String)],
    solids: Vec<Solid>,
) -> Result<ObjectId, EditError> {
    if classname.trim().is_empty() {
        return Err(invalid("classname must not be empty"));
    }
    source_formats::keyvalues::validate_string(classname)
        .map_err(|error| invalid(error.to_string()))?;
    for (key, value) in properties {
        source_formats::keyvalues::validate_string(key)
            .map_err(|error| invalid(error.to_string()))?;
        source_formats::keyvalues::validate_string(value)
            .map_err(|error| invalid(error.to_string()))?;
    }
    let mut entity = Entity::new(tx.new_object_id()?, classname);
    for (key, value) in properties {
        if key.eq_ignore_ascii_case("classname") {
            continue;
        }
        entity.properties.set(key.clone(), value.clone());
    }
    if let Some(origin) = origin {
        entity.properties.set("origin", format_vec3(origin));
    }
    let name = entity.properties.get("targetname").unwrap_or_default();
    crate::references::check_new_name(tx.document(), classname, name).map_err(invalid)?;
    entity.solids = solids;
    entity.editor = Some(default_editor(Some("220 30 220")));
    tx.add_entity(entity)
}

/// Sets (`Some`) or removes (`None`) entity keys. `classname` can be
/// changed but not removed.
pub fn set_properties(
    tx: &mut Transaction,
    entity: u32,
    changes: &[(String, Option<String>)],
) -> Result<(), EditError> {
    for (key, value) in changes {
        source_formats::keyvalues::validate_string(key)
            .map_err(|error| invalid(error.to_string()))?;
        if let Some(value) = value {
            source_formats::keyvalues::validate_string(value)
                .map_err(|error| invalid(error.to_string()))?;
        }
    }
    change_properties(tx.entity_mut(entity)?, changes)?;
    if changes
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("classname"))
    {
        tx.bind_entity_outputs(entity)?;
    }
    Ok(())
}

pub fn change_properties(
    entity: &mut Entity,
    changes: &[(String, Option<String>)],
) -> Result<(), EditError> {
    for (key, value) in changes {
        match value {
            Some(value) => entity.properties.set(key.clone(), value.clone()),
            None if key.eq_ignore_ascii_case("classname") => {
                return Err(invalid("classname cannot be removed"));
            }
            None => {
                entity.properties.remove(key);
            }
        }
    }
    Ok(())
}

pub fn delete(tx: &mut Transaction, ids: &[ObjectId]) -> Result<(), EditError> {
    for &id in ids {
        tx.remove(id)?;
    }
    Ok(())
}

/// Moves a brush. With `texture_lock`, texture offsets compensate so the
/// textures stay fixed to the brush.
pub fn translate_solid(
    solid: &mut Solid,
    delta: DVec3,
    texture_lock: bool,
) -> Result<(), EditError> {
    if !delta.is_finite() {
        return Err(EditError::Invalid("Translation must be finite".into()));
    }
    crate::brush::validate_precise(solid)?;
    for side in &mut solid.sides {
        for p in &mut side.plane.0 {
            *p += delta;
        }
        if texture_lock {
            for axis in [&mut side.u_axis, &mut side.v_axis] {
                let scale = if axis.scale == 0.0 { 1.0 } else { axis.scale };
                axis.offset -= delta.dot(axis.axis) / scale;
                if !axis.offset.is_finite() {
                    return Err(EditError::Invalid(
                        "Translation produces a nonfinite texture offset".into(),
                    ));
                }
            }
        }
        if let Some(disp) = &mut side.displacement {
            disp.start_position += delta;
            if !disp.start_position.is_finite() {
                return Err(EditError::Invalid(
                    "Translation produces a nonfinite displacement coordinate".into(),
                ));
            }
        }
    }
    crate::brush::transform_precise(solid, glam::DMat3::IDENTITY, delta)?;
    crate::transform::validated_geometry(solid)?;
    Ok(())
}

pub(crate) fn checked_entity_origin(entity: &Entity) -> Result<Option<DVec3>, EditError> {
    entity
        .properties
        .get("origin")
        .map(|value| {
            parse_vec3(value)
                .filter(|point| point.is_finite())
                .ok_or_else(|| invalid(format!("Entity {} has an invalid origin", entity.id)))
        })
        .transpose()
}

pub fn translate_entity(
    entity: &mut Entity,
    delta: DVec3,
    texture_lock: bool,
) -> Result<(), EditError> {
    if !delta.is_finite() {
        return Err(EditError::Invalid("Translation must be finite".into()));
    }
    if let Some(origin) = checked_entity_origin(entity)? {
        let origin = origin + delta;
        if !origin.is_finite() {
            return Err(EditError::Invalid(
                "Translation produces a nonfinite entity origin".into(),
            ));
        }
        entity.properties.set("origin", format_vec3(origin));
    }
    for solid in &mut entity.solids {
        translate_solid(solid, delta, texture_lock)?;
    }
    Ok(())
}

pub fn translate(
    tx: &mut Transaction,
    ids: &[ObjectId],
    delta: DVec3,
    texture_lock: bool,
) -> Result<(), EditError> {
    for &id in ids {
        let saved = crate::partition_metadata::transfer::capture_axes(tx.document(), id)?;
        let free_saved = crate::free_partition_metadata::transfer::capture_axes(tx.document(), id)?;
        match id {
            ObjectId::Solid(id) => translate_solid(tx.solid_mut(id)?, delta, texture_lock)?,
            ObjectId::Entity(id) => translate_entity(tx.entity_mut(id)?, delta, texture_lock)?,
        }
        tx.record_precise_mapping(id)?;
        crate::partition_metadata::transfer::transform_saved(
            tx,
            saved,
            Transform {
                translation: delta,
                texture_lock,
                ..Default::default()
            },
        )?;
        crate::free_partition_metadata::transfer::transform_saved(
            tx,
            free_saved,
            Transform {
                translation: delta,
                texture_lock,
                ..Default::default()
            },
        )?;
    }
    Ok(())
}

fn renumber_solid(
    tx: &mut Transaction,
    solid: &mut Solid,
    mapping: &mut Vec<(ObjectId, ObjectId)>,
    sides: &mut Vec<(u32, u32)>,
) -> Result<(), EditError> {
    let old = solid.id;
    solid.id = tx.new_object_id()?;
    mapping.push((ObjectId::Solid(old), ObjectId::Solid(solid.id)));
    for side in &mut solid.sides {
        let old = side.id;
        side.id = tx.new_side_id()?;
        sides.push((old, side.id));
    }
    Ok(())
}

/// Some links use only the first entity with a name in the compiled map.
fn in_compiled_order(document: &Document, ids: &[ObjectId]) -> Result<Vec<usize>, EditError> {
    let mut order = (0..ids.len()).collect::<Vec<_>>();
    let slots = order
        .iter()
        .copied()
        .filter(|&index| matches!(ids[index], ObjectId::Entity(_)))
        .collect::<Vec<_>>();
    if slots.len() < 2 {
        return Ok(order);
    }
    let places = instance_order::compiled_entities(document)?
        .into_iter()
        .enumerate()
        .map(|(place, entity)| (ObjectId::Entity(entity.id), place))
        .collect::<HashMap<_, _>>();
    let mut sorted = slots.clone();
    sorted.sort_by_key(|&index| places.get(&ids[index]));
    for (slot, index) in slots.into_iter().zip(sorted) {
        order[slot] = index;
    }
    Ok(order)
}

pub(crate) fn validate_copy_entity(
    entity: &Entity,
    catalog: Option<&source_formats::fgd::Catalog>,
) -> Result<(), EditError> {
    let id = entity.id;
    if entity.properties.get_all("classname").count() != 1 {
        return Err(invalid(format!(
            "Entity {id} needs one unambiguous classname before copying"
        )));
    }
    if crate::overlay::is_overlay(entity) || crate::overlay::water::has_transition_data(entity) {
        return Err(invalid(format!(
            "Entity {id} has an overlay projection. Leave it out and add a new overlay to the copies"
        )));
    }
    let class = entity.classname().and_then(|name| catalog?.class(name));
    for (key, value) in entity.properties.iter() {
        if !value.trim().is_empty() && crate::surface::side_reference_field(key, class) {
            return Err(invalid(format!(
                "Entity {id} has face bindings ({key}) that cannot be copied. Remove the bindings or leave it out"
            )));
        }
    }
    Ok(())
}

pub(crate) fn copy_source_entities<'a>(
    document: &'a Document,
    ids: &[ObjectId],
    catalog: Option<&source_formats::fgd::Catalog>,
) -> Result<Vec<&'a Entity>, EditError> {
    let mut entities = Vec::new();
    for &id in ids {
        if let ObjectId::Entity(entity) = id {
            let entity = document.entity(entity).ok_or(EditError::NotFound(id))?;
            validate_copy_entity(entity, catalog)?;
            entities.push(entity);
        }
    }
    Ok(entities)
}

/// Copies objects with fresh ids, offset by `offset`. The copies keep the
/// order of the compiled map among themselves and are returned in the order of `ids`.
pub fn duplicate(
    tx: &mut Transaction,
    ids: &[ObjectId],
    offset: DVec3,
) -> Result<Vec<ObjectId>, EditError> {
    copy_source_entities(tx.document(), ids, None)?;
    duplicate_admitted(tx, ids, offset)
}

pub(crate) fn duplicate_admitted(
    tx: &mut Transaction,
    ids: &[ObjectId],
    offset: DVec3,
) -> Result<Vec<ObjectId>, EditError> {
    let solids = ids
        .iter()
        .flat_map(|id| match id {
            ObjectId::Solid(id) => vec![*id],
            ObjectId::Entity(id) => tx
                .document()
                .entity(*id)
                .map(|entity| entity.solids.iter().map(|solid| solid.id).collect())
                .unwrap_or_default(),
        })
        .collect();
    let partitions = crate::partition_metadata::transfer::capture(tx.document(), &solids)?;
    let free_partitions =
        crate::free_partition_metadata::transfer::capture(tx.document(), &solids)?;
    let source = (!partitions.entries.is_empty() || !free_partitions.entries.is_empty())
        .then(|| tx.document().preview_snapshot());
    let mut copies = ids.to_vec();
    let mut mapping = Vec::new();
    for index in in_compiled_order(tx.document(), ids)? {
        let id = ids[index];
        let first_mapping = mapping.len();
        let mut sides = Vec::new();
        let copy = match id {
            ObjectId::Solid(id) => {
                let (owner, solid) = crate::subobject::solid(tx.document(), id)?;
                let mut solid = solid.clone();
                renumber_solid(tx, &mut solid, &mut mapping, &mut sides)?;
                translate_solid(&mut solid, offset, true)?;
                match owner {
                    ObjectId::Solid(_) => tx.add_solid(solid)?,
                    ObjectId::Entity(entity) => {
                        let copy = ObjectId::Solid(solid.id);
                        tx.entity_mut(entity)?.solids.push(solid);
                        copy
                    }
                }
            }
            ObjectId::Entity(id) => {
                let mut entity = tx
                    .document()
                    .entity(id)
                    .ok_or(EditError::NotFound(ObjectId::Entity(id)))?
                    .clone();
                entity.id = tx.new_object_id()?;
                mapping.push((ObjectId::Entity(id), ObjectId::Entity(entity.id)));
                for solid in &mut entity.solids {
                    renumber_solid(tx, solid, &mut mapping, &mut sides)?;
                }
                translate_entity(&mut entity, offset, true)?;
                tx.add_entity(entity)?
            }
        };
        if let Some(source) = &source {
            let solids = mapping[first_mapping..]
                .iter()
                .filter_map(|(old, new)| match (old, new) {
                    (ObjectId::Solid(old), ObjectId::Solid(new)) => Some((*old, *new)),
                    _ => None,
                })
                .collect();
            let sides = sides.into_iter().collect();
            let partitions = crate::partition_metadata::transfer::remap(
                source,
                tx.document(),
                &solids,
                &sides,
                Transform {
                    translation: offset,
                    ..Default::default()
                },
            )?;
            crate::partition_metadata::transfer::merge(tx, &partitions)?;
            let free_partitions = crate::free_partition_metadata::transfer::remap(
                source,
                tx.document(),
                &solids,
                &sides,
                Transform {
                    translation: offset,
                    ..Default::default()
                },
            )?;
            crate::free_partition_metadata::transfer::merge(tx, &free_partitions)?;
        }
        copies[index] = copy;
    }
    crate::context::copy_notes(tx, &mapping)?;
    Ok(copies)
}

/// Applies `f` to every brush of an object.
fn for_each_solid(
    tx: &mut Transaction,
    id: ObjectId,
    mut f: impl FnMut(&mut Solid) -> Result<(), EditError>,
) -> Result<(), EditError> {
    match id {
        ObjectId::Solid(id) => f(tx.solid_mut(id)?),
        ObjectId::Entity(id) => tx.entity_mut(id)?.solids.iter_mut().try_for_each(f),
    }
}

/// Applies a material to faces. Returns the number of faces changed.
pub fn set_material(
    tx: &mut Transaction,
    targets: &[FaceTarget],
    material: &str,
) -> Result<usize, EditError> {
    source_formats::keyvalues::validate_string(material)
        .map_err(|error| invalid(error.to_string()))?;
    if material.trim().is_empty() {
        return Err(invalid("material must not be empty"));
    }
    let material = material.to_ascii_uppercase();
    let mut changed = 0;
    for &target in targets {
        match target {
            FaceTarget::Object(id) => for_each_solid(tx, id, |solid| {
                for side in &mut solid.sides {
                    changed += usize::from(side.material != material);
                    side.material.clone_from(&material);
                }
                Ok(())
            })?,
            FaceTarget::Side { solid, side } => {
                let owner = tx
                    .document()
                    .owner_of_solid(solid)
                    .ok_or(EditError::NotFound(ObjectId::Solid(solid)))?;
                for_each_solid(tx, owner, |s| {
                    if s.id != solid {
                        return Ok(());
                    }
                    let face = s
                        .sides
                        .iter_mut()
                        .find(|f| f.id == side)
                        .ok_or_else(|| invalid(format!("solid {solid} has no side {side}")))?;
                    changed += usize::from(face.material != material);
                    face.material.clone_from(&material);
                    Ok(())
                })?;
            }
        }
    }
    Ok(changed)
}

/// Moves world brushes into a new brush entity (Hammer's "Tie to Entity").
pub fn tie_to_entity(
    tx: &mut Transaction,
    solids: &[u32],
    classname: &str,
    properties: &[(String, String)],
) -> Result<ObjectId, EditError> {
    if solids.is_empty() {
        return Err(invalid("no brushes to tie"));
    }
    for &id in solids {
        if tx.document().solid(id).is_none() {
            return Err(invalid(format!(
                "Brush {id} is not a world brush; select its whole owning entity"
            )));
        }
    }
    let mut taken = Vec::with_capacity(solids.len());
    for &id in solids {
        match tx.remove(ObjectId::Solid(id))? {
            Object::Solid(solid) => taken.push(solid),
            Object::Entity(_) => unreachable!("removing a solid id yields a solid"),
        }
    }
    create_entity(tx, classname, None, properties, taken)
}

/// Moves a brush entity's brushes back into the world and deletes the
/// entity. Returns the brushes.
pub fn move_to_world(tx: &mut Transaction, entity: u32) -> Result<Vec<ObjectId>, EditError> {
    let Object::Entity(entity) = tx.remove(ObjectId::Entity(entity))? else {
        unreachable!("removing an entity id yields an entity");
    };
    if entity.solids.is_empty() {
        return Err(invalid(format!("entity {} has no brushes", entity.id)));
    }
    entity.solids.into_iter().map(|s| tx.add_solid(s)).collect()
}

pub fn entity_origin(entity: &Entity) -> Option<DVec3> {
    entity.properties.get("origin").and_then(parse_vec3)
}
