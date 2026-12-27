use source_formats::bsp::LightingKind;
use source_formats::entity_resources::ModelUse;

use super::*;

const MAX_CHILD_LIGHT_APPEARANCE: u8 = 11;

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Point,
    Spot,
    Environment,
    Fog,
    Sprite,
    StaticProp,
    RuntimeProp,
    Runtime,
    LightingOrigin,
    SpotlightTarget,
    PlayerSpawn,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Point | Self::Spot => "light",
            Self::Environment => "environment light",
            Self::Fog => "fog controller",
            Self::Sprite => "sprite",
            Self::StaticProp => "prop",
            Self::RuntimeProp => "runtime prop",
            Self::Runtime => "runtime entity",
            Self::LightingOrigin => "lighting origin",
            Self::SpotlightTarget => "spotlight target",
            Self::PlayerSpawn => "player spawn",
        }
    }
}

pub(super) fn kind(entity: &Entity) -> Option<Kind> {
    match entity.classname()? {
        "light" => Some(Kind::Point),
        "light_spot" => Some(Kind::Spot),
        "light_environment" => Some(Kind::Environment),
        "env_fog_controller" => Some(Kind::Fog),
        "env_sprite" => Some(Kind::Sprite),
        "prop_static" => Some(Kind::StaticProp),
        "info_lighting" => Some(Kind::LightingOrigin),
        "info_target" => Some(Kind::SpotlightTarget),
        "info_player_terrorist" | "info_player_counterterrorist" => Some(Kind::PlayerSpawn),
        class if ModelUse::prop(class).is_some_and(ModelUse::breakable) => Some(Kind::RuntimeProp),
        class
            if entity.solids.is_empty()
                && !map_core::light::is_not_compiled_as_entity(class)
                && !is_instance(entity)
                && !declarations::is_declaration(entity)
                && !cubemaps::is_helper(entity)
                && !visclusters::is_helper(entity)
                && !occluders::is_helper(entity)
                && !brush_models::is_model(entity)
                && !map_core::brush::is_detail(entity) =>
        {
            Some(Kind::Runtime)
        }
        _ => None,
    }
}

pub(super) fn admit_with_targets(
    entity: &Entity,
    kind: Kind,
    targets: &map_core::light::Targets<'_>,
    definitions: &source_formats::fgd::Catalog,
    light_groups: &mut crate::lighting::styles::Groups,
) -> Result<(), String> {
    match kind {
        Kind::Fog => return fog::admit(entity),
        Kind::Sprite => return sprites::admit(entity),
        Kind::PlayerSpawn => return spawns::admit(entity),
        Kind::LightingOrigin => return names::admit(entity),
        Kind::SpotlightTarget => return runtime::admit(entity, definitions),
        Kind::StaticProp => return props::admit(entity),
        Kind::Runtime => return runtime::admit(entity, definitions),
        Kind::RuntimeProp => return props::admit_runtime(entity),
        Kind::Point | Kind::Spot | Kind::Environment => {}
    }
    runtime::point(entity)?;
    let named = entity
        .properties
        .get("targetname")
        .is_some_and(|name| !name.is_empty());
    for (key, value) in entity.properties.iter() {
        let lower = key.to_ascii_lowercase();
        if runtime::link_field(&lower) && lower != "target" {
            continue;
        }
        match lower.as_str() {
            "classname" | "origin" | "angles" | "angle" => {}
            "pitch" if matches!(kind, Kind::Spot | Kind::Environment) => {
                if key != "pitch" {
                    let label = if matches!(kind, Kind::Environment) {
                        "environment light"
                    } else {
                        "spotlight"
                    };
                    return Err(format!(
                        "Static child {label} requires canonical property pitch"
                    ));
                }
            }
            "_light" | "_lighthdr" | "_lightscalehdr" => {}
            "_ambient" | "_ambienthdr" | "_ambientscalehdr" | "sunspreadangle"
                if matches!(kind, Kind::Environment) => {}
            "_constant_attn"
            | "_linear_attn"
            | "_quadratic_attn"
            | "_distance"
            | "_fifty_percent_distance"
            | "_zero_percent_distance"
            | "_hardfalloff"
                if !matches!(kind, Kind::Environment) => {}
            "_inner_cone" | "_cone" | "_exponent" if matches!(kind, Kind::Spot) => {}
            "style" | "defaultstyle"
                if !matches!(kind, Kind::Environment) && (lower == "style" || named) =>
            {
                if value.trim().parse::<f64>().ok() != Some(0.0)
                    && !(1..=MAX_CHILD_LIGHT_APPEARANCE).contains(
                        &crate::lighting::styles::appearance(&entity.properties.0, key)?,
                    )
                {
                    return Err(format!(
                        "Static child light requires {key} from 0 to {MAX_CHILD_LIGHT_APPEARANCE}"
                    ));
                }
            }
            "pattern" if !matches!(kind, Kind::Environment) && named => {}
            "spawnflags"
                if !matches!(kind, Kind::Environment)
                    && named
                    && value.parse::<u32>().is_ok_and(|flags| flags <= 1) => {}
            "style" | "defaultstyle" | "spawnflags" => {
                if value.trim().parse::<f64>().ok() != Some(0.0) {
                    return Err(format!("Static child light requires {key} 0"));
                }
            }
            "target" if matches!(kind, Kind::Spot) && !value.is_empty() => {
                if key != "target" {
                    return Err("Static child spotlight requires canonical property target".into());
                }
                names::component(value)?;
            }
            "target" | "name" | "pattern" => {
                if !value.is_empty() {
                    return Err(format!("Static child light requires empty {key}"));
                }
            }
            _ => return Err(format!("Static child light property {key} is unsupported")),
        }
    }
    if entity.properties.get("classname").is_none() {
        return Err("Static child light requires canonical property classname".into());
    }
    check_pose(entity, kind)?;
    if matches!(kind, Kind::Spot)
        && let Some(name) = entity
            .properties
            .get("target")
            .filter(|name| !name.is_empty())
    {
        let target = map_core::light::target(Some(name), targets)
            .map_err(|error| format!("{error}. Check the local info_target named {name}"))?;
        map_core::light::direction(None, None, None, entity.origin().unwrap(), target)?;
    }
    let mut mapped = crate::map::MapEntity {
        id: entity.id,
        classname: entity.classname().unwrap().to_owned(),
        properties: entity
            .properties
            .iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect(),
        brushes: Vec::new(),
        origin: entity.origin(),
    };
    if matches!(kind, Kind::Environment) {
        return crate::lighting::validate_environment_light(&mapped);
    }
    if named {
        light_groups.prepare_entity(&mut mapped)?;
    }
    for lighting in [LightingKind::Ldr, LightingKind::Hdr] {
        let light = crate::lighting::PointLight::from_entity_kind(&mapped, -1, lighting)?;
        if matches!(kind, Kind::Spot) {
            light.with_spotlight(&mapped, targets)?;
        }
    }
    Ok(())
}

fn scalar(entity: &Entity, key: &str, label: &str) -> Result<f64, String> {
    entity
        .properties
        .get(key)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("{label} {key} must be finite"))
}

pub(super) fn check_pose(entity: &Entity, kind: Kind) -> Result<(), String> {
    let label = match kind {
        Kind::Fog => return fog::check_pose(entity),
        Kind::LightingOrigin => return names::check_point(entity),
        Kind::SpotlightTarget => return targets::check_pose(entity),
        Kind::StaticProp => return props::check_pose(entity).map(|_| ()),
        Kind::RuntimeProp => "Child runtime prop",
        Kind::Runtime => "Child runtime entity",
        Kind::PlayerSpawn => "Child player spawn",
        Kind::Sprite => "Child sprite",
        Kind::Point | Kind::Spot | Kind::Environment => "Static child light",
    };
    if entity.properties.get("origin").is_none() {
        return Err(format!("{label} requires canonical property origin"));
    }
    let origin = vector(entity, "origin")?;
    if origin.abs().max_element() > crate::map::MAX_COMPILE_COORD {
        return Err(format!(
            "{label} origin exceeds finite Source compile bounds"
        ));
    }
    if matches!(
        kind,
        Kind::Runtime | Kind::RuntimeProp | Kind::Sprite | Kind::PlayerSpawn
    ) {
        if entity.properties.get("angle").is_some() && entity.properties.get("angles").is_some() {
            return Err(format!("{label} cannot combine angle with angles"));
        }
        map_core::query::checked_point_entity_angles(entity)?;
        return Ok(());
    }
    let angles = vector(entity, "angles")?;
    if entity.properties.get("angle").is_some() && scalar(entity, "angle", label)? != 0.0 {
        return Err(format!("{label} legacy angle must be absent or zero"));
    }
    if matches!(kind, Kind::Spot | Kind::Environment) {
        let pitch = scalar(entity, "pitch", label)?;
        let label = if matches!(kind, Kind::Environment) {
            "environment light"
        } else {
            "spotlight"
        };
        if !(-90.0..=90.0).contains(&pitch) {
            return Err(format!(
                "Static child {label} pitch must be between -90 and 90"
            ));
        }
        if pitch == 0.0 && angles.x != 0.0 {
            return Err(format!(
                "Static child {label} zero pitch requires angles.x 0"
            ));
        }
    }
    Ok(())
}
