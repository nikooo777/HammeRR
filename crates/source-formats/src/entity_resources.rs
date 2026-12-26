use crate::{fgd::Class, gamefs::asset_relative, vmf::Entity};

pub const MAX_REFERENCE_BYTES: usize = 256;

pub fn map_script_path(
    path: &std::path::Path,
    prefix: &str,
    suffix: &str,
) -> Result<String, String> {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty() && !stem.contains(['/', '\\']))
        .filter(|stem| !stem.chars().any(char::is_control))
        .ok_or("The saved map name cannot form a map script path")?;
    let path = format!("{prefix}{stem}{suffix}.txt");
    if path.len() > 259 {
        return Err("The map script path exceeds 259 bytes".into());
    }
    asset_relative(&path).map_err(|error| format!("Map script path: {error}"))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModelUse {
    Static,
    Detail,
    Dynamic,
    Physics,
}

impl ModelUse {
    pub const RUNTIME_PROPS: [(&str, Self); 5] = [
        ("prop_dynamic", Self::Dynamic),
        ("prop_dynamic_override", Self::Dynamic),
        ("prop_physics", Self::Physics),
        ("prop_physics_override", Self::Physics),
        ("prop_physics_multiplayer", Self::Physics),
    ];

    pub fn prop(class: &str) -> Option<Self> {
        match class {
            "prop_static" => Some(Self::Static),
            _ => Self::RUNTIME_PROPS
                .iter()
                .find_map(|&(name, usage)| (class == name).then_some(usage)),
        }
    }

    pub fn breakable(self) -> bool {
        matches!(self, Self::Dynamic | Self::Physics)
    }
}

pub fn is_source(class: Option<&Class>) -> bool {
    class
        .and_then(|class| class.property("model"))
        .is_some_and(|property| property.kind == "sprite")
}

fn relative(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.len() > MAX_REFERENCE_BYTES || raw.trim() != raw {
        return Err(
            "Sprite resource paths require 1–256 bytes without surrounding whitespace".into(),
        );
    }
    if raw.chars().any(char::is_control)
        || raw
            .split(['/', '\\'])
            .any(|part| part.is_empty() || part == ".")
    {
        return Err("Sprite resource paths require nonempty relative path components".into());
    }
    asset_relative(raw).map_err(|error| error.to_string())
}

fn filename(stem: &str) -> Result<(), String> {
    if stem.is_empty() || stem.contains('.') {
        return Err("Unsupported Sprite filename: the filename stem must be nonempty and contain no dots; directories may contain dots".into());
    }
    Ok(())
}

pub fn sprite_scalar(key: &str, raw: &str) -> Result<f64, String> {
    let value = raw
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|&value| (value as f32).is_finite() && (value == 0.0 || value as f32 != 0.0))
        .ok_or_else(|| format!("{key} must be finite in native precision"))?;
    if key.eq_ignore_ascii_case("framerate") && !(0.0..=60.0).contains(&value) {
        return Err("Sprite Framerate must be between 0 and 60 frames per second".into());
    }
    if key.eq_ignore_ascii_case("HDRColorScale")
        && !(0.0..=crate::render_color::MAX_HDR_RADIANCE).contains(&value)
    {
        return Err(format!(
            "HDRColorScale must be between 0 and {}",
            crate::render_color::MAX_HDR_RADIANCE
        ));
    }
    Ok(value)
}

pub fn material_path(raw: &str) -> Result<String, String> {
    let path = relative(raw)?;
    let (stem, extension) = path.rsplit_once('.').ok_or(
        "Sprite resource requires an explicit .vmt or sprites/<basename>.spr reference; extensionless model values dispatch as studio models",
    )?;
    filename(stem.rsplit('/').next().unwrap_or(stem))?;
    let material = match extension {
        "vmt" if path.contains('/') => {
            let stem = stem.strip_prefix("materials/").unwrap_or(stem);
            format!("materials/{stem}.vmt")
        }
        "vmt" => format!("materials/sprites/{stem}.vmt"),
        "spr" => {
            let basename = stem.strip_prefix("sprites/").filter(|name| !name.contains('/'))
                .ok_or("Only the bounded legacy sprites/<basename>.spr form is supported; other .spr directories remap by basename in the engine")?;
            format!("materials/sprites/{basename}.vmt")
        }
        _ => {
            return Err(
                "Sprite resource requires an explicit .vmt or sprites/<basename>.spr reference"
                    .into(),
            );
        }
    };
    if material.len() > MAX_REFERENCE_BYTES {
        return Err("Resolved Sprite VMT path exceeds 256 bytes".into());
    }
    Ok(material)
}

pub fn browse_reference(catalog_relative: &str) -> Result<String, String> {
    let name = relative(catalog_relative)?;
    filename(name.rsplit('/').next().unwrap_or(&name))?;
    let reference = format!("materials/{name}.vmt");
    if reference.len() > MAX_REFERENCE_BYTES {
        return Err("Full Sprite VMT reference exceeds 256 bytes".into());
    }
    Ok(reference)
}

pub fn picker_name(raw: &str) -> Result<String, String> {
    material_path(raw).map(|path| path["materials/".len()..path.len() - ".vmt".len()].into())
}

pub fn rope_material(entity: &Entity) -> Result<String, String> {
    fn property<'a>(entity: &'a Entity, key: &'a str) -> Result<Option<&'a str>, String> {
        let value = entity.properties.unique(key)?.map(str::trim);
        if value.is_some_and(|value| value.len() > MAX_REFERENCE_BYTES) {
            return Err(format!("{key} exceeds {MAX_REFERENCE_BYTES} bytes"));
        }
        Ok(value)
    }
    let material = property(entity, "RopeMaterial")?.filter(|value| !value.is_empty());
    let legacy = property(entity, "RopeShader")?.map_or(Ok(0), |raw| {
        raw.parse::<i32>()
            .map_err(|_| "RopeShader must be an integer".to_owned())
    })?;
    Ok(material
        .unwrap_or(match legacy {
            0 => "cable/cable",
            1 => "cable/rope",
            _ => "cable/chain",
        })
        .to_owned())
}
