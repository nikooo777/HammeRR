use glam::{DVec3, Vec3};
use render::particle_preview::Rotation;
use source_formats::gamefs::GameFs;
use source_formats::vmf::{Entity, parse_vec3};

const START_ON: u32 = 1;
const REVERSE: u32 = 2;
const X_AXIS: u32 = 4;
const Y_AXIS: u32 = 8;
const NOT_SOLID: u32 = 64;
const SOUND_RADII: u32 = 128 | 256 | 512;
const REQUIRED_FLAGS: u32 = START_ON | NOT_SOLID;
const AXES: u32 = X_AXIS | Y_AXIS;
const ALLOWED_FLAGS: u32 = REQUIRED_FLAGS | REVERSE | AXES | SOUND_RADII;
const DEFAULT_SPEED: f32 = 100.0;

fn property<'a>(entity: &'a Entity, key: &str) -> Result<Option<&'a str>, String> {
    let mut field = None;
    for (name, value) in entity.properties.iter() {
        let trimmed = name.trim_end_matches(' ');
        let base = trimmed.split_once('#').map_or(trimmed, |(base, _)| base);
        if base.eq_ignore_ascii_case(key)
            && (base.len() != name.len() || field.replace(value.trim()).is_some())
        {
            return Err(format!("Rotating parent needs one unambiguous {key} field"));
        }
    }
    Ok(field)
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
        return Err(
            "Rotating parents require Start ON, Not Solid and constant speed on one axis".into(),
        );
    }
    if property(entity, "solidbsp")?.unwrap_or("0").parse::<u32>() != Ok(0) {
        return Err("Rotating parents require VPhysics Solid Type with Not Solid enabled".into());
    }
    let angles = property(entity, "angles")?;
    let angle = property(entity, "angle")?;
    if (angles.is_some() && angle.is_some())
        || map_core::query::point_entity_angles(entity) != Some(DVec3::ZERO)
    {
        return Err("Rotating parents require an authored starting angle of zero".into());
    }
    for key in ["velocity", "basevelocity", "avelocity"] {
        if property(entity, key)?.is_some_and(|value| parse_vec3(value) != Some(DVec3::ZERO)) {
            return Err(format!("Rotating parents require zero initial {key}"));
        }
    }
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
    Ok(Rotation {
        pivot,
        axis,
        degrees_per_second,
    })
}
