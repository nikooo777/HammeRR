use glam::{DAffine3, DMat3, DVec3, Vec3};
use map_core::brush::{is_door, is_linear_mover};
use map_core::query::source_angle_basis;

use super::{field, integer, number, slide_projection, within_compile_bounds};
use crate::map::MAX_COMPILE_COORD;

const MAX_LOCAL_ANGLE: f32 = 360_000.0;

#[derive(Clone, Copy)]
pub(crate) struct SpawnFrame {
    pub authored: DAffine3,
    pub initial: DAffine3,
}

fn is_platform(class: &str) -> bool {
    matches!(
        class,
        "func_plat" | "func_platrot" | "func_trackchange" | "func_trackautochange"
    )
}

pub(crate) fn resets_angles(class: &str) -> bool {
    match class.to_ascii_lowercase().as_str() {
        "func_wall"
        | "func_wall_toggle"
        | "func_conveyor"
        | "func_illusionary"
        | "func_breakable"
        | "func_breakable_surf" => true,
        name => is_platform(name),
    }
}

pub(crate) fn spawn_parent_class(class: &str) -> Option<bool> {
    match class.to_ascii_lowercase().as_str() {
        "info_target"
        | "prop_dynamic"
        | "prop_dynamic_override"
        | "prop_physics"
        | "prop_physics_override" => Some(false),
        "func_brush"
        | "func_reflective_glass"
        | "func_lod"
        | "func_physbox"
        | "func_physbox_multiplayer"
        | "func_rotating"
        | "func_button"
        | "func_rot_button"
        | "momentary_rot_button"
        | "func_buyzone"
        | "func_hostage_rescue"
        | "func_bomb_target"
        | "func_escapezone"
        | "func_vip_safetyzone" => Some(true),
        name if is_door(name) || is_linear_mover(name) || resets_angles(name) => Some(true),
        name if name.starts_with("trigger_")
            && map_core::instance_parameters::runtime_brush_class(name).is_some() =>
        {
            Some(true)
        }
        _ => None,
    }
}

fn local_angles(basis: DMat3) -> Vec3 {
    let forward = basis.x_axis.as_vec3();
    let left = basis.y_axis.as_vec3();
    let xy = forward.truncate().length();
    let pitch = (-forward.z).atan2(xy);
    // SetParent uses MatrixToAngles, which folds roll into yaw near vertical.
    let (yaw, roll) = if xy > 0.001 {
        (
            forward.y.atan2(forward.x),
            left.z.atan2(basis.z_axis.z as f32),
        )
    } else {
        ((-left.x).atan2(left.y), 0.0)
    };
    Vec3::new(pitch, yaw, roll).map(f32::to_degrees)
}

fn rotation_axis(flags: i32) -> usize {
    if flags & 64 != 0 {
        2
    } else if flags & 128 != 0 {
        0
    } else {
        1
    }
}

fn check_origin(position: Vec3) -> Result<(), String> {
    if !position.is_finite() || position.abs().max_element() >= MAX_COMPILE_COORD as f32 {
        return Err(format!(
            "Local origin coordinates must be strictly inside ±{MAX_COMPILE_COORD}"
        ));
    }
    Ok(())
}

fn check_angles(angles: Vec3) -> Result<(), String> {
    if !angles.is_finite() || angles.abs().max_element() >= MAX_LOCAL_ANGLE {
        return Err(format!(
            "Local angles must be finite and strictly inside ±{MAX_LOCAL_ANGLE} degrees"
        ));
    }
    Ok(())
}

fn slide(fields: &[(String, String)], bounds: [DVec3; 2]) -> Result<Vec3, String> {
    let angles = match field(fields, "movedir")? {
        None => Vec3::ZERO,
        Some(raw) => source_formats::vmf::parse_vec3(raw)
            .ok_or("Invalid door movedir")?
            .as_vec3(),
    };
    check_angles(angles).map_err(|error| format!("Door movedir: {error}"))?;
    let (direction, span) = slide_projection(bounds, angles);
    Ok(direction * (span - number(fields, "lip")?))
}

fn platform(
    class: &str,
    fields: &[(String, String)],
    position: &mut Vec3,
    bounds: impl FnOnce() -> Result<[DVec3; 2], String>,
) -> Result<Vec3, String> {
    let flags = integer(fields, "spawnflags")?;
    let switch = matches!(class, "func_trackchange" | "func_trackautochange");
    let bottom = if switch {
        flags & 8 != 0
    } else {
        field(fields, "targetname")?.is_none_or(str::is_empty)
    };
    let mut angles = Vec3::ZERO;
    if bottom {
        if !switch || flags & 16 == 0 {
            let height = number(fields, "height")?;
            if height != 0.0 {
                position.z -= height;
            } else {
                let [low, high] = bounds()?;
                let padded = (high.z as f32 + 1.0) - (low.z as f32 - 1.0);
                position.z = position.z - padded + 8.0;
            }
        }
    } else if class != "func_plat" {
        angles[rotation_axis(flags)] = number(fields, "rotation")?;
    }
    Ok(angles)
}

pub(crate) fn spawn_frame(
    class: &str,
    fields: &[(String, String)],
    pivot: DVec3,
    angles: DVec3,
    parent: Option<SpawnFrame>,
    bounds: impl FnOnce() -> Result<[DVec3; 2], String>,
) -> Result<SpawnFrame, String> {
    let class = class.to_ascii_lowercase();
    check_angles(angles.as_vec3())?;
    let authored = DAffine3::from_mat3_translation(source_angle_basis(angles), pivot);
    // Ordinary parents are linked before Spawn changes either entity's local pose.
    let (mut position, mut local, base) = if let Some(parent) = parent {
        if matches!(
            class.as_str(),
            "func_physbox" | "func_physbox_multiplayer" | "prop_physics" | "prop_physics_override"
        ) {
            return Err(format!(
                "Parented physics objects ({class}) are unsupported"
            ));
        }
        let inverse = parent.authored.matrix3.transpose();
        let offset = (inverse * (pivot - parent.authored.translation)).as_vec3();
        check_origin(offset)?;
        (
            offset,
            local_angles(inverse * authored.matrix3),
            parent.initial,
        )
    } else {
        (pivot.as_vec3(), angles.as_vec3(), DAffine3::IDENTITY)
    };
    match class.as_str() {
        name if is_platform(name) => {
            local = platform(&class, fields, &mut position, bounds)?;
            check_origin(position)?;
        }
        name if resets_angles(name) => local = Vec3::ZERO,
        name if is_door(name) => {
            let flags = integer(fields, "spawnflags")?;
            let open = match integer(fields, "spawnpos")? {
                0 => flags & 1 != 0,
                1 => true,
                _ => return Err("Door spawnpos must be 0 or 1".into()),
            };
            if open && name == "func_door" {
                position += slide(fields, bounds()?)?;
                check_origin(position)?;
            } else if open {
                let distance = number(fields, "distance")?;
                local[rotation_axis(flags)] += if flags & 2 != 0 { -distance } else { distance };
            }
        }
        "prop_dynamic" | "prop_dynamic_override" | "prop_physics" | "prop_physics_override"
            if field(fields, "modelscale")?
                .is_some_and(|raw| raw.trim().parse::<f32>() != Ok(1.0)) =>
        {
            return Err("Collision requires unit model scale".into());
        }
        _ => {}
    }
    check_angles(local)?;
    let initial = base
        * DAffine3::from_mat3_translation(
            source_angle_basis(local.as_dvec3()),
            position.as_dvec3(),
        );
    if !within_compile_bounds(pivot)
        || !authored.is_finite()
        || !initial.is_finite()
        || !within_compile_bounds(initial.translation)
    {
        return Err(format!(
            "Initial {class} pose must be finite and within Source coordinate limits"
        ));
    }
    Ok(SpawnFrame { authored, initial })
}
