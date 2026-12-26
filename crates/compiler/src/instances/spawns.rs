use super::*;

pub(super) fn admit(entity: &Entity) -> Result<(), String> {
    runtime::point(entity)?;
    for (key, value) in entity.properties.iter() {
        let lower = key.to_ascii_lowercase();
        if runtime::link_field(&lower) {
            continue;
        }
        if key != lower.as_str() {
            return Err(format!(
                "Child player spawn requires canonical property {lower}"
            ));
        }
        match key {
            "classname" | "origin" | "angles" | "angle" => {}
            "spawnflags" if value.parse::<i32>().ok() == Some(0) => {}
            "spawnflags" => return Err("Child player spawn requires integer spawnflags 0".into()),
            _ => return Err(format!("Child player spawn property {key} is unsupported")),
        }
    }
    if !matches!(
        entity.classname(),
        Some("info_player_terrorist" | "info_player_counterterrorist")
    ) {
        return Err(
            "Child player spawn requires a canonical terrorist or counterterrorist classname"
                .into(),
        );
    }
    entities::check_pose(entity, entities::Kind::PlayerSpawn)
}
