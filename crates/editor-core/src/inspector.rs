use std::collections::HashMap;

use map_core::brush::{is_door, is_linear_mover};
use serde::Serialize;
use source_formats::fgd::{Class, Property, vector};
use source_formats::render_color::{self, RenderFx};
use source_formats::vmf::Entity;

pub(crate) use map_core::liquid::LiquidField;

const PROP_LIGHTMAP_KEYS: [&str; 3] = [
    "generatelightmaps",
    "lightmapresolutionx",
    "lightmapresolutiony",
];

pub(crate) fn prop_lightmap_key(classname: &str, key: &str) -> Option<&'static str> {
    if !classname.eq_ignore_ascii_case("prop_static") {
        return None;
    }
    PROP_LIGHTMAP_KEYS
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(key))
}

pub(crate) fn property_default(
    classname: &str,
    key: &str,
    property: Option<&Property>,
) -> Option<String> {
    match prop_lightmap_key(classname, key) {
        Some("generatelightmaps") => Some("0".into()),
        Some(_) => None,
        None => property.and_then(Property::default_value),
    }
}

pub(crate) fn liquid_field(liquid: LiquidField, key: String, value: String, stored: bool) -> Field {
    let mut field = Field {
        key,
        value,
        stored,
        ..Default::default()
    };
    match liquid {
        LiquidField::Current => {
            field.label = "Liquid current".into();
            field.kind = "vector".into();
            field.description = format!(
                "Pushes floating physics objects in water and slime along the world X, Y and Z axes. The maximum speed is {} units per second. It does not move players. Needs CS:S engine physics and a world pool with a visible flat top.",
                compiler::MAX_WATER_CURRENT_SPEED
            );
        }
        LiquidField::Damping => {
            field.label = "Liquid pressure damping".into();
            field.kind = "float".into();
            field.description = format!(
                "How strongly liquids slow down floating physics objects, from 0 to {}. The default is {}. Needs CS:S engine physics and a world pool with a visible flat top.",
                compiler::MAX_WATER_DAMPING,
                compiler::DEFAULT_WATER_DAMPING
            );
            field.range = Some([0.0, compiler::MAX_WATER_DAMPING]);
        }
    }
    match liquid.validate(Some(&field.value)) {
        Err(error) => field
            .description
            .push_str(&format!(" Invalid value: {error}")),
        Ok(()) if liquid == LiquidField::Current => {
            field.control = Control::Vector;
            field.components = field
                .value
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect();
            field.component_labels = ["X", "Y", "Z"].map(str::to_owned).into();
        }
        Ok(()) => field.control = Control::Number,
    }
    field
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    #[default]
    Text,
    Number,
    Slider,
    Choices,
    Flags,
    Boolean,
    Vector,
    Color,
    Material,
    Model,
    Sound,
    Particle,
}

#[derive(Debug, Serialize)]
pub struct Inspector {
    pub helpers: Option<crate::session::fgd_helpers::Report>,
    pub title: String,
    pub classname: String,
    pub description: String,
    pub properties: Vec<Field>,
}

#[derive(Debug, Default, Serialize)]
pub struct Field {
    pub key: String,
    pub value: String,
    pub label: String,
    pub description: String,
    pub kind: String,
    pub control: Control,
    pub advanced: bool,
    pub read_only: bool,
    #[serde(skip)]
    pub(crate) stored: bool,
    pub choices: Vec<Choice>,
    pub flags: Vec<Flag>,
    pub components: Vec<String>,
    pub component_labels: Vec<String>,
    pub color: Option<[u8; 3]>,
    pub intensity: Option<f64>,
    pub range: Option<[f64; 2]>,
}

#[derive(Debug, Serialize)]
pub struct Choice {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Serialize)]
pub struct Flag {
    pub label: String,
    pub value: String,
    pub checked: bool,
}

pub fn title(classname: &str) -> String {
    match classname.to_ascii_lowercase().as_str() {
        "light" => "Point light".into(),
        "light_spot" => "Spotlight".into(),
        "light_environment" => "Sunlight".into(),
        "light_dynamic" => "Dynamic light".into(),
        "ambient_generic" => "Ambient sound".into(),
        "info_particle_system" => "Particle system".into(),
        "info_player_terrorist" => "Terrorist spawn".into(),
        "info_player_counterterrorist" => "Counter-terrorist spawn".into(),
        "func_detail" => "Detail brushes".into(),
        other => words(other),
    }
}

fn words(value: &str) -> String {
    let mut text = value.trim_start_matches('_').replace('_', " ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

pub(crate) fn label(key: &str, property: Option<&Property>) -> String {
    match key.to_ascii_lowercase().as_str() {
        "classname" => "Entity class".into(),
        "targetname" => "Name".into(),
        "origin" => "Position".into(),
        "angles" => "Rotation".into(),
        "generatelightmaps" => "Bake lightmap".into(),
        "lightmapresolutionx" => "Lightmap width".into(),
        "lightmapresolutiony" => "Lightmap height".into(),
        "_light" => "Light color".into(),
        "_ambient" => "Ambient color".into(),
        "_cone" => "Outer cone angle".into(),
        "_inner_cone" => "Inner cone angle".into(),
        "_detail_lighting_tint" => "Baked lighting tint · linear RGB".into(),
        "_generated_detail_lighting_tint" => "Generated detail lighting tint · linear RGB".into(),
        "style" => "Light pattern".into(),
        "spawnflags" => "Options".into(),
        "teamnum" => "Team".into(),
        _ => property
            .filter(|property| !property.label.is_empty())
            .map_or_else(|| words(key), |property| property.label.clone()),
    }
}

fn dynamic_model(entity: &Entity, class: Option<&Class>) -> bool {
    entity.solids.is_empty()
        && entity
            .properties
            .get("model")
            .is_some_and(|path| render::models::model_path(path).is_ok())
        && !crate::sprite_resource::is_source(class)
        && !entity
            .classname()
            .is_some_and(|name| name.eq_ignore_ascii_case("prop_static"))
}

const MOTION_FIELDS: &[&str] = &[
    "speed",
    "maxspeed",
    "movedir",
    "wait",
    "lip",
    "spawnpos",
    "distance",
    "movedistance",
    "startposition",
    "sounds",
    "noise1",
    "noise2",
];

const SHORT_LIST: usize = 8;

fn show_short_list(fields: &mut [Field], class: Option<&Class>) {
    let Some(class) = class else {
        return;
    };
    let hidden = |field: &Field| {
        field.advanced
            && !field.read_only
            && !matches!(field.kind.as_str(), "sidelist" | "side")
            && class.property(&field.key).is_some()
    };
    if fields.iter().filter(|field| hidden(field)).count() > SHORT_LIST {
        return;
    }
    for field in fields.iter_mut().filter(|field| hidden(field)) {
        field.advanced = false;
    }
}

fn motion_field(classname: &str, key: &str) -> bool {
    match key {
        "forceclosed" | "ignoredebris" => return is_door(classname),
        "dmg" => return is_door(classname) || classname.eq_ignore_ascii_case("func_rotating"),
        "blockdamage" => return is_linear_mover(classname),
        _ if !MOTION_FIELDS.contains(&key) => return false,
        _ => {}
    }
    is_door(classname)
        || is_linear_mover(classname)
        || [
            "func_button",
            "func_rot_button",
            "momentary_rot_button",
            "func_rotating",
        ]
        .iter()
        .any(|class| class.eq_ignore_ascii_case(classname))
}

fn preview_choices<V: ToString, L: Into<String>>(
    field: &mut Field,
    property: Option<&Property>,
    options: impl IntoIterator<Item = (V, L)>,
) {
    field.kind = "choices".into();
    field.control = Control::Choices;
    field.advanced = false;
    let stored = std::mem::take(&mut field.choices);
    field.choices = options
        .into_iter()
        .map(|(value, label)| Choice {
            value: value.to_string(),
            label: label.into(),
        })
        .collect();
    if let Some(property) = property {
        field.choices.retain(|choice| {
            choice.value == field.value || property.validate(&choice.value).is_ok()
        });
    }
    for mut choice in stored {
        if !field
            .choices
            .iter()
            .any(|option| option.value == choice.value)
        {
            choice.label.push_str(" (no preview)");
            field.choices.push(choice);
        }
    }
    if !field
        .choices
        .iter()
        .any(|choice| choice.value == field.value)
    {
        field.choices.insert(
            0,
            Choice {
                value: field.value.clone(),
                label: if !field.stored && field.value.is_empty() {
                    "Choose…".into()
                } else {
                    format!("{} (stored)", field.value)
                },
            },
        );
    }
}

pub(crate) fn unique_property<'a>(
    entity: &'a Entity,
    key: &str,
) -> Result<Option<&'a str>, String> {
    entity.properties.unique(key).map_err(|_| {
        format!(
            "entity:{} has duplicate {key} keys. Resolve them before editing.",
            entity.id
        )
    })
}

fn field(
    entity: &Entity,
    class: Option<&Class>,
    key: String,
    stored_value: Option<&str>,
    duplicate: bool,
) -> Field {
    let classname = entity.classname().unwrap_or_default();
    let prop_lightmap = prop_lightmap_key(classname, &key);
    let material_emission = compiler::is_material_emission_key(&key)
        && entity
            .classname()
            .is_some_and(|class| class.eq_ignore_ascii_case("worldspawn"));
    let native_emission = compiler::is_material_emission_native_direct_key(&key)
        && entity
            .classname()
            .is_some_and(|class| class.eq_ignore_ascii_case("worldspawn"));
    let exact_emission = compiler::is_material_emission_exact_visibility_key(&key)
        && entity
            .classname()
            .is_some_and(|class| class.eq_ignore_ascii_case("worldspawn"));
    let emission_policy = native_emission || exact_emission;
    let property = if material_emission || emission_policy {
        None
    } else {
        class.and_then(|class| class.property(&key))
    };
    let lower = key.to_ascii_lowercase();
    let dynamic_model = dynamic_model(entity, class);
    let detail_tint = lower == "_detail_lighting_tint"
        && entity.classname().is_some_and(|class| {
            ["prop_detail", "detail_prop", "prop_detail_sprite"]
                .iter()
                .any(|name| class.eq_ignore_ascii_case(name))
        });
    let generated_detail_tint = lower == compiler::GENERATED_DETAIL_LIGHTING_TINT_KEY
        && entity
            .classname()
            .is_some_and(|class| class.eq_ignore_ascii_case("worldspawn"));
    if !duplicate
        && entity
            .classname()
            .is_some_and(|class| class.eq_ignore_ascii_case("worldspawn"))
        && let Some(liquid) = LiquidField::from_key(&key)
    {
        let value = stored_value.map_or_else(|| liquid.default_value(), str::to_owned);
        let mut field = liquid_field(liquid, key, value, stored_value.is_some());
        field.read_only = property.is_some_and(|property| property.read_only);
        return field;
    }
    let kind = if let Some(key) = prop_lightmap {
        if key == "generatelightmaps" {
            "choices"
        } else {
            "integer"
        }
    } else if emission_policy {
        "boolean"
    } else if detail_tint || generated_detail_tint {
        "string"
    } else if let Some(property) = property {
        property.kind.as_str()
    } else {
        match lower.as_str() {
            "origin" => "origin",
            "angles" => "vector",
            "_light" | "_ambient" => "color255",
            _ => "string",
        }
    };
    let value = stored_value
        .map(str::to_owned)
        .or_else(|| match lower.as_str() {
            "renderfx" | "rendermode" if dynamic_model => Some("0".into()),
            "renderamt" if dynamic_model => Some("255".into()),
            _ => None,
        })
        .or_else(|| emission_policy.then(|| "0".into()))
        .or_else(|| property_default(classname, &key, property))
        .unwrap_or_default();
    let mut result = Field {
        label: label(&key, property),
        description: property.map_or("", |property| &property.description).into(),
        kind: kind.into(),
        control: Control::Text,
        advanced: !matches!(
            lower.as_str(),
            "targetname"
                | "origin"
                | "angles"
                | "_light"
                | "_ambient"
                | "_cone"
                | "_inner_cone"
                | "pitch"
                | "style"
                | "spawnflags"
                | "material"
                | "model"
                | "skin"
                | "teamnum"
        ) && !motion_field(classname, &lower),
        read_only: property.is_some_and(|property| property.read_only),
        stored: stored_value.is_some(),
        choices: Vec::new(),
        flags: Vec::new(),
        components: Vec::new(),
        component_labels: Vec::new(),
        color: None,
        intensity: None,
        range: None,
        key,
        value,
    };
    if duplicate {
        result.read_only = true;
        result.description =
            "Multiple stored properties share this key when ignoring ASCII case. Resolve the duplicates before editing.".into();
        return result;
    }
    if matches!(lower.as_str(), "material" | "sides")
        && map_core::overlay::water::is_transition(entity)
        && map_core::overlay::water::has_transition_data(entity)
    {
        if let Ok(projections) = map_core::overlay::water::parse(entity) {
            result.value = if lower == "material" {
                projections
                    .iter()
                    .map(|projection| projection.options.material.as_str())
                    .collect::<Vec<_>>()
                    .join(" · ")
            } else {
                projections
                    .iter()
                    .flat_map(|projection| &projection.sides)
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            };
        }
        result.read_only = true;
        result.description =
            "Stored in the water transition projection. Use Edit overlays… to refit or move it."
                .into();
    }
    if let Some(key) = prop_lightmap {
        result.advanced = false;
        result.description = if key == "generatelightmaps" {
            "Set both dimensions and enable Bake static-prop vertex lighting. For different LDR and HDR images, enable Pack static prop assets."
        } else {
            "Size in texels. Choose a power of two from 4 through 512 for each dimension."
        }.into();
    }
    if compiler::instances::entity_parameter(classname, &result.key, &result.value).is_some()
        || property.is_some()
            && crate::session::Session::template_field(classname, &result.key, &result.value, kind)
    {
        if !result.description.is_empty() {
            result.description.push(' ');
        }
        result.description.push_str("Bind each $identifier with replace01–replace10 on the containing reference. Compile the parent map.");
        if matches!(kind, "choices" | "flags" | "integer" | "float") {
            return result;
        }
    }
    if let Some(key) = prop_lightmap {
        if key == "generatelightmaps" {
            preview_choices(&mut result, property, [(0, "Off"), (1, "On")]);
        } else {
            preview_choices(
                &mut result,
                property,
                source_formats::ppl::SIDES.map(|size| (size, size.to_string())),
            );
            result.kind = kind.into();
        }
        return result;
    }
    if detail_tint {
        result.description = "Tints the baked light on this detail prop. White keeps the full light; 128 is about half. Enter red, green and blue from 0 to 255.".into();
    }
    if generated_detail_tint {
        result.description = "Tints the baked light on all generated grass and detail models. White keeps the full light; 128 is about half. Placed detail entities keep their own tint.".into();
    }
    if material_emission {
        result.label = "Emission file".into();
        result.description = "File that lists the materials that emit light, for example scripts/room.rad. Leave it blank to turn emission off. Turn off Native direct emission and Exact emission visibility before you clear it.".into();
        result.advanced = false;
        if let Err(error) = compiler::validate_material_emission_file(&result.value) {
            result
                .description
                .push_str(&format!(" Stored emission file is invalid: {error}"));
        }
        if let Err(error) = compiler::material_emission_file_field(&entity.properties) {
            result.description.push_str(&format!(" {error}"));
        }
    }
    if native_emission {
        result.label = "Native direct emission".into();
        result.description = "Emitting surfaces also light players and other moving models. This is approximate and uses the limited light slots of the game. Needs an Emission file.".into();
        result.advanced = false;
        if let Err(error) = compiler::validate_material_emission_native_direct(&result.value) {
            result.description.push_str(&format!(
                " Stored native emission policy is invalid: {error}"
            ));
        }
        if let Err(error) = compiler::material_emission_native_direct(&entity.properties) {
            result.description.push_str(&format!(" {error}"));
        }
    }
    if exact_emission {
        result.label = "Exact emission visibility".into();
        result.description = "Traces exact shadows from emitting surfaces instead of sampling them. Slower, and unsupported geometry stops the build. Needs an Emission file; masked shadows also need Brush texture shadows. See Material emission in the manual for the limits.".into();
        result.advanced = false;
        if let Err(error) = compiler::validate_material_emission_exact_visibility(&result.value) {
            result.description.push_str(&format!(
                " Stored exact emission visibility policy is invalid: {error}"
            ));
        }
        if let Err(error) = compiler::material_emission_exact_visibility(&entity.properties) {
            result.description.push_str(&format!(" {error}"));
        }
    }
    match kind {
        "choices" => {
            result.control = Control::Choices;
            result.choices = property
                .into_iter()
                .flat_map(|property| &property.choices)
                .map(|choice| Choice {
                    label: choice.label.clone(),
                    value: choice.value.clone(),
                })
                .collect();
            for (value, source) in property
                .and_then(|p| p.default.as_deref())
                .map(|default| (default, "FGD default"))
                .into_iter()
                .chain([(result.value.as_str(), "stored value")])
            {
                if result.choices.iter().any(|choice| choice.value == value) {
                    continue;
                }
                result.choices.insert(
                    0,
                    Choice {
                        label: format!("{value} ({source})"),
                        value: value.to_owned(),
                    },
                );
            }
        }
        "flags" => {
            result.control = Control::Flags;
            let mask = result.value.parse::<u64>().unwrap_or_default();
            result.flags = property
                .into_iter()
                .flat_map(|property| &property.choices)
                .map(|choice| {
                    let bit = choice.value.parse::<u64>().unwrap_or_default();
                    Flag {
                        label: choice.label.clone(),
                        value: choice.value.clone(),
                        checked: bit != 0 && mask & bit == bit,
                    }
                })
                .collect();
        }
        "boolean" | "bool" if matches!(result.value.as_str(), "0" | "1") => {
            result.control = Control::Boolean
        }
        "origin" | "vector" | "angle" if kind != "angle" || vector(&result.value, 3).is_some() => {
            if vector(&result.value, 3).is_some() {
                result.control = Control::Vector;
                result.components = result.value.split_whitespace().map(str::to_owned).collect();
                result.component_labels = if kind == "angle" || lower == "angles" {
                    ["Pitch", "Yaw", "Roll"]
                } else {
                    ["X", "Y", "Z"]
                }
                .map(str::to_owned)
                .into();
            }
        }
        "color255" | "color1" => {
            let values = vector(&result.value, 3).or_else(|| vector(&result.value, 4));
            if let Some(values) = values.filter(|values| {
                let max = if kind == "color1" { 1.0 } else { 255.0 };
                values[..3].iter().all(|value| (0.0..=max).contains(value))
                    && (kind != "color255" || values[..3].iter().all(|value| value.fract() == 0.0))
                    && (kind != "color1" || values.len() == 3)
                    && values.get(3).is_none_or(|value| *value >= 0.0)
            }) {
                let scale = if kind == "color1" { 255.0 } else { 1.0 };
                result.color = Some(std::array::from_fn(|i| {
                    (values[i] * scale).round().clamp(0.0, 255.0) as u8
                }));
                result.intensity = values.get(3).copied();
                result.control = Control::Color;
            }
        }
        "integer" | "float" | "angle" => {
            if let Ok(value) = result.value.parse::<f64>()
                && value.is_finite()
            {
                result.control = Control::Number;
                let range: Option<[f64; 2]> = match lower.as_str() {
                    "_cone" | "_inner_cone" => Some([0.0, 180.0]),
                    "pitch"
                        if entity
                            .classname()
                            .is_some_and(|name| name.starts_with("light")) =>
                    {
                        Some([-90.0, 90.0])
                    }
                    _ => None,
                };
                if let Some([min, max]) = range {
                    result.control = Control::Slider;
                    result.range = Some([min.min(value), max.max(value)]);
                }
            }
        }
        "material" | "decal" | "sprite" => {
            result.control = Control::Material;
            result.advanced = false;
            if kind == "decal" && result.label == result.key {
                result.label = "Decal material".into();
            }
        }
        "sound" => {
            result.control = Control::Sound;
            result.advanced = false;
        }
        _ if lower == "effect_name"
            && entity
                .classname()
                .is_some_and(|name| name.eq_ignore_ascii_case("info_particle_system")) =>
        {
            result.control = Control::Particle;
            result.advanced = false;
        }
        _ if lower == "model" => result.control = Control::Model,
        _ if lower == "material" => result.control = Control::Material,
        _ => {}
    }
    if lower == "teamnum"
        && let Some(unset) = result.choices.iter_mut().find(|choice| choice.value == "0")
    {
        unset.label = "None".into();
    }
    if lower == "rendercolor" && kind == "color255" {
        result.intensity = None;
        if dynamic_model {
            result.label = "Tint".into();
            result.description="Multiply model textures by this color. White keeps the original colors. Model opacity uses Render mode and Opacity; an authored fourth color component is preserved independently.".into();
            result.advanced = false;
        }
    }
    if dynamic_model && lower == "rendermode" {
        result.label = "Render mode".into();
        result.description = "Textured models use the material shader. The mode controls visibility and opacity. Additive modes do not change the model material.".into();
        preview_choices(
            &mut result,
            property,
            render_color::MODEL_MODES.map(|(id, _, label)| (id, label)),
        );
    }
    if (dynamic_model || crate::sprite_resource::is_source(class)) && lower == "renderfx" {
        let dynamic_prop = dynamic_model && render_color::is_dynamic_prop(entity);
        result.label = "Render FX".into();
        result.description = "Use Material time and FX index for pulses, strobes and flicker. Use Fade updates for fades.".into();
        if dynamic_prop {
            result.description.push_str(" Sample Distort, Hologram and Explode under Overlays. In CS:S, FX 18–22 and 26 keep the model's usual opacity. FX 23 requests a runtime ragdoll.");
        } else if !dynamic_model {
            result
                .description
                .push_str(" Sprite FX control visibility. Hologram also uses camera depth.");
        }
        preview_choices(
            &mut result,
            property,
            RenderFx::choices(dynamic_prop, !dynamic_model).map(|(fx, label)| (fx as u8, label)),
        );
        if dynamic_prop {
            for choice in &mut result.choices {
                if choice.value.parse::<u8>() == Ok(render_color::RAGDOLL_FX) {
                    choice.label = "Ragdoll · runtime only".into();
                }
            }
        }
    }
    if dynamic_model && lower == "renderamt" {
        result.label = "Opacity".into();
        result.description = "Base opacity for translucent modes and timed FX. Normal ignores it without timed FX and with Explode. Distort and Hologram use FX jitter instead.".into();
        result.advanced = false;
        if result.value.parse::<u8>().is_ok() {
            result.kind = "integer".into();
            result.control = Control::Slider;
            result.range = Some([0.0, 255.0]);
        }
    }
    if dynamic_model && render::models::scale_editable(entity) && lower == "modelscale" {
        result.label = "Model scale".into();
        result.description = "Positive uniform scale about the entity origin, at native float precision. The editor supports 1/64 through 64 with transformed mesh bounds within ±65536; these are editor numeric limits. Missing means 1. Mesh, picking, bounds and attachments share this scale. No animation, physics/collision or native game appearance parity is implied.".into();
        result.advanced = false;
        result.range = Some([
            f64::from(render::models::MIN_MODEL_SCALE),
            f64::from(render::models::MAX_MODEL_SCALE),
        ]);
        if entity.properties.get("modelscale").is_none() {
            result.value = "1".into();
        }
        if render::models::scale(entity).is_ok() {
            result.kind = "float".into();
            result.control = Control::Number;
        } else {
            result.control = Control::Text;
        }
    }
    result
}

pub fn inspect(entity: &Entity, class: Option<&Class>) -> Inspector {
    let mut counts = HashMap::new();
    let mut names: Vec<(String, Option<&str>)> = entity
        .properties
        .iter()
        .map(|(key, value)| {
            *counts.entry(key.to_ascii_lowercase()).or_insert(0usize) += 1;
            (key.into(), Some(value))
        })
        .collect();
    if let Some(class) = class {
        for property in &class.properties {
            if entity
                .classname()
                .is_some_and(|class| class.eq_ignore_ascii_case("worldspawn"))
                && (compiler::is_material_emission_key(&property.name)
                    || compiler::is_material_emission_native_direct_key(&property.name)
                    || compiler::is_material_emission_exact_visibility_key(&property.name))
            {
                continue;
            }
            if !names
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(&property.name))
            {
                names.push((property.name.clone(), None));
            }
        }
    }
    if entity
        .classname()
        .is_some_and(|name| name.eq_ignore_ascii_case("prop_static"))
    {
        for key in PROP_LIGHTMAP_KEYS {
            if !names.iter().any(|(name, _)| name.eq_ignore_ascii_case(key)) {
                names.push((key.into(), None));
            }
        }
    }
    if dynamic_model(entity, class) {
        for key in ["rendermode", "renderamt", "renderfx"]
            .into_iter()
            .chain(render::models::scale_editable(entity).then_some("modelscale"))
        {
            if !names.iter().any(|(name, _)| name.eq_ignore_ascii_case(key)) {
                names.push((key.into(), None));
            }
        }
    }
    if entity
        .classname()
        .is_some_and(|class| class.eq_ignore_ascii_case("worldspawn"))
    {
        if !names
            .iter()
            .any(|(name, _)| name == compiler::MATERIAL_EMISSION_FILE_KEY)
        {
            names.push((compiler::MATERIAL_EMISSION_FILE_KEY.into(), None));
        }
        if !names
            .iter()
            .any(|(name, _)| name == compiler::MATERIAL_EMISSION_NATIVE_DIRECT_KEY)
        {
            names.push((compiler::MATERIAL_EMISSION_NATIVE_DIRECT_KEY.into(), None));
        }
        if !names
            .iter()
            .any(|(name, _)| name == compiler::MATERIAL_EMISSION_EXACT_VISIBILITY_KEY)
        {
            names.push((
                compiler::MATERIAL_EMISSION_EXACT_VISIBILITY_KEY.into(),
                None,
            ));
        }
        for key in LiquidField::ALL.map(LiquidField::key) {
            if !names.iter().any(|(name, _)| name.eq_ignore_ascii_case(key)) {
                names.push((key.into(), None));
            }
        }
    }
    let mut properties: Vec<Field> = names
        .into_iter()
        .filter(|(key, _)| !map_core::editor_metadata::is_storage_key(key))
        .map(|(key, value)| {
            let duplicate = counts
                .get(&key.to_ascii_lowercase())
                .is_some_and(|&n| n > 1);
            field(entity, class, key, value, duplicate)
        })
        .collect();
    show_short_list(&mut properties, class);
    properties.sort_by_key(|field| {
        let priority = match field.key.to_ascii_lowercase().as_str() {
            "targetname" => 0,
            "_light" => 1,
            "_ambient" => 2,
            "origin" => 3,
            "angles" => 4,
            compiler::MATERIAL_EMISSION_FILE_KEY => 5,
            compiler::MATERIAL_EMISSION_NATIVE_DIRECT_KEY => 6,
            compiler::MATERIAL_EMISSION_EXACT_VISIBILITY_KEY => 7,
            "generatelightmaps" => 9,
            "lightmapresolutionx" => 10,
            "lightmapresolutiony" => 11,
            _ => 8,
        };
        (field.advanced, priority)
    });
    let classname = entity.classname().unwrap_or("entity");
    Inspector {
        helpers: None,
        title: title(classname),
        classname: classname.into(),
        description: class.map_or("", |class| &class.description).into(),
        properties,
    }
}
