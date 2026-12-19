use std::collections::BTreeSet;

use source_formats::bsp::surf;
use source_formats::entity_resources::ModelUse;
use source_formats::vmf::{Entity, Solid};

use super::*;

pub(crate) struct OriginPlan {
    pub position: Option<DVec3>,
    pub volumes: BTreeSet<u32>,
}

pub(crate) fn native_position(point: DVec3) -> Result<DVec3, String> {
    if !within_compile_bounds(point) {
        return Err(format!(
            "Brush-model origin requires finite coordinates within ±{MAX_COMPILE_COORD} units"
        ));
    }
    let native = point.as_vec3().as_dvec3();
    if !within_compile_bounds(native) {
        return Err("Brush-model origin cannot be represented by finite native coordinates".into());
    }
    Ok(native)
}

pub(crate) fn checked_geometry(solid: &Solid, report: &mut Report) -> Option<BrushGeometry> {
    let object = format!("solid:{}", solid.id);
    if solid.sides.iter().any(|side| {
        side.plane.0.iter().any(|point| !point.is_finite())
            || Plane::from_points(side.plane.0).is_some_and(|plane| {
                !plane.normal.is_finite()
                    || !plane.dist.is_finite()
                    || plane.dist < -MAX_COMPILE_COORD * plane.normal.abs().element_sum()
            })
    }) {
        report.diagnostics.push(bounds_error(object));
        return None;
    }
    let geometry = match BrushGeometry::from_solid(solid) {
        Ok(geometry) => geometry,
        Err(error) => {
            report.diagnostics.push(Diagnostic::error(
                format!("invalid brush: {error}"),
                Some(object),
                None,
            ));
            return None;
        }
    };
    if !within_compile_bounds(geometry.mins) || !within_compile_bounds(geometry.maxs) {
        report.diagnostics.push(bounds_error(object));
        return None;
    }
    Some(geometry)
}

pub(crate) fn origin_material(
    materials: &mut crate::materials::Materials<'_>,
    solid: &Solid,
    control: &Control,
) -> Result<bool, String> {
    let mut origin = false;
    let mut grate = false;
    for side in &solid.sides {
        control.checkpoint()?;
        let material = materials.load(&side.material)?;
        let contents = materials.get(material).contents;
        origin |= contents & contents::ORIGIN != 0;
        grate |= contents & contents::GRATE != 0;
    }
    if origin && grate {
        return Err(format!(
            "Solid {} mixes GRATE and ORIGIN materials; use separate brushes",
            solid.id
        ));
    }
    Ok(origin)
}

pub(crate) fn prepare_origins(
    materials: &mut crate::materials::Materials<'_>,
    entity: &Entity,
    report: &mut Report,
    control: &Control,
) -> Result<OriginPlan, String> {
    let mut plan = OriginPlan {
        position: entity.origin(),
        volumes: BTreeSet::new(),
    };
    for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
        control.checkpoint()?;
        if !origin_material(materials, solid, control)
            .map_err(|error| format!("Origin brush solid {}: {error}", solid.id))?
        {
            continue;
        }
        plan.volumes.insert(solid.id);
        if plan.volumes.len() > 1 {
            report.diagnostics.push(Diagnostic::error(
                "Use one visible origin brush per runtime brush entity",
                Some(format!("solid:{}", solid.id)),
                entity.origin(),
            ));
        }
        if solid.sides.iter().any(|side| side.displacement.is_some()) {
            report.diagnostics.push(Diagnostic::error(
                "Origin brushes cannot contain displacements",
                Some(format!("solid:{}", solid.id)),
                None,
            ));
            continue;
        }
        if let Some(geometry) = checked_geometry(solid, report)
            && plan.volumes.len() == 1
        {
            plan.position = Some(geometry.center());
        }
    }
    Ok(plan)
}

pub fn nodraw_brush_model_origin(game: &GameFs, entity: &Entity) -> Result<DVec3, String> {
    Ok(nodraw_brush_model(game, entity)?.origin)
}

pub struct BrushCollisionPose {
    pub transform: glam::DAffine3,
    pub origin_solid: Option<u32>,
}

impl BrushCollisionPose {
    pub const WORLD: Self = Self {
        transform: glam::DAffine3::IDENTITY,
        origin_solid: None,
    };
}

fn collision_field<'a>(entity: &'a Entity, name: &str) -> Result<Option<&'a str>, String> {
    let mut field = None;
    for (key, value) in &entity.properties.0 {
        let base = crate::brush_model_pose::pose_key(key)?;
        if base.eq_ignore_ascii_case(name) {
            if base.len() != key.len() || field.is_some() {
                return Err(format!("Ambiguous {name} field"));
            }
            field = Some(value.trim());
        }
    }
    Ok(field)
}

fn collision_integer(entity: &Entity, name: &str) -> Result<i32, String> {
    collision_field(entity, name)?.map_or(Ok(0), |raw| {
        raw.parse()
            .map_err(|_| format!("{name} must be an integer"))
    })
}

pub struct RuntimePropPose {
    pub solid: u8,
    pub transform: glam::DAffine3,
    pub check_followers: bool,
}

pub fn initial_prop_collision_pose(entity: &Entity) -> Result<Option<RuntimePropPose>, String> {
    use crate::brush_model_pose::{initial_offset, require_unparented};
    let class = collision_field(entity, "classname")?
        .ok_or("Missing classname")?
        .to_ascii_lowercase();
    let flags = collision_integer(entity, "spawnflags")?;
    let (solid, check_followers) = match ModelUse::prop(&class) {
        Some(ModelUse::Physics) => {
            if flags & 0x200000 != 0 {
                return Err("Physics with disabled simulation collisions is unsupported".into());
            }
            (6, false)
        }
        Some(ModelUse::Dynamic) => {
            let solid = match collision_integer(entity, "solid")? {
                0 => return Ok(None),
                2 => 2,
                6 => 6,
                _ => return Err("Dynamic prop solid must be 0, 2 or 6".into()),
            };
            if flags & 256 != 0 {
                return Ok(None);
            }
            (
                solid,
                collision_integer(entity, "DisableBoneFollowers")? == 0,
            )
        }
        _ => return Err("Expected a dynamic or physics prop".into()),
    };
    require_unparented(&entity.properties.0)?;
    if let Some(raw) = collision_field(entity, "modelscale")?
        && raw.parse::<f32>() != Ok(1.0)
    {
        return Err("Collision requires unit model scale".into());
    }
    if collision_integer(entity, "CollisionGroup")? != 0 {
        return Err("Custom collision groups are unsupported".into());
    }
    let origin = native_position(initial_offset(&entity.properties.0)?)?;
    let transform = if solid == 2 {
        glam::DAffine3::from_translation(origin)
    } else {
        if let (Some(_), Some(_)) = (
            collision_field(entity, "angle")?,
            collision_field(entity, "angles")?,
        ) {
            return Err("Use only one angle or angles field".into());
        }
        let angles = map_core::query::point_entity_angles(entity)
            .map(|a| a.as_vec3().as_dvec3())
            .filter(|a| a.is_finite())
            .ok_or("Invalid prop angles")?;
        glam::DAffine3::from_mat3_translation(map_core::query::source_angle_basis(angles), origin)
    };
    Ok(Some(RuntimePropPose {
        solid,
        transform,
        check_followers,
    }))
}

pub fn initial_brush_collision_pose(
    materials: &mut Materials<'_>,
    entity: &Entity,
) -> Result<Option<BrushCollisionPose>, String> {
    use crate::brush_model_pose::{initial_rotation, require_unparented};
    let field = |name: &str| collision_integer(entity, name);
    let class = entity
        .classname()
        .ok_or("Missing classname")?
        .to_ascii_lowercase();
    if entity.properties.get_all("classname").count() != 1 {
        return Err("Multiple classnames".into());
    }
    let rotation = match class.as_str() {
        "func_detail" => return Ok(Some(BrushCollisionPose::WORLD)),
        "func_brush" => {
            match field("Solidity")? {
                0 if field("StartDisabled")? != 0 => return Ok(None),
                1 => return Ok(None),
                0 | 2 => {}
                _ => return Err("Solidity must be 0, 1 or 2".into()),
            }
            initial_rotation(&class, &entity.properties.0)?
        }
        "func_wall_toggle" if field("spawnflags")? & 1 != 0 => return Ok(None),
        "func_conveyor" if field("spawnflags")? & 2 != 0 => return Ok(None),
        "func_wall" | "func_wall_toggle" | "func_conveyor" => None,
        _ => return Ok(None),
    };
    require_unparented(&entity.properties.0)?;
    let mut report = Report::default();
    let plan = prepare_brush_model_origins(materials, entity, &mut report, &Control::default())?;
    if let Some(error) = report
        .diagnostics
        .into_iter()
        .find(|item| item.level == crate::Level::Error)
    {
        return Err(error.message);
    }
    let pivot = plan.position.unwrap_or(DVec3::ZERO);
    let transform = rotation.map_or(glam::DAffine3::IDENTITY, |r| {
        glam::DAffine3::from_mat3_translation(r, pivot - r * pivot)
    });
    Ok(Some(BrushCollisionPose {
        transform,
        origin_solid: plan.volumes.first().copied(),
    }))
}

pub struct NodrawBrushModel {
    pub origin: DVec3,
    pub local_bounds: [DVec3; 2],
}

pub fn nodraw_brush_model(game: &GameFs, entity: &Entity) -> Result<NodrawBrushModel, String> {
    if entity.solids.len() > map_core::subobject::MAX_SOLIDS {
        return Err("Nodraw brush model exceeds the preview brush limit".into());
    }
    let solids = entity.solids.iter().filter(|solid| !solid.hidden);
    if solids.clone().any(|solid| {
        !(4..=map_core::subobject::MAX_SIDES).contains(&solid.sides.len())
            || solid.sides.iter().any(|side| side.displacement.is_some())
    }) {
        return Err("Nodraw brush model needs bounded brush solids without displacements".into());
    }
    let control = Control::default();
    let mut materials = Materials::for_geometry(game);
    let mut report = Report::default();
    let plan = prepare_brush_model_origins(&mut materials, entity, &mut report, &control)?;
    let mut carriers = 0;
    let mut mins = DVec3::MAX;
    let mut maxs = DVec3::MIN;
    for solid in solids {
        let origin_volume = plan.volumes.contains(&solid.id);
        for side in &solid.sides {
            let material = materials.load(&side.material)?;
            let material = materials.get(material);
            let expected = if origin_volume {
                contents::ORIGIN
            } else {
                contents::SOLID
            };
            if !material.found
                || material.draws
                || material.contents != expected
                || material.surface & surf::NODRAW == 0
                || material.surface & (surf::SKY | surf::SKY2D) != 0
                || !material.unsupported_flags.is_empty()
            {
                return Err(
                    "Use nodraw faces on the carrier and origin faces on its origin brush".into(),
                );
            }
        }
        if !origin_volume {
            if let Some(geometry) = checked_geometry(solid, &mut report)
                && let Some(origin) = plan.position
            {
                let low = geometry.mins - origin;
                let high = geometry.maxs - origin;
                if !within_compile_bounds(low) || !within_compile_bounds(high) {
                    return Err(
                        "Nodraw brush model local geometry exceeds Source map coordinates".into(),
                    );
                }
                mins = mins.min(low);
                maxs = maxs.max(high);
            }
            carriers += 1;
        }
    }
    if let Some(error) = report
        .diagnostics
        .iter()
        .find(|item| item.level == crate::Level::Error)
    {
        return Err(error.message.clone());
    }
    if carriers == 0 {
        return Err(
            "Nodraw brush model needs a carrier brush in addition to any origin brush".into(),
        );
    }
    Ok(NodrawBrushModel {
        origin: plan
            .position
            .ok_or("Nodraw brush model needs an explicit origin or one origin brush")?,
        local_bounds: [mins, maxs],
    })
}

fn prepare_brush_model_origins(
    materials: &mut Materials<'_>,
    entity: &Entity,
    report: &mut Report,
    control: &Control,
) -> Result<OriginPlan, String> {
    let brush_model = entity.solids.iter().any(|solid| !solid.hidden);
    if brush_model {
        if entity
            .properties
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("origin") && key != "origin")
        {
            return Err("Brush-model origin requires canonical property origin".into());
        }
        crate::brush_model_pose::initial_offset(&entity.properties.0)?;
        for connection in entity.connections.iter().flatten() {
            if crate::brush_model_pose::pose_key(&connection.output)?.eq_ignore_ascii_case("origin")
            {
                return Err(
                    "Brush-model origin cannot be supplied through a connection output".into(),
                );
            }
        }
    }
    let mut plan = prepare_origins(materials, entity, report, control)?;
    if brush_model {
        plan.position = plan.position.map(native_position).transpose()?;
    }
    Ok(plan)
}

impl Map<'_> {
    pub(super) fn origin_material(
        &mut self,
        solid: &Solid,
        control: &Control,
    ) -> Result<bool, String> {
        origin_material(&mut self.materials, solid, control)
    }
    pub(super) fn prepare_origins(
        &mut self,
        entity: &Entity,
        report: &mut Report,
        control: &Control,
    ) -> Result<OriginPlan, String> {
        prepare_brush_model_origins(&mut self.materials, entity, report, control)
    }
}
