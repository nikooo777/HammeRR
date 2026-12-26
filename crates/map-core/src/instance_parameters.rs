use source_formats::entity_resources::ModelUse;

pub const RUNTIME_BRUSH_CLASSES: &[&str] = &[
    "color_correction_volume",
    "env_bubbles",
    "env_embers",
    "func_bomb_target",
    "func_breakable",
    "func_breakable_surf",
    "func_brush",
    "func_button",
    "func_buyzone",
    "func_clip_vphysics",
    "func_conveyor",
    "func_door",
    "func_door_rotating",
    "func_dustcloud",
    "func_dustmotes",
    "func_escapezone",
    "func_guntarget",
    "func_hostage_rescue",
    "func_illusionary",
    "func_lod",
    "func_movelinear",
    "func_physbox",
    "func_physbox_multiplayer",
    "func_plat",
    "func_platrot",
    "func_precipitation",
    "func_reflective_glass",
    "func_rot_button",
    "func_rotating",
    "func_smokevolume",
    "func_tanktrain",
    "func_trackautochange",
    "func_trackchange",
    "func_tracktrain",
    "func_train",
    "func_traincontrols",
    "func_vip_safetyzone",
    "func_wall",
    "func_wall_toggle",
    "game_zone_player",
    "momentary_door",
    "momentary_rot_button",
    "trigger_autosave",
    "trigger_changelevel",
    "trigger_gravity",
    "trigger_hurt",
    "trigger_impact",
    "trigger_look",
    "trigger_multiple",
    "trigger_once",
    "trigger_playermovement",
    "trigger_proximity",
    "trigger_push",
    "trigger_remove",
    "trigger_serverragdoll",
    "trigger_soundscape",
    "trigger_teleport",
    "trigger_transition",
    "trigger_wind",
];

pub fn runtime_brush_class(class: &str) -> Option<&'static str> {
    RUNTIME_BRUSH_CLASSES
        .iter()
        .copied()
        .find(|known| class.eq_ignore_ascii_case(known))
}

const MAX_PARAMETER_NAME_BYTES: usize = 64;

pub fn binding_name(token: &str) -> Option<&str> {
    let name = token.strip_prefix('$')?;
    let first = *name.as_bytes().first()?;
    (name.len() <= MAX_PARAMETER_NAME_BYTES
        && (first.is_ascii_alphabetic() || first == b'_')
        && name.bytes().all(identifier_byte))
    .then_some(name)
}

fn identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

pub fn parameter_tokens(value: &str) -> impl Iterator<Item = (usize, &str)> {
    value.match_indices('$').filter_map(|(offset, _)| {
        if value[..offset].ends_with('$') {
            return None;
        }
        let suffix = &value[offset + 1..];
        let len = suffix
            .bytes()
            .take_while(|&byte| identifier_byte(byte))
            .count();
        let token = &value[offset..offset + 1 + len];
        Some((offset, binding_name(token)?))
    })
}

pub const REPLACEMENT_KEYS: [&str; 10] = [
    "replace01",
    "replace02",
    "replace03",
    "replace04",
    "replace05",
    "replace06",
    "replace07",
    "replace08",
    "replace09",
    "replace10",
];

pub const ENTITY_BINDING_FIELDS: &[(&str, &str, &str)] = &[
    ("env_fog_controller", "fogcolor", "color255"),
    ("env_fog_controller", "fogcolor2", "color255"),
    ("env_fog_controller", "fogdir", "string"),
    ("env_fog_controller", "fogstart", "string"),
    ("env_fog_controller", "fogend", "string"),
    ("env_fog_controller", "fogmaxdensity", "float"),
    ("env_fog_controller", "fogenable", "choices"),
    ("env_fog_controller", "fogblend", "choices"),
    ("env_fog_controller", "fogradial", "choices"),
    ("env_fog_controller", "farz", "string"),
    ("env_fog_controller", "HDRColorScale", "float"),
    ("env_fog_controller", "ZoomFogScale", "float"),
    ("env_fog_controller", "foglerptime", "float"),
    ("env_fog_controller", "use_angles", "choices"),
    ("env_cubemap", "cubemapsize", "choices"),
    ("env_sprite", "targetname", "target_source"),
    ("env_sprite", "model", "sprite"),
    ("env_sprite", "framerate", "string"),
    ("env_sprite", "scale", "string"),
    ("env_sprite", "spawnflags", "flags"),
    ("env_sprite", "GlowProxySize", "float"),
    ("env_sprite", "HDRColorScale", "float"),
    ("env_sprite", "rendermode", "choices"),
    ("env_sprite", "renderfx", "choices"),
    ("env_sprite", "renderamt", "integer"),
    ("env_sprite", "rendercolor", "color255"),
    ("info_overlay", "material", "material"),
    ("info_overlay", "RenderOrder", "integer"),
    ("info_overlay", "StartU", "float"),
    ("info_overlay", "EndU", "float"),
    ("info_overlay", "StartV", "float"),
    ("info_overlay", "EndV", "float"),
    ("info_overlay", "fademindist", "float"),
    ("info_overlay", "fademaxdist", "float"),
    ("light", "style", "choices"),
    ("light_spot", "style", "choices"),
    ("light_spot", "target", "target_destination"),
    ("func_brush", "vrad_brush_cast_shadows", "choices"),
    ("func_brush", "spawnflags", "flags"),
    ("func_instance", "targetname", "target_source"),
    ("func_instance", "name", "string"),
    ("func_instance", "file", "instance_file"),
    ("func_instance", "origin", "origin"),
    ("func_instance", "angles", "angle"),
    ("func_instance", "fixup_style", "choices"),
    ("info_lighting", "targetname", "target_source"),
    ("info_target", "targetname", "target_source"),
];

pub const STATIC_PROP_FIELDS: &[(&str, &str)] = &[
    ("model", "studio"),
    ("skin", "integer"),
    ("solid", "choices"),
    ("lightingorigin", "target_destination"),
    ("ignorenormals", "choices"),
    ("disableshadows", "choices"),
    ("disablevertexlighting", "choices"),
    ("disableselfshadowing", "choices"),
    ("generatelightmaps", "choices"),
    ("lightmapresolutionx", "integer"),
    ("lightmapresolutiony", "integer"),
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
    Some((
        crate::light::parameter_name(value)?,
        static_prop_field(key)?,
    ))
}

fn static_prop_field(key: &str) -> Option<&'static str> {
    STATIC_PROP_FIELDS
        .iter()
        .find_map(|&(field, kind)| (field == key).then_some(kind))
}

pub fn runtime_prop_fields(class: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    const COMMON: &[(&str, &str)] = &[
        ("targetname", "target_source"),
        ("model", "studio"),
        ("skin", "integer"),
        ("body", "integer"),
        ("modelscale", "float"),
        ("spawnflags", "flags"),
        ("renderamt", "integer"),
        ("rendercolor", "color255"),
        ("rendermode", "choices"),
        ("renderfx", "choices"),
        ("disableshadows", "choices"),
        ("disablereceiveshadows", "choices"),
        ("mindxlevel", "choices"),
        ("maxdxlevel", "choices"),
        ("PerformanceMode", "choices"),
        ("fademindist", "float"),
        ("fademaxdist", "float"),
        ("fadescale", "float"),
        ("ExplodeDamage", "float"),
        ("ExplodeRadius", "float"),
        ("pressuredelay", "float"),
    ];
    const DYNAMIC: &[(&str, &str)] = &[
        ("solid", "choices"),
        ("RandomAnimation", "choices"),
        ("StartDisabled", "choices"),
        ("DisableBoneFollowers", "choices"),
        ("DefaultAnim", "string"),
        ("MinAnimTime", "float"),
        ("MaxAnimTime", "float"),
        ("SetBodyGroup", "integer"),
    ];
    const PHYSICS: &[(&str, &str)] = &[
        ("minhealthdmg", "integer"),
        ("shadowcastdist", "integer"),
        ("damagetoenablemotion", "integer"),
        ("physdamagescale", "float"),
        ("inertiaScale", "float"),
        ("massScale", "float"),
        ("forcetoenablemotion", "float"),
        ("Damagetype", "choices"),
        ("nodamageforces", "choices"),
    ];
    let (common, specific) = match ModelUse::prop(class) {
        Some(ModelUse::Dynamic) => (COMMON, DYNAMIC),
        Some(ModelUse::Physics) => (COMMON, PHYSICS),
        _ => (&[][..], &[][..]),
    };
    common
        .iter()
        .chain(specific)
        .copied()
        .chain(
            (!common.is_empty() && class.ends_with("_override")).then_some(("health", "integer")),
        )
        .chain((class == "prop_physics_multiplayer").then_some(("physicsmode", "choices")))
}

pub fn entity_field(classname: &str, key: &str) -> Option<&'static str> {
    if !matches!(
        classname,
        "" | "worldspawn" | "func_instance" | "func_instance_parms"
    ) {
        match key {
            "origin" => return Some("origin"),
            "angles" | "movedir" | "pushdir" | "gibdir" => return Some("angle"),
            "targetname" => return Some("target_source"),
            "parentname" | "target" | "lightingorigin" => return Some("target_destination"),
            "filtername" => return Some("filterclass"),
            "spawnflags" => return Some("flags"),
            _ => {}
        }
    }
    if crate::references::is_script_group(classname, key)
        || (classname == "func_areaportalwindow" && key.eq_ignore_ascii_case("BackgroundBModel"))
    {
        return Some("target_destination");
    }
    if classname.starts_with("prop_") {
        return runtime_prop_fields(classname)
            .find_map(|(field, kind)| (field == key).then_some(kind));
    }
    ENTITY_BINDING_FIELDS
        .iter()
        .find_map(|&(class, field, kind)| {
            let matches = match (class, field) {
                ("info_overlay" | "env_cubemap", _) => {
                    class.eq_ignore_ascii_case(classname) && field == key
                }
                ("func_brush" | "func_instance", _) | (_, "target" | "targetname") => {
                    class == classname && field == key
                }
                _ => class == classname && field.eq_ignore_ascii_case(key),
            };
            matches.then_some(kind)
        })
}

pub fn entity_parameter<'a>(
    classname: &str,
    key: &str,
    value: &'a str,
) -> Option<(&'a str, &'static str)> {
    use crate::light::ValueKind;

    if let Some(parameter) = static_prop_parameter(classname, key, value) {
        return Some(parameter);
    }
    let name = crate::light::parameter_name(value)?;
    let kind = match crate::light::value_kind(classname, key) {
        Some(ValueKind::Color) => "color255",
        Some(ValueKind::HdrGain | ValueKind::SunSpreadAngle) => "float",
        Some(ValueKind::FalloffDistance | ValueKind::AttenuationCoefficient) => "string",
        Some(
            ValueKind::SpotlightAngle
            | ValueKind::SpotlightFocus
            | ValueKind::SpotlightPitch
            | ValueKind::FalloffRadius
            | ValueKind::HardFalloff,
        ) => "integer",
        None => entity_field(classname, key)?,
    };
    Some((name, kind))
}

pub(crate) fn accepts_target_parameter(class: &str, key: &str) -> bool {
    let kind = match class {
        "prop_static" => static_prop_field(key),
        _ => entity_field(class, key),
    };
    kind == Some("target_destination")
}
