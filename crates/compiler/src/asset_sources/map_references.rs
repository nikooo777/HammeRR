use map_core::overlay::water;
use source_formats::{
    bsp::DetailProps,
    entity_resources,
    fgd::Class,
    gamefs::asset_relative,
    sound,
    vmf::{Entity, Vmf},
    vmt,
};

use crate::decals;

pub struct WorldFiles {
    pub atlas: String,
    pub dictionary: String,
    pub emission: Option<String>,
    pub declared: Vec<(&'static str, String)>,
}

pub fn world_files(vmf: &Vmf) -> Result<WorldFiles, String> {
    let properties = &vmf.world.properties;
    let material = properties.get("detailmaterial");
    let atlas = vmt::material_path(DetailProps::sprite_material_name(material));
    let dictionary = crate::generated_detail_dictionary_path(vmf)?;
    let emission = crate::material_emission_file_field(properties)?
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            crate::validate_material_emission_file(value)?;
            asset_relative(value.trim()).map_err(|error| error.to_string())
        })
        .transpose()?;
    let mut declared = Vec::new();
    if let Some(path) = &emission {
        declared.push(("emission file", path.clone()));
    }
    declared.extend(crate::sky_assets::world_material_paths(vmf).map(|path| ("skyname", path)));
    if properties
        .get("detailvbsp")
        .is_some_and(|value| !value.trim().is_empty())
    {
        declared.push(("detailvbsp", dictionary.clone()));
    }
    if material.is_some_and(|value| !value.is_empty()) {
        declared.push(("detailmaterial", atlas.clone()));
    }
    Ok(WorldFiles {
        atlas,
        dictionary,
        emission,
        declared,
    })
}

pub fn world_scripts(vmf: &Vmf) -> impl Iterator<Item = &str> {
    vmf.world
        .properties
        .get_all("vscripts")
        .filter(|value| !value.is_empty())
}

pub fn check_portable_outputs(entity: &Entity) -> Result<(), String> {
    for connection in entity.connections.iter().flatten() {
        if let Some(input) = connection.fields().nth(1)
            && map_core::connections::runs_script(input)
        {
            return Err(format!(
                "Entity {} {} → {input}: runtime script dependencies are unsupported",
                entity.id, connection.output
            ));
        }
    }
    Ok(())
}

pub enum Resource {
    File(String),
    Model(String),
    Smoke { material: String, prefix: String },
    SoundCue,
    Soundscape,
    Particle,
}

impl Resource {
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::File(path) | Self::Model(path) | Self::Smoke { material: path, .. } => Some(path),
            Self::SoundCue | Self::Soundscape | Self::Particle => None,
        }
    }
}

pub fn entity_materials(entity: &Entity, class: &str, atlas: &str) -> Result<Vec<String>, String> {
    if class == "prop_detail_sprite" {
        return Ok(vec![atlas.to_owned()]);
    }
    if matches!(class, "move_rope" | "keyframe_rope") {
        return Ok(vec![vmt::material_path(&entity_resources::rope_material(
            entity,
        )?)]);
    }
    if water::is_transition(entity) && water::has_transition_data(entity) {
        return Ok(water::parse(entity)?
            .into_iter()
            .map(|projection| vmt::material_path(&projection.options.material))
            .collect());
    }
    Ok(Vec::new())
}

fn field_kind<'a>(class: &str, key: &str, definition: Option<&'a Class>) -> Option<&'a str> {
    match (class, key.to_ascii_lowercase().as_str()) {
        ("env_spritetrail", "spritename") => Some("sprite"),
        ("point_tesla", "m_soundname") | ("ambient_generic", "message") => Some("sound"),
        ("env_screenoverlay", name)
            if name
                .strip_prefix("overlayname")
                .is_some_and(|slot| matches!(slot.as_bytes(), [b'1'..=b'9'] | b"10")) =>
        {
            Some("material")
        }
        ("vgui_screen", "overlaymaterial") | ("material_modify_control", "materialname") => {
            Some("material")
        }
        ("env_effectscript", "scriptfile") | ("env_speaker", "rulescript") => Some("script"),
        ("logic_choreographed_scene", "scenefile" | "resumescenefile") => Some("scene"),
        _ => definition
            .and_then(|definition| definition.property(key))
            .map(|property| property.kind.as_str()),
    }
}

pub fn field(
    class: &str,
    key: &str,
    value: &str,
    definition: Option<&Class>,
) -> Result<Option<Resource>, String> {
    if value.is_empty() {
        return Ok(None);
    }
    let kind = field_kind(class, key, definition);
    if matches!(kind, Some("script" | "scene"))
        || key.eq_ignore_ascii_case("thinkfunction")
        || key.eq_ignore_ascii_case("vscripts")
    {
        return Err("runtime script or choreography dependencies are unsupported".into());
    }
    let resource = if class == "env_smokestack" && key.eq_ignore_ascii_case("SmokeMaterial") {
        let raw = asset_relative(value).map_err(|error| error.to_string())?;
        let stem = raw.strip_suffix(".vmt").unwrap_or(&raw);
        if !stem.is_ascii() || stem.ends_with('/') || stem.is_empty() {
            return Err("expected an ASCII smoke material name".into());
        }
        Resource::Smoke {
            material: entity_resources::material_path(&format!("{stem}.vmt"))?,
            prefix: stem[..stem.len() - 1].to_owned(),
        }
    } else if matches!(class, "color_correction" | "color_correction_volume")
        && key.eq_ignore_ascii_case("filename")
    {
        Resource::File(asset_relative(value).map_err(|error| error.to_string())?)
    } else if matches!(kind, Some("soundscape"))
        || sound::uses_soundscape(class) && key.eq_ignore_ascii_case("soundscape")
    {
        Resource::Soundscape
    } else if matches!(kind, Some("particlesystem"))
        || class == "info_particle_system" && key.eq_ignore_ascii_case("effect_name")
    {
        Resource::Particle
    } else if !value.starts_with('*')
        && (key.eq_ignore_ascii_case("model") || matches!(kind, Some("studio" | "sprite")))
    {
        if value.to_ascii_lowercase().ends_with(".mdl") {
            Resource::Model(asset_relative(value).map_err(|error| error.to_string())?)
        } else {
            Resource::File(entity_resources::material_path(value)?)
        }
    } else if matches!(kind, Some("material" | "decal"))
        || matches!(class, "info_overlay" | water::CLASSNAME)
            && key.eq_ignore_ascii_case("material")
        || decals::is_class(class) && key.eq_ignore_ascii_case(decals::TEXTURE_KEY)
    {
        Resource::File(vmt::material_path(value))
    } else if matches!(kind, Some("sound")) {
        if sound::is_audio_file(value) {
            Resource::File(sound::dependency_path(value).map_err(|error| error.to_string())?)
        } else {
            Resource::SoundCue
        }
    } else {
        return Ok(None);
    };
    Ok(Some(resource))
}
