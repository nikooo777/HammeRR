use super::*;

pub(super) fn check_pose(entity: &Entity) -> Result<(), String> {
    if entity.properties.get("origin").is_none() {
        return Err("Child spotlight target requires canonical property origin".into());
    }
    if vector(entity, "origin")?.abs().max_element() > crate::map::MAX_COMPILE_COORD {
        return Err("Child spotlight target origin exceeds finite Source compile bounds".into());
    }
    vector(entity, "angles")?;
    Ok(())
}

pub(super) fn positions<'a>(
    vmf: &'a Vmf,
    work: &mut usize,
    control: &Control,
) -> Result<map_core::light::Targets<'a>, String> {
    let mut positions = map_core::light::Targets::new();
    for entity in vmf
        .entities
        .iter()
        .filter(|e| !e.hidden && e.classname() == Some("info_target"))
    {
        check_pose(entity)?;
        if let Some(name) = entity
            .properties
            .get("targetname")
            .filter(|n| !n.is_empty())
        {
            names::charge(work, name.len() + 1, control)?;
            positions
                .entry(name)
                .or_default()
                .push(entity.origin().unwrap());
        }
    }
    Ok(positions)
}

pub(super) fn check_poses(
    entity: &Entity,
    targets: &map_core::light::Targets<'_>,
    transforms: &[map_core::edit::Transform],
    work: &mut usize,
    control: &Control,
) -> Result<(), String> {
    let Some(mut target) = map_core::light::target(entity.properties.get("target"), targets)?
    else {
        return Ok(());
    };
    names::charge(work, transforms.len().saturating_mul(2), control)?;
    let mut origin = vector(entity, "origin")?;
    map_core::light::direction(None, None, None, origin, Some(target))?;
    for transform in transforms.iter().rev() {
        control.checkpoint()?;
        origin = map_core::transform::transform_point(origin, *transform)
            .map_err(|error| error.to_string())?;
        target = map_core::transform::transform_point(target, *transform)
            .map_err(|error| error.to_string())?;
        for point in [origin, target] {
            if !point.is_finite()
                || !point.as_vec3().is_finite()
                || point.abs().max_element() > crate::map::MAX_COMPILE_COORD
            {
                return Err(
                    "Child spotlight target pose exceeds finite Source compile bounds".into(),
                );
            }
        }
        map_core::light::direction(None, None, None, origin, Some(target))?;
    }
    Ok(())
}
