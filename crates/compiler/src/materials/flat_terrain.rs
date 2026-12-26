use std::collections::{BTreeMap, btree_map::Entry};
use std::io;

use glam::DVec3;
use map_core::{
    Document,
    clip::{MAX_TERRAIN_SOURCES, TerrainTexture},
    surface::{self, FaceId},
};
use source_formats::gamefs::{GameFs, asset_relative};
use source_formats::vmt::{self, Material};
use source_formats::vtf::{ImageFormat, Vtf};

use super::detail::{self, MAX_DETAIL_SCALAR_BYTES};
use super::metrics::{DimensionProvider, HeaderProvider, MetricPlan};
use super::{MAX_GEOMETRY_MATERIAL_BYTES, MAX_METRIC_TEXTURE_BYTES, Materials, Requirements};
use crate::Control;
use crate::asset_sources::{AssetSourceGuard, BuildMaterialSources};
use crate::brush_shadow_casters::{opaque_parameters, static_material_raw};

const MAX_PATH_BYTES: usize = 259;
const MAX_TEXTURE_EDGE: u32 = 32768;
const MAX_DETAIL_BLEND_MODE: u32 = 3;
const FLAG_SRGB: u32 = 0x40;
const FLAG_NORMAL: u32 = 0x80;
const UNSUPPORTED_TEXTURE_FLAGS: u32 =
    0x800 | 0x4000 | 0x8000 | 0x1_0000 | source_formats::vtf::FLAG_SSBUMP;
const MATERIAL_PARAMETERS: [&str; 7] = [
    "$basetexture",
    "$surfaceprop",
    "$surfaceprop2",
    "$reflectivity",
    "%detailtype",
    "%keywords",
    "%tooltexture",
];

#[derive(Debug, Clone, Copy)]
pub struct FlatTerrainMaterial {
    pub mapping_size: [u32; 2],
    pub detail_scale: Option<f32>,
    pub has_secondary_surface: bool,
}

#[derive(Debug, Clone)]
pub struct FlatTerrainMappings {
    pub textures: BTreeMap<FaceId, TerrainTexture>,
    pub materials: BTreeMap<String, FlatTerrainMaterial>,
}

pub fn capture_flat_terrain_materials(
    game: &GameFs,
    document: &Document,
    faces: &[FaceId],
    control: &Control,
) -> Result<(FlatTerrainMappings, AssetSourceGuard), String> {
    let sources = BuildMaterialSources::without_retained_payloads();
    let mut materials =
        Materials::with_build_sources(game, Requirements::GeometrySemantics, &sources);
    let mappings = materials.terrain_mappings(document, faces, control)?;
    let guard = sources
        .source_guard(game, control)
        .map_err(|error| format!("Flat terrain material sources changed: {error}"))?;
    Ok((mappings, guard))
}

impl Materials<'_> {
    pub(crate) fn terrain_mappings(
        &mut self,
        document: &Document,
        faces: &[FaceId],
        control: &Control,
    ) -> Result<FlatTerrainMappings, String> {
        if !(1..=MAX_TERRAIN_SOURCES).contains(&faces.len()) {
            return Err(format!(
                "Flat terrain material capture requires 1..={MAX_TERRAIN_SOURCES} source faces"
            ));
        }
        let mut materials = BTreeMap::new();
        let mut textures = BTreeMap::new();
        for &face in faces {
            control.checkpoint()?;
            let side =
                surface::side(document, face).ok_or("Retiled terrain source face is missing")?;
            let name = side.material.trim().to_ascii_lowercase();
            if name.is_empty() || name.len() > MAX_PATH_BYTES {
                return Err(format!(
                    "Flat terrain material names require 1..={MAX_PATH_BYTES} bytes"
                ));
            }
            let material = match materials.entry(name) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    checked_reference(entry.key(), ".vmt")?;
                    let material = capture_material(self, entry.key(), control)?;
                    *entry.insert(material)
                }
            };
            let [texture_vecs, _] = crate::map::native_side_projections(side, DVec3::ZERO)?;
            textures.insert(
                face,
                TerrainTexture {
                    texture_vecs,
                    mapping_size: material.mapping_size,
                    detail_scale: material.detail_scale,
                    has_secondary_surface: material.has_secondary_surface,
                },
            );
        }
        Ok(FlatTerrainMappings {
            textures,
            materials,
        })
    }
}

pub(super) fn checked_path(path: &str) -> Result<(), String> {
    if path.len() > MAX_PATH_BYTES
        || !path.is_ascii()
        || path.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(format!(
            "Terrain asset paths require ASCII names within {MAX_PATH_BYTES} bytes"
        ));
    }
    asset_relative(path)
        .map(|_| ())
        .map_err(|error| format!("Terrain asset path {path}: {error}"))
}

pub(super) fn checked_reference(reference: &str, extension: &str) -> Result<(), String> {
    if reference.is_empty()
        || reference.starts_with("materials/")
        || reference.starts_with('_')
        || reference == "env_cubemap"
        || reference.ends_with(extension)
        || reference
            .rsplit('/')
            .next()
            .is_none_or(|name| name.contains('.'))
        || !reference.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'/' | b'_' | b'-' | b'.')
        })
        || reference
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return Err(format!(
            "Terrain reference {reference:?} requires a lowercase relative name without a materials/ prefix, {extension} suffix, runtime provider, alias or special characters"
        ));
    }
    Ok(())
}

fn capture_material(
    materials: &mut Materials<'_>,
    name: &str,
    control: &Control,
) -> Result<FlatTerrainMaterial, String> {
    let path = vmt::material_path(name);
    checked_path(&path)?;
    let material = Material::load_with_reader(&path, &mut |path| {
        control.checkpoint().map_err(io::Error::other)?;
        let bytes = materials.geometry_reads.read(
            materials.fs,
            path,
            MAX_GEOMETRY_MATERIAL_BYTES,
            None,
        )?;
        if let Some(bytes) = &bytes {
            let direct = static_material_raw(path, bytes, &["lightmappedgeneric", "worldvertextransition"]).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Terrain can only be cut with a plain LightmappedGeneric or WorldVertexTransition material: {error}"),
                )
            })?;
            if !direct {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Terrain can only be cut with a plain LightmappedGeneric or WorldVertexTransition material, not with one that patches another",
                ));
            }
        }
        Ok(bytes)
    })
    .map_err(|error| format!("Flat terrain material {path}: {error}"))?
    .ok_or_else(|| format!("Flat terrain material {path} was not found"))?;
    let transition = material.shader == "worldvertextransition";
    for (key, value) in &material.params {
        let shader_parameter = if transition {
            key == "$basetexture2"
        } else {
            detail::is_parameter(key)
                || (key == "$envmap" && value.eq_ignore_ascii_case("env_cubemap"))
        };
        if !MATERIAL_PARAMETERS.contains(&key.as_str()) && !shader_parameter {
            return Err(format!(
                "This terrain cannot be cut because its material {name} uses {key}. Choose a material with plain textures only.",
            ));
        }
    }
    opaque_parameters(&path, |key| material.get(key))?;
    if let Some(reflectivity) = material.get("$reflectivity") {
        super::parse_reflectivity(reflectivity)
            .map_err(|error| format!("Flat terrain material {path}: {error}"))?;
    }
    let secondary_surface = secondary_surface(&material)
        .map_err(|error| format!("Flat terrain material {path}: {error}"))?;
    let detail_scale = if transition {
        None
    } else {
        detail_parameters(&material)
            .map_err(|error| format!("Flat terrain material {path}: {error}"))?
    };
    let base_dimensions = capture_texture(materials, &material, "$basetexture", &path, control)?;
    if transition {
        capture_texture(materials, &material, "$basetexture2", &path, control)?;
    }
    if detail_scale.is_some() {
        capture_texture(materials, &material, "$detail", &path, control)?;
    }
    let dimensions = match MetricPlan::new(&material, Some("$basetexture"))
        .map_err(|error| format!("Flat terrain material {path}: {error}"))?
        .dimensions
    {
        DimensionProvider::Header(provider, _) if provider.key == "$basetexture" => base_dimensions,
        DimensionProvider::Header(provider, _) => {
            capture_texture(materials, &material, provider.key, &path, control)?
        }
        DimensionProvider::CompileDefault | DimensionProvider::NativeNoPreview => {
            return Err(format!(
                "Flat terrain material {path} requires explicit static texture dimensions"
            ));
        }
    };
    Ok(FlatTerrainMaterial {
        mapping_size: dimensions,
        detail_scale,
        has_secondary_surface: secondary_surface,
    })
}

fn secondary_surface(material: &Material) -> Result<bool, String> {
    let Some(value) = material.get("$surfaceprop2") else {
        return Ok(false);
    };
    let value = value.trim();
    if !crate::physics::valid_surface_property(value) {
        return Err(
            "$surfaceprop2 requires 1–127 ASCII letters, digits, underscores, dots or dashes"
                .into(),
        );
    }
    Ok(true)
}

fn detail_parameters(material: &Material) -> Result<Option<f32>, String> {
    if !detail::validate_blend(|key| material.get(key), MAX_DETAIL_BLEND_MODE)? {
        return Ok(None);
    }
    material
        .get("$detailscale")
        .map_or(Ok(vmt::DEFAULT_DETAIL_SCALE), detail_scale)
        .map(Some)
}

fn detail_scale(value: &str) -> Result<f32, String> {
    let invalid = || {
        format!(
            "$detailscale requires a positive exact native float in a decimal literal of at most {MAX_DETAIL_SCALAR_BYTES} bytes without an exponent"
        )
    };
    let value = value.trim_ascii();
    if value.len() > MAX_DETAIL_SCALAR_BYTES {
        return Err(invalid());
    }
    let value = value.strip_prefix('+').unwrap_or(value);
    let mut numerator = 0u128;
    let mut denominator = 1u128;
    let mut fractional = false;
    let mut digits = 0;
    for byte in value.bytes() {
        if byte == b'.' && !fractional {
            fractional = true;
            continue;
        }
        if !byte.is_ascii_digit() {
            return Err(invalid());
        }
        numerator = numerator * 10 + u128::from(byte - b'0');
        if fractional {
            denominator *= 10;
        }
        digits += 1;
    }
    if digits == 0 || numerator == 0 {
        return Err(invalid());
    }
    while denominator.is_multiple_of(5) {
        if !numerator.is_multiple_of(5) {
            return Err(invalid());
        }
        numerator /= 5;
        denominator /= 5;
    }
    if u128::BITS - numerator.leading_zeros() - numerator.trailing_zeros() > f32::MANTISSA_DIGITS {
        return Err(invalid());
    }
    let scale = (numerator as f64 / denominator as f64) as f32;
    scale.is_normal().then_some(scale).ok_or_else(invalid)
}

pub(super) fn texture_provider(
    material: &Material,
    key: &'static str,
    path: &str,
) -> Result<HeaderProvider, String> {
    let provider = HeaderProvider::new(material, key)
        .map_err(|error| format!("Terrain material {path}: {error}"))?;
    checked_path(&provider.path)?;
    if provider.runtime() {
        return Err(format!(
            "Terrain material {path} uses a runtime-generated {key} texture",
        ));
    }
    checked_reference(
        &material
            .get(key)
            .unwrap()
            .replace('\\', "/")
            .to_ascii_lowercase(),
        ".vtf",
    )
    .map_err(|error| format!("Terrain material {path} {key}: {error}"))?;
    Ok(provider)
}

pub(super) fn capture_texture(
    materials: &mut Materials<'_>,
    material: &Material,
    key: &'static str,
    path: &str,
    control: &Control,
) -> Result<[u32; 2], String> {
    let provider = texture_provider(material, key, path)?;
    control.checkpoint()?;
    let bytes = materials
        .texture_reads
        .read(materials.fs, &provider.path, MAX_METRIC_TEXTURE_BYTES, None)
        .map_err(|error| format!("Terrain material {path}: {error}"))?
        .ok_or_else(|| {
            format!(
                "Terrain material {path} {key} texture {} was not found",
                provider.path
            )
        })?;
    let texture = Vtf::parse(bytes)
        .map_err(|error| format!("Terrain {key} texture {}: {error}", provider.path))?;
    control.checkpoint()?;
    let validated = if key == "%tooltexture" {
        validate_dimensions(&texture)
    } else {
        validate_texture(&texture, matches!(key, "$bumpmap" | "$bumpmap2"))
    };
    validated.map_err(|error| format!("Terrain {key} texture {}: {error}", provider.path))?;
    Ok([texture.width, texture.height])
}

pub(super) fn validate_texture(texture: &Vtf, normal: bool) -> Result<(), String> {
    if texture.authored_frames != 1
        || texture.frames != 1
        || texture.faces != 1
        || texture.depth != 1
        || texture.authored_depth.is_some_and(|depth| depth != 1)
        || texture.first_frame != 0
        || texture.flags & UNSUPPORTED_TEXTURE_FLAGS != 0
    {
        return Err("requires one static ordinary frame, face and depth without SSBump, procedural, environment or render-target flags".into());
    }
    if normal && texture.flags & FLAG_SRGB != 0 {
        return Err("requires a linear RGB normal map without the sRGB flag".into());
    }
    if !normal && texture.flags & FLAG_NORMAL != 0 {
        return Err("requires a color texture without the normal flag".into());
    }
    if !matches!(
        texture.format,
        ImageFormat::Rgba8888
            | ImageFormat::Abgr8888
            | ImageFormat::Rgb888
            | ImageFormat::Bgr888
            | ImageFormat::Rgb565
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
    ) {
        return Err("requires an ordinary native RGB or RGBA image format".into());
    }
    validate_dimensions(texture)?;
    texture
        .validate_native_mips()
        .map_err(|error| error.to_string())
}

fn validate_dimensions(texture: &Vtf) -> Result<(), String> {
    if [texture.width, texture.height]
        .iter()
        .any(|edge| !edge.is_power_of_two() || *edge > MAX_TEXTURE_EDGE)
    {
        return Err(format!(
            "requires positive power-of-two dimensions no larger than {MAX_TEXTURE_EDGE}"
        ));
    }
    Ok(())
}
