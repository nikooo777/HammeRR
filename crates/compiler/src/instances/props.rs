use source_formats::entity_resources::{MAX_REFERENCE_BYTES, ModelUse};

use super::*;

pub(super) fn admit(entity: &Entity, template: bool) -> Result<(), String> {
    admit_profile(entity, false, template)
}

pub(super) fn admit_root(entity: &Entity) -> Result<(), String> {
    admit_profile(entity, true, false)
}

fn point_prop(entity: &Entity) -> Result<(), String> {
    if !entity.solids.is_empty()
        || !entity.extra.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
    {
        return Err("Child props cannot have brushes, connections or opaque blocks".into());
    }
    Ok(())
}

fn admit_profile(entity: &Entity, root_name: bool, template: bool) -> Result<(), String> {
    point_prop(entity)?;
    let mut keys = BTreeSet::new();
    let mut has_parameters = false;
    for (key, value) in entity.properties.iter() {
        field(key)?;
        field(value)?;
        let lower = key.to_ascii_lowercase();
        if !keys.insert(lower.clone()) {
            return Err(format!("Static child prop repeats property {key}"));
        }
        if key != lower.as_str() {
            return Err(format!(
                "Static child prop requires canonical property {lower}"
            ));
        }
        if template && static_prop_parameter("prop_static", key, value).is_some() {
            has_parameters = true;
            continue;
        }
        match key {
            "classname" | "origin" | "angles" | "model" | "rendercolor" => {}
            "solid" => {
                if !matches!(value.parse::<i32>(), Ok(0 | 2 | 6)) {
                    return Err("Static child prop solid must be 0, 2 or 6".into());
                }
            }
            "skin" => {
                if !value.parse::<i32>().is_ok_and(|skin| skin >= 0) {
                    return Err("Static child prop skin must be a nonnegative integer".into());
                }
            }
            "ignorenormals"
            | "disableshadows"
            | "disablevertexlighting"
            | "disableselfshadowing" => {
                if !matches!(value.parse::<i32>(), Ok(0 | 1)) {
                    return Err(format!("Static child prop requires {key} 0 or 1"));
                }
            }
            "fademindist" | "fademaxdist" | "fadescale" | "screenspacefade" | "mindxlevel"
            | "maxdxlevel" => {}
            "body" | "spawnflags" | "generatelightmaps" | "rendermode" | "renderfx" => {
                if value.parse::<i32>().ok() != Some(0) {
                    return Err(format!("Static child prop requires {key} 0"));
                }
            }
            "angle" => neutral(key, value, 0.0)?,
            "modelscale" => {
                if !source_formats::model_scale::is_unit_f64(entity)? {
                    return Err("Static child prop requires modelscale 1".into());
                }
            }
            "renderamt" => neutral(key, value, 255.0)?,
            "lightingorigin" if !value.is_empty() => names::component(value)?,
            "targetname" if root_name => {
                if !value.is_empty() {
                    names::component(value)?;
                }
            }
            "targetname" | "target" | "parentname" | "name" | "globalname" | "killtarget"
            | "lightingorigin" => {
                if !value.is_empty() {
                    return Err(format!("Static child prop requires empty {key}"));
                }
            }
            _ => return Err(format!("Static child prop property {key} is unsupported")),
        }
    }
    if entity.properties.get("classname") != Some("prop_static") {
        return Err("Static child prop requires canonical classname prop_static".into());
    }
    if !has_parameters {
        crate::static_props::model_path(entity)?;
        crate::static_props::visibility(entity)?;
    }
    source_formats::render_color::model_tint(entity)?;
    source_formats::render_color::appearance(entity)?;
    check_pose(entity)?;
    Ok(())
}

pub(super) fn admit_runtime(entity: &Entity) -> Result<(), String> {
    point_prop(entity)?;
    let class = entity.classname().ok_or("Missing runtime prop classname")?;
    let mut keys = BTreeSet::new();
    for (key, value) in entity.properties.iter() {
        field(key)?;
        field(value)?;
        let lower = key.to_ascii_lowercase();
        if !keys.insert(lower.clone()) {
            return Err(format!("Child {class} repeats property {key}"));
        }
        if value.contains('$') {
            return Err(format!(
                "Child {class} requires a resolved literal for {key}"
            ));
        }
        match lower.as_str() {
            "classname" | "origin" | "angles" | "angle" | "targetname" => {
                if key != lower {
                    return Err(format!("Child {class} requires canonical property {lower}"));
                }
                if key == "targetname" && !value.is_empty() {
                    names::component(value)?;
                }
            }
            "target" | "parentname" | "parent" | "name" | "globalname" | "killtarget"
            | "lightingorigin" | "damagefilter" | "overridescript" => {
                if !value.is_empty() {
                    return Err(format!("Child {class} requires empty {key}"));
                }
            }
            "puntsound" if ModelUse::prop(class) == Some(ModelUse::Physics) => {
                literal(key, value)?;
                source_formats::gamefs::asset_relative(value).map_err(|e| e.to_string())?;
            }
            _ => runtime_setting(class, key, value)?,
        }
    }
    if keys.contains("angle") && keys.contains("angles") {
        return Err(format!("Child {class} cannot combine angle with angles"));
    }
    crate::static_props::model_path(entity)?;
    crate::static_props::visibility(entity)?;
    source_formats::model_scale::scale(entity)?;
    source_formats::render_color::model_tint(entity)?;
    source_formats::render_color::appearance(entity)?;
    entities::check_pose(entity, entities::Kind::RuntimeProp)
}

fn literal(key: &str, value: &str) -> Result<(), String> {
    if value.len() > MAX_REFERENCE_BYTES || value.chars().any(char::is_control) {
        return Err(format!(
            "Child prop requires {key} within {MAX_REFERENCE_BYTES} bytes without control characters"
        ));
    }
    source_formats::keyvalues::validate_string(value).map_err(|e| e.to_string())
}

fn runtime_setting(class: &str, key: &str, value: &str) -> Result<(), String> {
    let (name, kind) = map_core::instance_parameters::runtime_prop_fields(class)
        .find(|(field, _)| field.eq_ignore_ascii_case(key))
        .ok_or_else(|| format!("Child {class} property {key} is unsupported"))?;
    let integer = || {
        value
            .parse::<i32>()
            .map_err(|_| format!("Child {class} requires an integer for {key}"))
    };
    let (valid, expected) = match (name, kind) {
        ("model" | "DefaultAnim", _) => return literal(key, value),
        (
            "modelscale" | "rendercolor" | "rendermode" | "renderfx" | "renderamt" | "fademindist"
            | "fademaxdist" | "fadescale" | "mindxlevel" | "maxdxlevel",
            _,
        ) => return Ok(()),
        ("solid", _) => (matches!(integer()?, 0 | 2 | 6), "0, 2 or 6"),
        ("PerformanceMode" | "physicsmode", _) => (matches!(integer()?, 0..=3), "from 0 to 3"),
        (_, "choices") => (matches!(integer()?, 0 | 1), "0 or 1"),
        (_, "integer" | "flags") => (integer()? >= 0, "a nonnegative integer"),
        (_, "float") => (
            value
                .parse::<f32>()
                .is_ok_and(|number| number.is_finite() && number >= 0.0),
            "a finite nonnegative number",
        ),
        _ => return Err(format!("Child {class} property {key} is unsupported")),
    };
    if !valid {
        return Err(format!("Child {class} requires {key} {expected}"));
    }
    Ok(())
}

fn neutral(key: &str, value: &str, expected: f64) -> Result<(), String> {
    if value.parse::<f64>().ok() != Some(expected) {
        return Err(format!("Static child prop requires {key} {expected}"));
    }
    Ok(())
}

pub(super) fn check_pose(entity: &Entity) -> Result<StaticPropPose, String> {
    if entity.properties.get("origin").is_none() {
        return Err("Static child prop requires canonical property origin".into());
    }
    let origin = vector(entity, "origin")?;
    if origin.abs().max_element() > crate::map::MAX_COMPILE_COORD {
        return Err("Static child prop origin exceeds finite Source compile bounds".into());
    }
    vector(entity, "angles")?;
    Ok(StaticPropPose {
        origin,
        angles: map_core::query::native_model_angles(entity)?,
    })
}
