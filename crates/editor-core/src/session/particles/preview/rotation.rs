use glam::Vec3;
use render::particle_preview::Rotation;
use source_formats::gamefs::GameFs;
use source_formats::vmf::Entity;

use super::{require_rest_pose, unique_property};

const START_ON: u32 = 1;
const REVERSE: u32 = 2;
const X_AXIS: u32 = 4;
const Y_AXIS: u32 = 8;
const ACCELERATE: u32 = 16;
const NOT_SOLID: u32 = 64;
const SOUND_RADII: u32 = 128 | 256 | 512;
const REQUIRED_FLAGS: u32 = START_ON | NOT_SOLID;
const AXES: u32 = X_AXIS | Y_AXIS;
const ALLOWED_FLAGS: u32 = REQUIRED_FLAGS | REVERSE | AXES | ACCELERATE | SOUND_RADII;
const DEFAULT_SPEED: f32 = 100.0;

fn property<'a>(entity: &'a Entity, key: &str) -> Result<Option<&'a str>, String> {
    Ok(unique_property(entity, key)?.map(str::trim))
}

pub(super) fn resolve(
    game: &GameFs,
    entity: &Entity,
    tool_textures: bool,
) -> Result<Rotation, String> {
    if tool_textures {
        return Err("Turn off Tool textures to preview a nodraw rotating parent".into());
    }
    for key in ["classname", "targetname", "parentname", "parentattachment"] {
        property(entity, key)?;
    }
    if entity.solids.is_empty() {
        return Err("Rotating parent needs a nodraw brush model".into());
    }
    let flags = property(entity, "spawnflags")?
        .unwrap_or("0")
        .parse::<u32>()
        .map_err(|_| "Rotating parent spawnflags must be an unsigned integer")?;
    if flags & REQUIRED_FLAGS != REQUIRED_FLAGS
        || flags & !ALLOWED_FLAGS != 0
        || flags & AXES == AXES
    {
        return Err("Rotating parents require Start ON, Not Solid and one axis".into());
    }
    if property(entity, "solidbsp")?.unwrap_or("0").parse::<u32>() != Ok(0) {
        return Err("Rotating parents require VPhysics Solid Type with Not Solid enabled".into());
    }
    require_rest_pose(entity)?;
    let speed = property(entity, "maxspeed")?
        .unwrap_or("0")
        .parse::<f32>()
        .ok()
        .filter(|speed| speed.is_finite())
        .ok_or("Rotating parent Max Rotation Speed must be a finite number")?
        .abs();
    let speed = if speed == 0.0 { DEFAULT_SPEED } else { speed };
    let pivot = compiler::map::nodraw_brush_model_origin(game, entity)?.as_vec3();
    let axis = match flags & AXES {
        X_AXIS => Vec3::X,
        Y_AXIS => Vec3::Y,
        _ => Vec3::Z,
    };
    let degrees_per_second = if flags & REVERSE == 0 { speed } else { -speed };
    let friction = if flags & ACCELERATE == 0 {
        None
    } else {
        Some(
            property(entity, "fanfriction")?
                .unwrap_or("0")
                .parse::<f64>()
                .map_err(|_| "Rotating parent Friction must be numeric")?,
        )
    };
    Rotation::new(pivot, axis, degrees_per_second, friction)
}
