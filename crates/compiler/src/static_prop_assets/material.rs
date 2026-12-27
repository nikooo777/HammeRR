use std::io;

use source_formats::gamefs::asset_relative;
use source_formats::keyvalues;
use source_formats::vmt::Material;
use source_formats::vtf::{ImageFormat, Vtf};

use super::{MAX_MATERIAL_BYTES, MAX_TEXTURE_AXIS, checkpoint, invalid};
use crate::Control;

pub(super) fn logical_path(name: &str, extension: &str) -> io::Result<String> {
    let canonical = asset_relative(name)?;
    if name.is_empty()
        || canonical.len() != name.len()
        || canonical.starts_with("materials/")
        || name.starts_with('_')
        || name.bytes().any(|byte| {
            !byte.is_ascii_lowercase()
                && !byte.is_ascii_digit()
                && !matches!(byte, b'/' | b'\\' | b'_' | b'-')
        })
    {
        return Err(invalid(format!(
            "Static-prop resource must use a canonical lowercase logical name: {name}"
        )));
    }
    let path = format!("materials/{canonical}.{extension}");
    if path.len() > source_formats::bsp::PakLimits::default().max_name_bytes {
        return Err(invalid(
            "Static-prop material or texture path exceeds 259 bytes",
        ));
    }
    Ok(path)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Dependency {
    Include(String),
    EditedInclude { include: String, texture: String },
    Texture(String, Surface),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    Solid,
    Translucent,
    Refract,
}

pub(crate) fn dependency(path: &str, bytes: &[u8]) -> io::Result<Dependency> {
    if bytes.len() > MAX_MATERIAL_BYTES {
        return Err(invalid(format!(
            "Static-prop material exceeds its byte budget: {path}"
        )));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| invalid(format!("Static-prop material is not UTF-8: {path}")))?;
    let nodes = keyvalues::parse_static_material_bounded(text, 2, 12)
        .map_err(|error| invalid(format!("Unsupported static-prop material {path}: {error}")))?;
    let [root] = nodes.as_slice() else {
        return Err(invalid(format!(
            "Static-prop material requires exactly one shader root: {path}"
        )));
    };
    let Some(children) = root.children() else {
        return Err(invalid(format!(
            "Static-prop material requires a shader block: {path}"
        )));
    };
    let shader = root.key.to_ascii_lowercase();
    let patch = shader == "patch";
    let key = match shader.as_str() {
        "patch" => "include",
        "vertexlitgeneric" => "$basetexture",
        "refract" => "$normalmap",
        _ => {
            return Err(invalid(format!(
                "Unsupported static-prop shader {shader} in {path}"
            )));
        }
    };
    let (parameter, edit) = match children {
        [parameter] => (parameter, None),
        [first, second] if patch => {
            let (parameter, section) = if first.key.eq_ignore_ascii_case("include") {
                (first, second)
            } else {
                (second, first)
            };
            if !section.key.eq_ignore_ascii_case("insert")
                && !section.key.eq_ignore_ascii_case("replace")
            {
                return Err(invalid(format!(
                    "Unsupported static-prop material {path}: requires one insert or replace block"
                )));
            }
            let Some([texture]) = section.children() else {
                return Err(invalid(format!(
                    "Unsupported static-prop material {path}: Patch edit requires one scalar $basetexture"
                )));
            };
            let reference = texture
                .as_str()
                .filter(|_| texture.key.eq_ignore_ascii_case("$basetexture"))
                .ok_or_else(|| {
                    invalid(format!(
                        "Unsupported static-prop material {path}: Patch edit requires one scalar $basetexture"
                    ))
                })?;
            (parameter, Some((section, reference)))
        }
        _ if !patch => (
            children
                .iter()
                .find(|node| node.key.eq_ignore_ascii_case(key))
                .ok_or_else(|| invalid(format!("Static-prop material needs {key}: {path}")))?,
            None,
        ),
        _ => {
            return Err(invalid(format!(
                "Unsupported static-prop material {path}: requires one $basetexture or Patch include with at most one edit"
            )));
        }
    };
    if !parameter.key.eq_ignore_ascii_case(key) {
        return Err(invalid(format!(
            "Unsupported static-prop material {path}: requires one scalar {key}"
        )));
    }
    let reference = parameter.as_str().ok_or_else(|| {
        invalid(format!(
            "Static-prop {key} must be a scalar resource name: {path}"
        ))
    })?;
    let parsed = Material::parse(text)
        .map_err(|error| invalid(format!("Invalid static-prop material {path}: {error}")))?;
    let blocks_agree = match edit {
        Some((section, _)) => parsed.blocks.as_slice() == std::slice::from_ref(section),
        None => parsed.blocks.is_empty(),
    };
    let mut raw_params = children
        .iter()
        .filter_map(|node| node.as_str().map(|value| (node.key.as_str(), value)));
    let params_agree = parsed.params.iter().all(|(key, value)| {
        raw_params.next().is_some_and(|(raw_key, raw_value)| {
            raw_key.eq_ignore_ascii_case(key) && raw_value == value.as_str()
        })
    }) && raw_params.next().is_none();
    if parsed.shader != shader || !params_agree || !blocks_agree {
        return Err(invalid(format!(
            "Static-prop raw and parsed material disagree: {path}"
        )));
    }
    if patch {
        let name = reference
            .strip_prefix("materials/")
            .and_then(|name| name.strip_suffix(".vmt"))
            .ok_or_else(|| {
                invalid(format!(
                    "Static-prop Patch include must use a canonical materials/...vmt path: {path}"
                ))
            })?;
        let include = logical_path(name, "vmt")?;
        if let Some((_, reference)) = edit {
            Ok(Dependency::EditedInclude {
                include,
                texture: logical_path(reference, "vtf")?,
            })
        } else {
            Ok(Dependency::Include(include))
        }
    } else {
        validate_terminal(&parsed).map_err(|error| invalid(format!("{path}: {error}")))?;
        let texture = logical_path(reference, "vtf")?;
        let surface = if shader == "refract" {
            Surface::Refract
        } else if parsed.translucent() {
            Surface::Translucent
        } else {
            Surface::Solid
        };
        Ok(Dependency::Texture(texture, surface))
    }
}

fn validate_terminal(material: &Material) -> io::Result<()> {
    let refract = material.shader == "refract";
    let cutout = material.get("$alphatest") == Some("1");
    if refract {
        if material.get("$model") != Some("1") || material.get("$refractamount").is_none() {
            return Err(invalid(
                "Static Refract needs $model 1 and an explicit $refractamount",
            ));
        }
    } else if material.shader != "vertexlitgeneric" || material.get("$basetexture").is_none() {
        return Err(invalid(
            "Static prop needs VertexLitGeneric with a base texture",
        ));
    }
    if !material.blocks.is_empty() {
        return Err(invalid("Unsupported static-prop material block"));
    }
    for (key, value) in &material.params {
        match key.as_str() {
            "$model" if value == "1" => {}
            "%keywords" => {}
            "$nocull" | "$nodecal" if matches!(value.as_str(), "0" | "1") => {}
            "$surfaceprop" => source_formats::model::validate_static_surface(value)?,
            "$normalmap" if refract => {}
            "$refractamount"
                if refract
                    && value
                        .parse::<f32>()
                        .is_ok_and(|v| v != 0.0 && v.abs() <= 1.0) => {}
            "$refracttint" if refract => {
                crate::materials::parse_unit_rgb(key, value).map_err(invalid)?;
            }
            "$bluramount" if refract && matches!(value.as_str(), "0" | "1") => {}
            "$basetexture" if !refract => {}
            "$reflectivity" if !refract => {
                crate::materials::parse_reflectivity(value).map_err(invalid)?;
            }
            "$alphatest" if !refract && cutout => {}
            "$alphatestreference" if !refract && cutout => {
                material.alpha_test_reference_byte().map_err(invalid)?;
            }
            "$translucent" if !refract && !cutout && value == "1" => {}
            _ => {
                return Err(invalid(format!(
                    "Unsupported static-prop parameter {key} or value {value:?}"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_paired(material: &Material) -> io::Result<()> {
    validate_terminal(material)?;
    if material.shader != "vertexlitgeneric"
        || material.alpha_test()
        || material.translucent()
        || material.get("$nocull") == Some("1")
    {
        return Err(invalid(
            "Paired prop lightmaps need single-sided opaque VertexLitGeneric materials",
        ));
    }
    Ok(())
}

pub(super) fn texture(path: &str, bytes: Vec<u8>, control: &Control) -> io::Result<Vtf> {
    checkpoint(control)?;
    let parsed = Vtf::parse(bytes.clone())
        .map_err(|error| invalid(format!("Unsupported static-prop VTF {path}: {error}")))?;
    parsed
        .validate_native_mips()
        .map_err(|error| invalid(format!("Unsupported static-prop VTF {path}: {error}")))?;
    if parsed.version.1 > 4
        || parsed.width > MAX_TEXTURE_AXIS
        || parsed.height > MAX_TEXTURE_AXIS
        || !parsed.width.is_power_of_two()
        || !parsed.height.is_power_of_two()
        || parsed.authored_frames != 1
        || parsed.first_frame != 0
        || parsed.authored_depth.is_some_and(|depth| depth != 1)
        || parsed.depth != 1
        || parsed.faces != 1
        || parsed.flags & (0x800 | 0x4000 | 0x8000 | 0x10000 | 0x4000000) != 0
        || parsed
            .reflectivity
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        || !matches!(
            parsed.format,
            ImageFormat::Rgba8888
                | ImageFormat::Abgr8888
                | ImageFormat::Rgb888
                | ImageFormat::Bgr888
                | ImageFormat::Rgb565
                | ImageFormat::I8
                | ImageFormat::Ia88
                | ImageFormat::A8
                | ImageFormat::Rgb888Bluescreen
                | ImageFormat::Bgr888Bluescreen
                | ImageFormat::Argb8888
                | ImageFormat::Bgra8888
                | ImageFormat::Dxt1
                | ImageFormat::Dxt3
                | ImageFormat::Dxt5
                | ImageFormat::Bgrx8888
                | ImageFormat::Bgr565
                | ImageFormat::Bgrx5551
                | ImageFormat::Bgra4444
                | ImageFormat::Dxt1OneBitAlpha
                | ImageFormat::Bgra5551
        )
    {
        return Err(invalid(format!(
            "Static-prop VTF requires a supported ordinary one-frame depth-one texture: {path}"
        )));
    }
    if parsed.version.1 >= 3 {
        let count = u32::from_le_bytes(bytes[68..72].try_into().unwrap());
        if count != 1 || bytes.get(80..84) != Some(&[0x30, 0, 0, 0]) {
            return Err(invalid(format!(
                "Static-prop VTF resource extensions are unsupported: {path}"
            )));
        }
    }
    for mip in 0..parsed.mip_count {
        checkpoint(control)?;
        parsed.image_data(mip, 0, 0).map_err(|error| {
            invalid(format!(
                "Incomplete static-prop VTF mip layout {path}: {error}"
            ))
        })?;
    }
    Ok(parsed)
}

pub(super) fn refract_normal(texture: &Vtf) -> bool {
    const NORMAL: u32 = 0x80;
    texture.flags & NORMAL != 0
        && texture.has_alpha()
        && matches!(
            texture.format,
            ImageFormat::Rgba8888
                | ImageFormat::Abgr8888
                | ImageFormat::Argb8888
                | ImageFormat::Bgra8888
                | ImageFormat::Dxt3
                | ImageFormat::Dxt5
        )
}
