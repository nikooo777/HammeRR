use super::*;

pub const STATIC_PROP_FIELDS: &[(&str, &str)] = &[
    ("model", "studio"),
    ("skin", "integer"),
    ("solid", "choices"),
    ("ignorenormals", "choices"),
    ("disableshadows", "choices"),
    ("disablevertexlighting", "choices"),
    ("disableselfshadowing", "choices"),
    ("fademindist", "float"),
    ("fademaxdist", "float"),
    ("fadescale", "float"),
    ("screenspacefade", "choices"),
    ("mindxlevel", "choices"),
    ("maxdxlevel", "choices"),
];

pub fn static_prop_parameter<'a>(
    class: &str,
    key: &str,
    value: &'a str,
) -> Option<(&'a str, &'static str)> {
    if class != "prop_static" {
        return None;
    }
    let name = map_core::light::parameter_name(value)?;
    let (_, kind) = STATIC_PROP_FIELDS.iter().find(|(field, _)| *field == key)?;
    Some((name, kind))
}

pub(super) fn admit(entity: &Entity, template: bool) -> Result<(), String> {
    admit_profile(entity, false, template)
}

pub(super) fn admit_root(entity: &Entity) -> Result<(), String> {
    admit_profile(entity, true, false)
}

fn admit_profile(entity: &Entity, root_name: bool, template: bool) -> Result<(), String> {
    if !entity.solids.is_empty()
        || !entity.extra.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
    {
        return Err("Static child props cannot have brushes, connections or opaque blocks".into());
    }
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
            "classname" | "origin" | "angles" | "model" => {}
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
            "modelscale" => neutral(key, value, 1.0)?,
            "renderamt" => neutral(key, value, 255.0)?,
            "rendercolor" => {
                if source_formats::render_color::rgb(Some(value))
                    .map_err(|error| error.to_string())?
                    != [255; 3]
                {
                    return Err("Static child prop requires white rendercolor".into());
                }
            }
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
    source_formats::render_color::model_appearance(
        entity.properties.get("rendermode"),
        entity.properties.get("renderamt"),
        entity.properties.get("renderfx"),
    )?;
    check_pose(entity)?;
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
        angles: crate::static_props::angles(entity)?,
    })
}
