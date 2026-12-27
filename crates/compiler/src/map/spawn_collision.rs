use std::cell::OnceCell;
use std::collections::BTreeMap;

use glam::{DAffine3, DMat3, DVec3, Vec3};
use map_core::BrushGeometry;
use map_core::brush::{is_door, is_linear_mover};
use map_core::fog::{self, ParentContext};
use map_core::query::source_angle_basis;
use source_formats::entity_resources::ModelUse;
use source_formats::vmf::{Entity, Vmf};

use super::origins::{OriginPlan, native_position, prepare_brush_model_origins};
use super::within_compile_bounds;
use crate::brush_model_pose::require_unparented;
use crate::materials::Materials;
use crate::{Control, Report};

pub struct BrushCollisionPose {
    pub transform: DAffine3,
    pub origin_solid: Option<u32>,
}

impl BrushCollisionPose {
    pub const WORLD: Self = Self {
        transform: DAffine3::IDENTITY,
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

fn collision_angles(entity: &Entity) -> Result<DVec3, String> {
    if let (Some(_), Some(_)) = (
        collision_field(entity, "angle")?,
        collision_field(entity, "angles")?,
    ) {
        return Err("Use only one angle or angles field".into());
    }
    map_core::query::point_entity_angles(entity)
        .map(|a| a.as_vec3().as_dvec3())
        .filter(|a| a.is_finite())
        .ok_or("Invalid angles".into())
}

pub(crate) fn collision_number(entity: &Entity, name: &str) -> Result<f32, String> {
    collision_field(entity, name)?.map_or(Ok(0.0), |raw| {
        raw.parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{name} must be finite"))
    })
}

pub struct RuntimePropPose {
    pub solid: u8,
    pub transform: DAffine3,
    pub check_followers: bool,
}

pub fn initial_prop_collision_pose(entity: &Entity) -> Result<Option<RuntimePropPose>, String> {
    use crate::brush_model_pose::initial_offset;
    let class = collision_field(entity, "classname")?
        .ok_or("Missing classname")?
        .to_ascii_lowercase();
    let flags = collision_integer(entity, "spawnflags")?;
    let (solid, check_followers) = match ModelUse::prop(&class) {
        Some(ModelUse::Physics) => {
            if class == "prop_physics_multiplayer" {
                return Err(
                    "Multiplayer physics mode depends on model data and server settings".into(),
                );
            }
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
        DAffine3::from_translation(origin)
    } else {
        let angles = collision_angles(entity)?;
        DAffine3::from_mat3_translation(source_angle_basis(angles), origin)
    };
    Ok(Some(RuntimePropPose {
        solid,
        transform,
        check_followers,
    }))
}

pub(crate) fn slide_projection([low, high]: [DVec3; 2], angles: Vec3) -> (Vec3, f32) {
    let direction = source_angle_basis(angles.as_dvec3()).x_axis.as_vec3();
    // CS:S expands the BSP model by one unit on each side before the door subtracts two.
    let size = (high.as_vec3() + 1.0) - (low.as_vec3() - 1.0) - 2.0;
    (direction, (direction * size).abs().element_sum())
}

fn slide_offset(
    materials: &mut Materials<'_>,
    entity: &Entity,
    plan: &OriginPlan,
    pivot: DVec3,
) -> Result<DVec3, String> {
    let angles = match collision_field(entity, "movedir")? {
        None => DVec3::ZERO,
        Some(raw) => source_formats::vmf::parse_vec3(raw).ok_or("Invalid door movedir")?,
    };
    let angles = angles.as_vec3();
    if !angles.is_finite() {
        return Err("Door movedir must contain three finite angles".into());
    }
    let lip = collision_number(entity, "lip")?;
    let mut low = DVec3::MAX;
    let mut high = DVec3::MIN;
    for solid in entity
        .solids
        .iter()
        .filter(|s| !s.hidden && !plan.volumes.contains(&s.id))
    {
        if solid.sides.len() > map_core::checks::MAX_CHECKED_BRUSH_SIDES
            || solid.sides.iter().any(|s| s.displacement.is_some())
        {
            return Err(format!(
                "Cannot calculate door bounds for solid {}",
                solid.id
            ));
        }
        let geometry = BrushGeometry::from_solid(solid)
            .map_err(|e| format!("Door solid {}: {e}", solid.id))?;
        if materials.collision_contents(solid, &geometry)? == 0 {
            continue;
        }
        low = low.min(geometry.mins - pivot);
        high = high.max(geometry.maxs - pivot);
    }
    if !within_compile_bounds(low) || !within_compile_bounds(high) {
        return Err("Sliding door needs compiled brush bounds within the map limits".into());
    }
    let (direction, span) = slide_projection([low, high], angles);
    let travel = span - lip;
    let opened = (pivot.as_vec3() + direction * travel).as_dvec3();
    if !within_compile_bounds(opened) {
        return Err("Open door position exceeds the map limits. Check movedir and lip".into());
    }
    Ok(opened - pivot)
}

fn open_door_rotation(entity: &Entity, flags: i32, initial: DVec3) -> Result<DVec3, String> {
    let mut angles = initial.as_vec3();
    let axis = if flags & 64 != 0 {
        2
    } else if flags & 128 != 0 {
        0
    } else {
        1
    };
    let distance = collision_number(entity, "distance")?;
    angles[axis] += if flags & 2 != 0 { -distance } else { distance };
    if !angles.is_finite() {
        return Err("Open door angles exceed native coordinates".into());
    }
    Ok(angles.as_dvec3())
}

fn origin_plan(materials: &mut Materials<'_>, entity: &Entity) -> Result<OriginPlan, String> {
    let mut report = Report::default();
    let plan = prepare_brush_model_origins(materials, entity, &mut report, &Control::default())?;
    if let Some(error) = report
        .diagnostics
        .into_iter()
        .find(|item| item.level == crate::Level::Error)
    {
        return Err(error.message);
    }
    Ok(plan)
}

#[derive(Clone, Copy)]
struct DoorMotion {
    delta: DAffine3,
    rotation: DMat3,
}

fn door_pose(
    materials: &mut Materials<'_>,
    entity: &Entity,
) -> Result<(BrushCollisionPose, DoorMotion), String> {
    require_unparented(&entity.properties.0)?;
    let class = collision_field(entity, "classname")?.ok_or("Missing door classname")?;
    let rotating = match class.to_ascii_lowercase().as_str() {
        "func_door" => false,
        "func_door_rotating" => true,
        _ => return Err(format!("Unsupported brush parent {class}")),
    };
    if !entity.solids.iter().any(|s| !s.hidden) {
        return Err("Door has no visible brush".into());
    }
    let flags = collision_integer(entity, "spawnflags")?;
    let open = match collision_integer(entity, "spawnpos")? {
        0 => flags & 1 != 0,
        1 => true,
        _ => return Err("Door spawnpos must be 0 or 1".into()),
    };
    let plan = origin_plan(materials, entity)?;
    let pivot = plan.position.unwrap_or(DVec3::ZERO);
    let initial = collision_angles(entity)?;
    let initial_rotation = source_angle_basis(initial);
    let rotation = if open && rotating {
        source_angle_basis(open_door_rotation(entity, flags, initial)?)
    } else {
        initial_rotation
    };
    let mut position = pivot;
    if open && !rotating {
        position += slide_offset(materials, entity, &plan, pivot)?;
    }
    let transform = |r: DMat3| DAffine3::from_mat3_translation(r, position - r * pivot);
    let pose = BrushCollisionPose {
        transform: transform(rotation),
        origin_solid: plan.volumes.first().copied(),
    };
    let delta = transform(rotation * initial_rotation.transpose());
    Ok((pose, DoorMotion { delta, rotation }))
}

pub struct BrushCollisionScene<'a> {
    vmf: &'a Vmf,
    parents: OnceCell<Result<ParentContext<'a>, String>>,
    motions: BTreeMap<&'a str, Result<DoorMotion, String>>,
    remaining: usize,
}

impl<'a> BrushCollisionScene<'a> {
    pub fn new(vmf: &'a Vmf) -> Self {
        Self {
            vmf,
            parents: OnceCell::new(),
            motions: BTreeMap::new(),
            remaining: fog::MAX_NAME_MATCH_BYTES,
        }
    }

    fn parent(
        &mut self,
        materials: &mut Materials<'_>,
        name: &'a str,
    ) -> Result<DoorMotion, String> {
        let context = self
            .parents
            .get_or_init(|| ParentContext::new(self.vmf))
            .as_ref()
            .map_err(Clone::clone)?;
        self.motions
            .entry(name)
            .or_insert_with(|| {
                let parent =
                    context.named_entity_bounded(name, "parentname", &mut self.remaining)?;
                door_pose(materials, parent).map(|(_, motion)| motion)
            })
            .clone()
            .map_err(|reason| format!("Parent {name:?}: {reason}"))
    }

    pub fn pose(
        &mut self,
        materials: &mut Materials<'_>,
        entity: &'a Entity,
    ) -> Result<Option<BrushCollisionPose>, String> {
        let field = |name: &str| collision_integer(entity, name);
        let authored_rotation = || collision_angles(entity).map(source_angle_basis);
        let class = collision_field(entity, "classname")?
            .ok_or("Missing classname")?
            .to_ascii_lowercase();
        let rotation = match class.as_str() {
            map_core::brush::DETAIL_CLASS => return Ok(Some(BrushCollisionPose::WORLD)),
            "func_brush" => {
                match field("Solidity")? {
                    0 if field("StartDisabled")? != 0 => return Ok(None),
                    1 => return Ok(None),
                    0 | 2 => {}
                    _ => return Err("Solidity must be 0, 1 or 2".into()),
                }
                Some(authored_rotation()?)
            }
            "func_wall_toggle" if field("spawnflags")? & 1 != 0 => return Ok(None),
            "func_conveyor" if field("spawnflags")? & 2 != 0 => return Ok(None),
            "func_wall"
            | "func_wall_toggle"
            | "func_conveyor"
            | "func_breakable"
            | "func_breakable_surf" => None,
            name if is_door(name) || is_linear_mover(name) => {
                if field("spawnflags")? & 8 != 0 {
                    return Ok(None);
                }
                if is_door(name) {
                    return door_pose(materials, entity).map(|(pose, _)| Some(pose));
                }
                Some(authored_rotation()?)
            }
            "func_rotating" if field("spawnflags")? & 64 != 0 => return Ok(None),
            "func_rot_button" | "momentary_rot_button" if field("spawnflags")? & 1 != 0 => {
                return Ok(None);
            }
            "func_rotating" | "func_button" | "func_rot_button" | "momentary_rot_button" => {
                Some(authored_rotation()?)
            }
            _ => return Ok(None),
        };
        let plan = origin_plan(materials, entity)?;
        let pivot = plan.position.unwrap_or(DVec3::ZERO);
        collision_field(entity, "parentname")?;
        let parent = fog::fixed_parent_binding(entity)?
            .map(|name| self.parent(materials, name))
            .transpose()?;
        let (position, rotation) = match parent {
            None => (pivot, rotation.unwrap_or(DMat3::IDENTITY)),
            Some(motion) => {
                let position = motion.delta.transform_point3(pivot);
                // Walls and breakables reset their local angles after the parent moves.
                let rotation = rotation.map_or(motion.rotation, |r| motion.delta.matrix3 * r);
                (position, rotation)
            }
        };
        Ok(Some(BrushCollisionPose {
            transform: DAffine3::from_mat3_translation(rotation, position - rotation * pivot),
            origin_solid: plan.volumes.first().copied(),
        }))
    }
}
