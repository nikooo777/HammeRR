use glam::{DAffine3, DMat3, DQuat, DVec3};
use source_formats::model::PhysicsRig;
use source_formats::vmf::{Entity, format_vec3, parse_vec3};

use crate::query::{source_angle_basis, source_angle_rotation};
use crate::transform::angles_from_frame;

pub const OVERRIDE: &str = "angleOverride";
const MAX_POSE_BYTES: usize = 1023;

pub fn is_ragdoll(entity: &Entity) -> bool {
    entity
        .classname()
        .is_some_and(|name| name.eq_ignore_ascii_case("prop_ragdoll"))
}

pub fn overrides(entity: &Entity) -> Result<Option<Vec<DVec3>>, String> {
    if !is_ragdoll(entity) {
        return Ok(None);
    }
    let Some(raw) = entity
        .properties
        .unique(OVERRIDE)?
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if raw.len() > MAX_POSE_BYTES {
        return Err("Ragdoll angleOverride exceeds 1023 bytes".into());
    }
    let mut fields = raw.split(',');
    let mut angles = Vec::new();
    while let Some(index) = fields.next() {
        if index.trim().parse::<usize>().ok() != Some(angles.len()) {
            return Err("Pose needs all physics bodies in index order, starting at 0".into());
        }
        let value = fields
            .next()
            .and_then(parse_vec3)
            .filter(|v| v.as_vec3().is_finite())
            .ok_or_else(|| format!("Invalid pitch, yaw or roll for body {index}"))?;
        angles.push(value.as_vec3().as_dvec3().map(|a| a % 360.0));
    }
    Ok(Some(angles))
}

pub fn encode(angles: &[DVec3]) -> Result<String, String> {
    if angles.is_empty() || angles.iter().any(|a| !a.is_finite()) {
        return Err("A pose needs finite body angles".into());
    }
    let mut text = String::new();
    for (index, angles) in angles.iter().enumerate() {
        if index != 0 {
            text.push(',');
        }
        let rounded = angles.map(|a| ((a % 360.) * 100_000.).round() / 100_000.);
        text.push_str(&format!("{index},{}", format_vec3(rounded)));
    }
    if text.len() > MAX_POSE_BYTES {
        return Err("The pose needs more than 1023 bytes in angleOverride".into());
    }
    Ok(text)
}

pub(crate) fn rotate(entity: &mut Entity, rotation: DQuat) -> Result<(), String> {
    if let Some(mut values) = overrides(entity)? {
        for v in &mut values {
            let frame = DMat3::from_quat(rotation * source_angle_rotation(*v));
            *v = angles_from_frame(frame).map_err(|error| error.to_string())?;
        }
        entity.properties.set(OVERRIDE, encode(&values)?);
    }
    Ok(())
}

pub fn relative_bind(rig: &PhysicsRig, index: usize, parent: usize) -> DAffine3 {
    rig.parts[parent].bind.inverse() * rig.parts[index].bind
}

/// Native overrides store world rotations. The root is at the entity origin.
pub fn frames(rig: &PhysicsRig, origin: DVec3, angles: &[DVec3]) -> Result<Vec<DAffine3>, String> {
    if angles.len() != rig.parts.len() {
        return Err(format!(
            "Pose has {} bodies but the model needs {}",
            angles.len(),
            rig.parts.len()
        ));
    }
    let mut frames: Vec<DAffine3> = Vec::with_capacity(angles.len());
    for (i, (part, &angles)) in rig.parts.iter().zip(angles).enumerate() {
        let point = match &part.joint {
            Some(joint) => {
                let parent = frames
                    .get(joint.parent)
                    .ok_or("Pose requires parent-before-child physics bodies")?;
                parent.transform_point3(relative_bind(rig, i, joint.parent).translation)
            }
            None if i == 0 => origin,
            None => return Err("Pose needs one root body".into()),
        };
        frames.push(DAffine3::from_mat3_translation(
            source_angle_basis(angles),
            point,
        ));
    }
    Ok(frames)
}
