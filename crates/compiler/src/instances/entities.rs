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
        _ => None,
    }
}

pub(super) fn admit_with_targets(
    entity: &Entity,
    kind: Kind,
    targets: &map_core::light::Targets<'_>,
) -> Result<(), String> {
    admit(entity, kind, false, targets)
}

pub(super) fn admit_template_with_targets(
    entity: &Entity,
    kind: Kind,
    targets: &map_core::light::Targets<'_>,
) -> Result<(), String> {
    admit(entity, kind, true, targets)
}

fn admit(
    entity: &Entity,
    kind: Kind,
    template: bool,
    targets: &map_core::light::Targets<'_>,
) -> Result<(), String> {
    match kind {
        Kind::Fog => return fog::admit(entity),
        Kind::Sprite => return sprites::admit(entity),
        Kind::PlayerSpawn => return spawns::admit(entity),
        Kind::LightingOrigin => return names::admit(entity),
        Kind::SpotlightTarget => return super::targets::admit(entity),
        Kind::StaticProp => return props::admit(entity, template),
        Kind::RuntimeProp => return props::admit_runtime(entity),
        Kind::Point | Kind::Spot | Kind::Environment => {}
    }
    if !entity.solids.is_empty()
        || !entity.extra.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
    {
        return Err("Static child lights cannot have brushes, connections or opaque blocks".into());
    }
    let mut keys = BTreeSet::new();
    let mut validate_appearance = false;
    for (key, value) in entity.properties.iter() {
        field(key)?;
        field(value)?;
        let lower = key.to_ascii_lowercase();
        if !keys.insert(lower.clone()) {
            return Err(format!("Static child light repeats property {key}"));
        }
        match lower.as_str() {
            "classname" | "origin" | "angles" | "angle" => {
                if key != lower.as_str() {
                    return Err(format!(
                        "Static child light requires canonical property {lower}"
                    ));
                }
            }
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
            "style" if matches!(kind, Kind::Point | Kind::Spot) => {
                validate_appearance = value.trim().parse::<f64>().ok() != Some(0.0);
            }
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
            "targetname" | "target" | "parentname" | "name" | "globalname" | "killtarget"
            | "lightingorigin" | "pattern" => {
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
    check_pose_parameters(entity, kind, template)?;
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
    let mapped = crate::map::MapEntity {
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
        return if template && bindings::has_parameters(entity) {
            crate::lighting::validate_environment_light_template(&mapped)
        } else {
            crate::lighting::validate_environment_light(&mapped)
        };
    }
    if validate_appearance {
        let appearance = crate::lighting::styles::appearance(&mapped, "style")?;
        if !(1..=MAX_CHILD_LIGHT_APPEARANCE).contains(&appearance) {
            return Err(format!(
                "Static child light requires style from 0 to {MAX_CHILD_LIGHT_APPEARANCE}"
            ));
        }
    }
    if template && bindings::has_parameters(entity) {
        return crate::lighting::validate_point_light_template(
            &mapped,
            matches!(kind, Kind::Spot),
            targets,
        );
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
    check_pose_parameters(entity, kind, false)
}

fn check_pose_parameters(entity: &Entity, kind: Kind, template: bool) -> Result<(), String> {
    let label = match kind {
        Kind::Fog => return fog::check_pose(entity),
        Kind::LightingOrigin => return names::check_point(entity),
        Kind::SpotlightTarget => return targets::check_pose(entity),
        Kind::StaticProp => return props::check_pose(entity).map(|_| ()),
        Kind::RuntimeProp => "Child runtime prop",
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
    let angles = vector(entity, "angles")?;
    if entity.properties.get("angle").is_some() && scalar(entity, "angle", label)? != 0.0 {
        return Err(format!("{label} legacy angle must be absent or zero"));
    }
    if matches!(kind, Kind::Spot | Kind::Environment) {
        if template
            && matches!(kind, Kind::Spot)
            && entity.properties.get("pitch").is_some_and(|value| {
                map_core::light::value_parameter("light_spot", "pitch", value).is_some()
            })
        {
            return Ok(());
        }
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
