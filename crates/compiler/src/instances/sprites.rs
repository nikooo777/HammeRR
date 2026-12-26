use source_formats::{entity_resources, render_color};

use super::*;

fn byte(key: &str, value: &str) -> Result<u8, String> {
    value
        .trim()
        .parse()
        .map_err(|_| format!("Sprite {key} requires an integer from 0 to 255"))
}

pub(super) fn admit(entity: &Entity) -> Result<(), String> {
    let keys = runtime::point(entity)?;
    for (key, value) in entity.properties.iter() {
        let lower = key.to_ascii_lowercase();
        if runtime::link_field(&lower) {
            continue;
        }
        if value.len() > entity_resources::MAX_REFERENCE_BYTES {
            return Err(format!(
                "Child sprite {key} exceeds {} bytes",
                entity_resources::MAX_REFERENCE_BYTES
            ));
        }
        match lower.as_str() {
            "classname" | "origin" | "angles" | "angle" => {}
            "model" => {
                if value.contains(['*', '?', '$']) {
                    return Err("Sprite model requires a literal path without wildcards".into());
                }
                source_formats::keyvalues::validate_string(value)
                    .map_err(|error| error.to_string())?;
                entity_resources::material_path(value)?;
            }
            "scale" | "glowproxysize" | "framerate" | "hdrcolorscale" => {
                entity_resources::sprite_scalar(key, value)?;
            }
            "spawnflags" => {
                if byte(key, value)? > 3 {
                    return Err("Child sprites support only Start on and Play Once flags".into());
                }
            }
            "rendermode" => {
                use render_color::*;
                let mode = byte(key, value)?;
                if !matches!(
                    mode,
                    NORMAL
                        | COLOR
                        | TEXTURE
                        | GLOW
                        | SOLID
                        | ADDITIVE
                        | ADDITIVE_FRAME_BLEND
                        | WORLD_GLOW
                        | NONE
                ) {
                    return Err(format!("Unsupported sprite Render Mode {mode}"));
                }
            }
            "renderfx" => {
                render_color::RenderFx::parse(byte(key, value)?)?;
            }
            "renderamt" => {
                byte(key, value)?;
            }
            "rendercolor" => {
                render_color::sprite_rgb(value)?;
            }
            "mindxlevel" | "maxdxlevel" | "disablereceiveshadows" => {
                if byte(key, value)? != 0 {
                    return Err(format!("Child sprite requires {key} 0"));
                }
            }
            _ => return Err(format!("Child sprite property {key} is unsupported")),
        }
    }
    if !keys.contains("model") {
        return Err("Child sprite requires an explicit model resource".into());
    }
    entities::check_pose(entity, entities::Kind::Sprite)
}
