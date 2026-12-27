use std::{io, sync::Arc};

use source_formats::{
    bsp::PakArchive,
    vmt,
    vtf::{ImageFormat, Vtf},
};

use crate::materials::uv::checked_matrix as transform;
use crate::materials::{detail, environment};

mod normals;
pub use normals::{validate_directional_inputs, validate_directional_inputs_controlled};

pub const POLICY: &str = "Exact compiled static diffuse closure, PAK first and guarded original assets only when absent; base mip, linear repeat filtering for ordinary materials and mip0 nearest clamp/repeat for supported plain LightmappedGeneric alpha materials. Cutouts use the checked alpha-test reference; fractional base alpha uses ordered alpha blending without depth writes. Terrain paint alpha is not opacity. LDR diffuse sRGB to linear, HDR diffuse linear; static colour, mode-0 detail and unmasked named or channel-specific packed reflections; genuine UnlitGeneric without a lightmap retains final diffuse geometry without fabricated samples. Directional tangent normals use normalized squared positive compiler-basis projections; SSBump RGB directly weights the three directional maps. Style sums use CS:S LDR or integer HDR lightmap conversion before filtering. Exposure and tone mapping stay local to the editor.";
pub const PROP_POLICY: &str = "Selected-skin VertexLitGeneric. Opaque props without a base texture use white. Declared textures are required. Opaque and cutout materials use linear repeat filtering at mip 0. Cutouts use the checked byte cutoff. Translucent props use nearest base alpha at mip 0 with clamp or repeat and blend whole sections back to front without depth writes. VHV alpha does not set opacity. Decoded vertex radiance interpolates before diffuse and shared EV, safe Reinhard and one sRGB output; no VHV style decomposition. Double-sided editor inspection retains final triangles in diagnostic views; FACE luxel density and smoothing groups do not apply. Native culling, composed cutout appearance, gamma and adaptation parity are not established.";

pub type Transform = [[f32; 3]; 2];
pub(super) fn gpu_bytes<'a>(
    materials: impl Iterator<Item = &'a Option<Arc<Material>>>,
    channel: crate::LightingChannel,
) -> Result<usize, String> {
    materials.flatten().try_fold(0usize, |total, material| {
        total
            .checked_add(material.gpu_bytes(channel)?)
            .ok_or_else(|| "Compiled material GPU byte count overflow".to_owned())
    })
}

enum TextureMode {
    Diffuse,
    Detail { tint: [f32; 3], factor: f32 },
    Alpha,
    Normal { ssbump: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Single,
    Detail,
    VertexTransition,
    TwoTextureBlend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalEncoding {
    Tangent,
    SsBump,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialLighting {
    Unlit,
    Lightmap { directional: bool },
    Vertex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    Opaque,
    AlphaTest,
    Translucent,
}

impl Coverage {
    pub(crate) fn nearest_base(self, lighting: MaterialLighting) -> bool {
        match self {
            Self::Opaque => false,
            Self::AlphaTest => lighting != MaterialLighting::Vertex,
            Self::Translucent => true,
        }
    }
}

#[derive(Debug)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 4]>,
    pub clamp: [bool; 2],
}

impl Texture {
    pub fn decoded_bytes(&self) -> usize {
        self.pixels.len() * std::mem::size_of::<[f32; 4]>()
    }
}

#[derive(Debug)]
pub struct NormalTexture {
    pub texture: Arc<Texture>,
    pub encoding: NormalEncoding,
}

#[derive(Debug)]
pub(crate) struct Reflection {
    ldr: Vtf,
    hdr: Option<Vtf>,
    pub parameters: [f32; 4],
    pub hdr_peak: [f32; 3],
}

impl Reflection {
    fn textures(&self) -> impl Iterator<Item = &Vtf> {
        std::iter::once(&self.ldr).chain(&self.hdr)
    }

    pub(crate) fn cube(&self, channel: crate::LightingChannel) -> Result<&Vtf, String> {
        match channel {
            crate::LightingChannel::Ldr => Ok(&self.ldr),
            crate::LightingChannel::Hdr => self
                .hdr
                .as_ref()
                .ok_or_else(|| "Missing packed HDR reflection".into()),
        }
    }
}

#[derive(Debug)]
pub struct Material {
    pub name: String,
    pub kind: Kind,
    pub diffuse: [Option<Arc<Texture>>; 2],
    pub normals: [Option<NormalTexture>; 2],
    pub(crate) reflection: Option<Box<Reflection>>,
    pub diffuse_transform: [Transform; 2],
    pub normal_transform: [Transform; 2],
    pub color: [f32; 3],
    pub detail_alpha_mask: bool,
    pub lighting: MaterialLighting,
    pub coverage: Coverage,
    pub alpha_test_reference: f32,
    pub nocull: bool,
}

impl Material {
    fn image_bytes(&self) -> usize {
        self.diffuse
            .iter()
            .flatten()
            .map(|t| t.decoded_bytes())
            .sum::<usize>()
            + self
                .normals
                .iter()
                .flatten()
                .map(|n| n.texture.decoded_bytes())
                .sum::<usize>()
    }

    pub fn decoded_bytes(&self) -> usize {
        self.image_bytes()
            + self.reflection.as_ref().map_or(0, |reflection| {
                reflection.textures().map(Vtf::encoded_size).sum()
            })
    }

    pub fn gpu_bytes(&self, channel: crate::LightingChannel) -> Result<usize, String> {
        let cube = self
            .reflection
            .as_ref()
            .map(|reflection| reflection.cube(channel))
            .transpose()?;
        Ok(self.image_bytes()
            + crate::gpu::GPU_MATERIAL_OVERHEAD
            + cube.map_or(0, environment::gpu_bytes))
    }
}

#[derive(Debug)]
pub struct Budget {
    pub max_asset_bytes: usize,
    pub max_texture_axis: u32,
    pub max_decoded_bytes: usize,
    pub decoded_bytes: usize,
}

pub fn load(
    reference: &super::MaterialReference,
    include_hdr: bool,
    pak: &PakArchive,
    read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
    control: &mut dyn FnMut() -> Result<(), String>,
    budget: &mut Budget,
) -> Result<Material, String> {
    let initial = budget.decoded_bytes;
    let result = load_inner(reference, include_hdr, pak, read, control, budget);
    if result.is_err() {
        budget.decoded_bytes = initial;
    }
    result.map_err(|error| format!("Baked material {}: {error}", reference.name))
}

/// The resolved material must have passed the compiler's static-prop receiver admission.
pub fn load_static_prop_resolved(
    name: &str,
    material: &vmt::Material,
    pak: &PakArchive,
    read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
    control: &mut dyn FnMut() -> Result<(), String>,
    budget: &mut Budget,
) -> Result<Material, String> {
    let initial = budget.decoded_bytes;
    let result = load_static_prop_inner(name, material, pak, read, control, budget);
    if result.is_err() {
        budget.decoded_bytes = initial;
    }
    result.map_err(|error| format!("Baked prop material {name}: {error}"))
}

fn load_static_prop_inner(
    name: &str,
    material: &vmt::Material,
    pak: &PakArchive,
    read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
    control: &mut dyn FnMut() -> Result<(), String>,
    budget: &mut Budget,
) -> Result<Material, String> {
    control()?;
    source_formats::gamefs::asset_relative(name).map_err(|error| error.to_string())?;
    if material.shader != "vertexlitgeneric" || !material.blocks.is_empty() {
        return Err("Compiled prop diffuse requires admitted plain VertexLitGeneric".into());
    }
    let (coverage, alpha_test_reference) = alpha_coverage(material)?;
    let diffuse = match material.get("$basetexture") {
        Some(texture) => {
            let mode = if coverage.nearest_base(MaterialLighting::Vertex) {
                TextureMode::Alpha
            } else {
                TextureMode::Diffuse
            };
            Some(load_texture(texture, mode, pak, read, control, budget)?.0)
        }
        None if coverage == Coverage::Opaque => None,
        None => return Err("Compiled prop alpha requires a base texture".into()),
    };
    let transform = transform(material.get("$basetexturetransform"))?;
    control()?;
    Ok(Material {
        name: name.to_ascii_lowercase(),
        kind: Kind::Single,
        diffuse: [diffuse, None],
        normals: [None, None],
        reflection: None,
        diffuse_transform: [transform; 2],
        normal_transform: [transform; 2],
        color: [1.0; 3],
        detail_alpha_mask: false,
        lighting: MaterialLighting::Vertex,
        coverage,
        alpha_test_reference,
        nocull: material
            .get("$nocull")
            .and_then(|value| value.trim().parse::<f64>().ok())
            == Some(1.0),
    })
}

fn load_inner(
    reference: &super::MaterialReference,
    include_hdr: bool,
    pak: &PakArchive,
    read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
    control: &mut dyn FnMut() -> Result<(), String>,
    budget: &mut Budget,
) -> Result<Material, String> {
    control()?;
    let name = &reference.name;
    let directional = reference.directional;
    let lightmapped = reference.lightmapped;
    source_formats::gamefs::asset_relative(name).map_err(|error| error.to_string())?;
    let maximum = budget.max_asset_bytes;
    let material = vmt::Material::load_with_reader(&vmt::material_path(name), &mut |path| {
        read_asset(path, pak, read, control, maximum)
    })
    .map_err(|error| error.to_string())?
    .ok_or("Compiled material was not found in the owned PAK or original sources")?;
    let unlit = material.shader == "unlitgeneric";
    let kind = match material.shader.as_str() {
        "lightmappedgeneric"
            if material.get("$basetexture2").is_some() || material.get("$bumpmap2").is_some() =>
        {
            Kind::VertexTransition
        }
        "lightmappedgeneric" if material.get("$detail").is_some() => Kind::Detail,
        "lightmappedgeneric" | "unlitgeneric" => Kind::Single,
        "worldvertextransition" => Kind::VertexTransition,
        "worldtwotextureblend" => Kind::TwoTextureBlend,
        _ => {
            return Err(format!(
                "Shader {} is outside the static lightmapped matrix",
                material.shader
            ));
        }
    };
    let (coverage, alpha_test_reference) = validate_parameters(&material, kind)?;
    if unlit && (lightmapped || directional) || !unlit && !lightmapped {
        return Err(
            "Compiled lightmap availability and resolved unlit/lit material policy disagree".into(),
        );
    }
    if !unlit && !material.compile_semantics().lit() {
        return Err("Sky, hidden and no-light faces do not have baked diffuse lighting".into());
    }
    let suppressed = flag(&material, "$nodiffusebumplighting")?;
    let primary_normal = material.get("$bumpmap");
    if directional != (primary_normal.is_some() && !suppressed) {
        return Err("Compiled BUMPLIGHT and resolved primary normal policy disagree".into());
    }
    let primary = material
        .primary_base_texture()?
        .ok_or("Static lit material requires an actual diffuse texture")?;
    let mut diffuse = [None, None];
    diffuse[0] = Some(
        load_texture(
            primary,
            if coverage == Coverage::Opaque {
                TextureMode::Diffuse
            } else {
                TextureMode::Alpha
            },
            pak,
            read,
            control,
            budget,
        )?
        .0,
    );
    let base_transform = transform(material.get("$basetexturetransform"))?;
    let mut diffuse_transform = [base_transform; 2];
    if kind == Kind::VertexTransition {
        if let Some(secondary) = material.get("$basetexture2") {
            diffuse[1] =
                Some(load_texture(secondary, TextureMode::Diffuse, pak, read, control, budget)?.0);
        } else if material.shader == "worldvertextransition" {
            return Err("WorldVertexTransition requires $basetexture2".into());
        }
    } else if let Some(detail) = material.get("$detail") {
        let (mode, scale) = if kind == Kind::Detail {
            let params = detail::Declaration::parameters(&material)?;
            (
                TextureMode::Detail {
                    tint: params.tint,
                    factor: params.factor,
                },
                params.scale,
            )
        } else {
            let scale = scalar(&material, "$detailscale", vmt::DEFAULT_DETAIL_SCALE)?;
            if scale == 0.0 {
                return Err("WorldTwoTextureBlend requires nonzero $detailscale".into());
            }
            (TextureMode::Diffuse, scale)
        };
        diffuse[1] = Some(load_texture(detail, mode, pak, read, control, budget)?.0);
        diffuse_transform[1] = base_transform.map(|row| row.map(|value| value * scale));
    }
    let mut normals = [None, None];
    let bump_transform = transform(material.get("$bumptransform"))?;
    let normal_transform = if kind == Kind::TwoTextureBlend && diffuse[1].is_some() {
        [diffuse_transform[1]; 2]
    } else if kind == Kind::TwoTextureBlend {
        [bump_transform; 2]
    } else {
        [base_transform, bump_transform]
    };
    let ssbump = flag(&material, "$ssbump")?;
    if directional {
        let primary = primary_normal.ok_or("Directional material requires $bumpmap")?;
        let (texture, encoding) = load_texture(
            primary,
            TextureMode::Normal { ssbump },
            pak,
            read,
            control,
            budget,
        )?;
        normals[0] = Some(NormalTexture { texture, encoding });
        if let Some(secondary) = material.get("$bumpmap2") {
            let (texture, encoding) = load_texture(
                secondary,
                TextureMode::Normal { ssbump },
                pak,
                read,
                control,
                budget,
            )?;
            if Some(encoding) != normals[0].as_ref().map(|normal| normal.encoding) {
                return Err("Primary and secondary normals require the same encoding".into());
            }
            normals[1] = Some(NormalTexture { texture, encoding });
        }
    }
    let first = color(&material, "$color")?;
    let second = color(&material, "$color2")?;
    let color = std::array::from_fn(|index| first[index] * second[index]);
    if color.iter().any(|value| !value.is_finite()) {
        return Err("Static colour modulation overflowed".into());
    }
    control()?;
    let material = Material {
        name: name.to_ascii_lowercase(),
        kind,
        diffuse,
        reflection: load_reflection(&material, include_hdr, pak, read, control, budget)?
            .map(Box::new),
        normals,
        diffuse_transform,
        normal_transform,
        color,
        detail_alpha_mask: flag(&material, "$detail_alpha_mask_base_texture")?,
        lighting: if unlit {
            MaterialLighting::Unlit
        } else {
            MaterialLighting::Lightmap { directional }
        },
        coverage,
        alpha_test_reference,
        nocull: false,
    };
    validate_directional_inputs_controlled(&material, control)?;
    Ok(material)
}

fn load_reflection(
    material: &vmt::Material,
    include_hdr: bool,
    pak: &PakArchive,
    read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
    control: &mut dyn FnMut() -> Result<(), String>,
    budget: &mut Budget,
) -> Result<Option<Reflection>, String> {
    let Some(reference) = material
        .get("$envmap")
        .filter(|value| !value.eq_ignore_ascii_case("env_cubemap"))
    else {
        return Ok(None);
    };
    for (key, value) in &material.params {
        match key.as_str() {
            "$envmap" | "$envmaptint" => {}
            "$envmapframe" | "$envmapcontrast" if value.trim().parse::<f32>() == Ok(0.0) => {}
            "$envmapsaturation" if value.trim().parse::<f32>() == Ok(1.0) => {}
            "$basealphaenvmapmask"
            | "$normalmapalphaenvmapmask"
            | "$basetexturenoenvmap"
            | "$basetexture2noenvmap"
            | "$ssbump"
            | "$nodiffusebumplighting"
                if !flag(material, key)? => {}
            _ if key.contains("envmap") || key == "$ssbump" || key == "$nodiffusebumplighting" => {
                return Err(format!("Baked reflection preview excludes {key}"));
            }
            _ => {}
        }
    }
    let ([r, g, b], fresnel) = environment::reflection_parameters(material)?;
    let mut load = |hdr| {
        let path = vmt::cubemap_path(reference, hdr).map_err(|error| error.to_string())?;
        let bytes = read_asset(&path, pak, read, control, budget.max_asset_bytes)
            .map_err(|error| format!("{path}: {error}"))?
            .ok_or_else(|| format!("Missing reflection {path}"))?;
        budget.decoded_bytes = budget
            .decoded_bytes
            .checked_add(bytes.len())
            .filter(|&total| total <= budget.max_decoded_bytes)
            .ok_or("Reflections exceed the material working budget")?;
        let cube = Vtf::parse(bytes).map_err(|error| format!("{path}: {error}"))?;
        environment::validate_cube(&cube, hdr).map_err(|error| format!("{path}: {error}"))?;
        Ok::<_, String>(cube)
    };
    let ldr = load(false)?;
    let hdr = include_hdr.then(|| load(true)).transpose()?;
    let mut hdr_peak = [0.0_f32; 3];
    if let Some(cube) = &hdr {
        if (ldr.width, ldr.mip_count) != (cube.width, cube.mip_count) {
            return Err(format!(
                "LDR and HDR cubemap layouts differ for {reference}"
            ));
        }
        for mip in 0..cube.mip_count {
            for face in 0..6 {
                control()?;
                let bytes = cube
                    .image_data(mip, 0, face)
                    .map_err(|error| error.to_string())?;
                for pixel in bytes.as_chunks::<8>().0 {
                    for (peak, value) in hdr_peak.iter_mut().zip(pixel.as_chunks::<2>().0) {
                        let value = half::f16::from_le_bytes(*value).to_f32();
                        if !value.is_finite() || value < 0.0 {
                            return Err("HDR reflection has negative or nonfinite radiance".into());
                        }
                        *peak = peak.max(value);
                    }
                }
            }
        }
    }
    Ok(Some(Reflection {
        ldr,
        hdr,
        parameters: [r, g, b, fresnel],
        hdr_peak,
    }))
}

pub fn read_asset(
    path: &str,
    pak: &PakArchive,
    read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
    control: &mut dyn FnMut() -> Result<(), String>,
    maximum: usize,
) -> io::Result<Option<Vec<u8>>> {
    control().map_err(io::Error::other)?;
    let path = source_formats::gamefs::asset_relative(path)?;
    let mut matching = pak
        .entries
        .iter()
        .filter(|entry| entry.name.eq_ignore_ascii_case(&path));
    let entry = matching.next();
    if matching.next().is_some() {
        return Err(io::Error::other(format!(
            "Ambiguous compiled PAK asset {path}"
        )));
    }
    let bytes = match entry {
        Some(entry) => {
            if entry.data.len() > maximum {
                return Err(io::Error::other(format!(
                    "PAK asset {path} exceeds the asset working budget"
                )));
            }
            Some(entry.data.clone())
        }
        None => read(&path)?,
    };
    if bytes.as_ref().is_some_and(|bytes| bytes.len() > maximum) {
        return Err(io::Error::other(format!(
            "Asset {path} exceeds the asset working budget"
        )));
    }
    control().map_err(io::Error::other)?;
    Ok(bytes)
}

fn flag(material: &vmt::Material, key: &str) -> Result<bool, String> {
    match material.get(key).map(str::trim) {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        _ => Err(format!("Static {key} requires literal 0 or 1")),
    }
}

fn scalar(material: &vmt::Material, key: &str, default: f32) -> Result<f32, String> {
    let value = material
        .get(key)
        .map(str::parse::<f32>)
        .transpose()
        .map_err(|_| format!("Invalid static {key}"))?
        .unwrap_or(default);
    if !value.is_finite() || value.abs() > 1024.0 {
        return Err(format!("Static {key} must be finite and within ±1024"));
    }
    Ok(value)
}

fn color(material: &vmt::Material, key: &str) -> Result<[f32; 3], String> {
    let Some(value) = material.get(key) else {
        return Ok([1.0; 3]);
    };
    let value = value.trim();
    let integer = value.starts_with('{') && value.ends_with('}');
    let body = if integer || value.starts_with('[') && value.ends_with(']') {
        &value[1..value.len() - 1]
    } else {
        value
    };
    let values = body
        .split_whitespace()
        .map(str::parse::<f32>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| format!("Invalid static {key} colour"))?;
    let values: [f32; 3] = values
        .try_into()
        .map_err(|_| format!("Static {key} requires three colour components"))?;
    let values = values.map(|value| if integer { value / 255.0 } else { value });
    if values
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0 || *value > 1024.0)
    {
        return Err(format!(
            "Static {key} colour components must be finite and within 0..1024"
        ));
    }
    Ok(values)
}

fn validate_parameters(material: &vmt::Material, kind: Kind) -> Result<(Coverage, f32), String> {
    if !material.blocks.is_empty() {
        return Err(
            "Proxies, conditional fallbacks and nested effect blocks are outside the static matrix"
                .into(),
        );
    }
    if ["$alphatest", "$translucent"]
        .iter()
        .any(|key| material.get(key).is_some_and(|value| value.trim() != "0"))
    {
        return alpha_parameters(material, kind);
    }
    for (key, value) in &material.params {
        if material.shader == "unlitgeneric"
            && (key.starts_with("$bump")
                || key.starts_with("$ssbump")
                || key.starts_with("$normal")
                || key == "$nodiffusebumplighting")
        {
            return Err(format!(
                "UnlitGeneric static diffuse excludes normal input {key}"
            ));
        }
        if key.starts_with('%')
            || key.starts_with("$envmap")
            || matches!(
                key.as_str(),
                "$surfaceprop"
                    | "$surfaceprop2"
                    | "$reflectivity"
                    | "$nodecal"
                    | "$fresnelreflection"
                    | "$nolod"
                    | "$basetexture"
                    | "$albedo"
                    | "$basetexturetransform"
                    | "$bumpmap"
                    | "$bumptransform"
                    | "$nodiffusebumplighting"
                    | "$color"
                    | "$color2"
                    | "$normalmapalphaenvmapmask"
                    | "$basealphaenvmapmask"
                    | "$basetexturenoenvmap"
                    | "$basetexture2noenvmap"
            )
        {
            continue;
        }
        match key.as_str() {
            "$basetexture2" | "$bumpmap2" if kind == Kind::VertexTransition => {}
            "$ssbump" if kind != Kind::TwoTextureBlend => {
                flag(material, key)?;
            }
            "$detail" | "$detailscale" | "$detail_alpha_mask_base_texture"
                if kind == Kind::TwoTextureBlend => {}
            "$detail" | "$detailscale" | "$detailblendmode" | "$detailblendfactor"
            | "$detailtint"
                if kind == Kind::Detail => {}
            "$frame" | "$bumpframe" | "$bumpframe2" | "$detailframe" if value.trim() == "0" => {}
            "$alpha" | "$alpha2" if value.trim() == "1" => {}
            "$translucent" | "$alphatest" | "$additive" | "$selfillum" | "$vertexcolor"
            | "$vertexalpha"
                if value.trim() == "0" => {}
            _ => return Err(format!("Unsupported static material parameter {key}")),
        }
    }
    if material.get("$bumpmap2").is_some() && material.get("$bumpmap").is_none() {
        return Err("A secondary-only normal has no compiled directional maps".into());
    }
    if kind == Kind::TwoTextureBlend
        && flag(material, "$detail_alpha_mask_base_texture")?
        && material.get("$detail").is_none()
    {
        return Err("Detail alpha masking requires an actual $detail texture".into());
    }
    Ok((Coverage::Opaque, 0.5))
}

fn alpha_value(material: &vmt::Material, key: &str, default: f64) -> Result<f64, String> {
    let value = material
        .get(key)
        .map(|value| value.trim().parse::<f64>())
        .transpose()
        .map_err(|_| format!("Invalid static alpha material parameter {key}"))?
        .unwrap_or(default);
    if !value.is_finite() {
        return Err(format!(
            "Static alpha material parameter {key} must be finite"
        ));
    }
    Ok(value)
}

fn alpha_parameters(material: &vmt::Material, kind: Kind) -> Result<(Coverage, f32), String> {
    if material.shader != "lightmappedgeneric" || kind != Kind::Single {
        return Err("Compiled face alpha requires plain single-texture LightmappedGeneric".into());
    }
    for (key, _) in &material.params {
        if !matches!(
            key.as_str(),
            "$basetexture"
                | "$basetexturetransform"
                | "$alphatest"
                | "$alphatestreference"
                | "$translucent"
                | "$alpha"
                | "$frame"
                | "$surfaceprop"
                | "$surfaceprop2"
                | "%keywords"
                | "%tooltexture"
        ) {
            return Err(format!("Unsupported static alpha material parameter {key}"));
        }
    }
    alpha_coverage(material)
}

fn alpha_coverage(material: &vmt::Material) -> Result<(Coverage, f32), String> {
    let alpha_test = alpha_value(material, "$alphatest", 0.0)?;
    let translucent = alpha_value(material, "$translucent", 0.0)?;
    if alpha_value(material, "$alpha", 1.0)? != 1.0 || alpha_value(material, "$frame", 0.0)? != 0.0
    {
        return Err("Compiled alpha requires alpha one and frame zero".into());
    }
    match (alpha_test, translucent, material.get("$alphatestreference")) {
        (0.0, 0.0, None) if material.shader == "vertexlitgeneric" => Ok((Coverage::Opaque, 0.5)),
        (1.0, 0.0, _) => {
            let minimum = material.alpha_test_reference_byte()?;
            Ok((Coverage::AlphaTest, f32::from(minimum) / f32::from(u8::MAX)))
        }
        (0.0, 1.0, None) => Ok((Coverage::Translucent, 0.5)),
        _ => Err("Use either cutout or translucent coverage. Only cutouts accept an alpha-test reference".into()),
    }
}

fn load_texture(
    name: &str,
    mode: TextureMode,
    pak: &PakArchive,
    read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
    control: &mut dyn FnMut() -> Result<(), String>,
    budget: &mut Budget,
) -> Result<(Arc<Texture>, NormalEncoding), String> {
    let (normal, ssbump, alpha) = match mode {
        TextureMode::Diffuse | TextureMode::Detail { .. } => (false, false, false),
        TextureMode::Alpha => (false, false, true),
        TextureMode::Normal { ssbump } => (true, ssbump, false),
    };
    if name.trim().is_empty() {
        return Err("A declared static texture path is blank".into());
    }
    source_formats::gamefs::asset_relative(name.trim()).map_err(|error| error.to_string())?;
    let path = vmt::texture_path(name);
    let bytes = read_asset(&path, pak, read, control, budget.max_asset_bytes)
        .map_err(|error| format!("{path}: {error}"))?
        .ok_or_else(|| format!("Required compiled texture {path} was not found"))?;
    let source_bytes = bytes.len();
    let texture =
        source_formats::vtf::Vtf::parse(bytes).map_err(|error| format!("{path}: {error}"))?;
    if matches!(mode, TextureMode::Detail { .. }) {
        detail::validate_texture(&texture, budget.max_texture_axis)?;
    } else {
        crate::normal_maps::validate_static_texture(&texture, budget.max_texture_axis)?;
    }
    if alpha {
        texture
            .validate_native_mips()
            .map_err(|error| format!("{path}: {error}"))?;
    }
    const UNSUPPORTED_FLAGS: u32 = 0x2201_c80d;
    const ALPHA_ADDRESS_FLAGS: u32 = 0x0000_000d;
    let unsupported = if alpha {
        UNSUPPORTED_FLAGS & !ALPHA_ADDRESS_FLAGS
    } else {
        UNSUPPORTED_FLAGS
    };
    if texture.flags & unsupported != 0 || normal && texture.flags & 0x40 != 0 {
        return Err(format!(
            "{path}: clamp, point, border, procedural, environment, render-target or sRGB-normal texture flags are outside the static matrix"
        ));
    }
    let encoded_ssbump = texture.flags & source_formats::vtf::FLAG_SSBUMP != 0;
    if !normal && encoded_ssbump {
        return Err(format!("{path}: SSBump cannot serve as a diffuse texture"));
    }
    if normal && encoded_ssbump && !ssbump {
        return Err(format!(
            "{path}: SSBump texture requires an explicit $ssbump 1 material declaration"
        ));
    }
    let encoding = if ssbump {
        NormalEncoding::SsBump
    } else {
        NormalEncoding::Tangent
    };
    let count = (texture.width as usize)
        .checked_mul(texture.height as usize)
        .ok_or("Texture pixel count overflow")?;
    let decoded = count
        .checked_mul(std::mem::size_of::<[f32; 4]>())
        .ok_or("Texture memory overflow")?;
    let temporary = count
        .checked_mul(8)
        .and_then(|bytes| bytes.checked_add(source_bytes))
        .ok_or("Texture working memory overflow")?;
    let total = budget
        .decoded_bytes
        .checked_add(decoded)
        .ok_or("Texture decoded budget overflow")?;
    if total
        .checked_add(temporary)
        .is_none_or(|peak| peak > budget.max_decoded_bytes)
    {
        return Err(format!(
            "{path}: decoded textures and temporary decoder exceed the material working budget"
        ));
    }
    control()?;
    let mut pixels = if normal {
        decode_normals(&texture, encoding)?
    } else if let TextureMode::Detail { tint, factor } = mode {
        let mut gains = linear_sampler_components(&texture)?;
        for pixel in &mut gains {
            for (value, tint) in pixel.iter_mut().zip(tint) {
                *value = 1.0 + (2.0 * *value * tint - 1.0) * factor;
            }
        }
        gains
    } else {
        decode_diffuse(&texture)?
    };
    if alpha {
        let image = texture
            .decode_rgba8(0, 0, 0)
            .map_err(|error| error.to_string())?;
        if image.pixels.len() != count * 4 {
            return Err(format!("{path}: decoded alpha dimensions disagree"));
        }
        for (index, (pixel, rgba)) in pixels
            .iter_mut()
            .zip(image.pixels.as_chunks::<4>().0)
            .enumerate()
        {
            if index % 1024 == 0 {
                control()?;
            }
            pixel[3] = f32::from(rgba[3]) / f32::from(u8::MAX);
        }
    }
    if pixels.len() != count {
        return Err(format!("{path}: decoded texture dimensions disagree"));
    }
    if pixels.iter().any(|pixel| {
        pixel.iter().any(|value| !value.is_finite())
            || !normal
                && (pixel[..3].iter().any(|value| *value < 0.0) || !(0.0..=1.0).contains(&pixel[3]))
    }) {
        return Err(format!(
            "{path}: texture contains invalid linear components or alpha outside 0..1"
        ));
    }
    control()?;
    budget.decoded_bytes = total;
    Ok((
        Arc::new(Texture {
            width: texture.width,
            height: texture.height,
            pixels,
            clamp: [texture.flags & 0x4 != 0, texture.flags & 0x8 != 0],
        }),
        encoding,
    ))
}

fn decode_diffuse(texture: &source_formats::vtf::Vtf) -> Result<Vec<[f32; 4]>, String> {
    match texture.format {
        ImageFormat::Uv88 | ImageFormat::Uvwq8888 | ImageFormat::Uvlx8888 => {
            Err("Signed/DUDV textures cannot serve as diffuse colour".into())
        }
        ImageFormat::Rgba16161616F | ImageFormat::Rgba16161616 => {
            linear_sampler_components(texture)
        }
        _ => {
            let image = texture
                .decode_rgba8(0, 0, 0)
                .map_err(|error| error.to_string())?;
            Ok(image
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| {
                    [
                        srgb_to_linear(f32::from(pixel[0]) / 255.0),
                        srgb_to_linear(f32::from(pixel[1]) / 255.0),
                        srgb_to_linear(f32::from(pixel[2]) / 255.0),
                        f32::from(pixel[3]) / 255.0,
                    ]
                })
                .collect())
        }
    }
}

fn decode_normals(
    texture: &source_formats::vtf::Vtf,
    encoding: NormalEncoding,
) -> Result<Vec<[f32; 4]>, String> {
    let mut pixels = linear_sampler_components(texture)?;
    for value in &mut pixels {
        if encoding == NormalEncoding::Tangent {
            for component in &mut value[..3] {
                *component = *component * 2.0 - 1.0;
            }
        } else if value[..3].iter().any(|value| *value < 0.0) {
            return Err("SSBump coefficients must be nonnegative".into());
        }
    }
    Ok(pixels)
}

fn linear_sampler_components(texture: &source_formats::vtf::Vtf) -> Result<Vec<[f32; 4]>, String> {
    let bytes = texture
        .image_data(0, 0, 0)
        .map_err(|error| error.to_string())?;
    let pixels = match texture.format {
        ImageFormat::Uv88 => bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pixel| {
                [
                    signed_component(pixel[0]),
                    signed_component(pixel[1]),
                    1.0,
                    1.0,
                ]
            })
            .collect(),
        ImageFormat::Uvwq8888 => bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel.map(signed_component))
            .collect(),
        ImageFormat::Uvlx8888 => bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| {
                [
                    signed_component(pixel[0]),
                    signed_component(pixel[1]),
                    f32::from(pixel[2]) / 255.0,
                    1.0,
                ]
            })
            .collect(),
        ImageFormat::Rgba16161616F | ImageFormat::Rgba16161616 => bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|pixel| {
                std::array::from_fn(|index| {
                    let bits = u16::from_le_bytes([pixel[index * 2], pixel[index * 2 + 1]]);
                    if texture.format == ImageFormat::Rgba16161616F {
                        half::f16::from_bits(bits).to_f32()
                    } else {
                        f32::from(bits) / 65535.0
                    }
                })
            })
            .collect(),
        ImageFormat::Rgb888
        | ImageFormat::Bgr888
        | ImageFormat::Rgba8888
        | ImageFormat::Bgra8888
        | ImageFormat::Abgr8888
        | ImageFormat::Argb8888
        | ImageFormat::Bgrx8888
        | ImageFormat::Rgb565
        | ImageFormat::Bgr565
        | ImageFormat::Bgrx5551
        | ImageFormat::Bgra4444
        | ImageFormat::Bgra5551
        | ImageFormat::Dxt1
        | ImageFormat::Dxt3
        | ImageFormat::Dxt5
        | ImageFormat::Dxt1OneBitAlpha => {
            let image = texture
                .decode_rgba8(0, 0, 0)
                .map_err(|error| error.to_string())?;
            image
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| pixel.map(|value| f32::from(value) / 255.0))
                .collect()
        }
        _ => {
            return Err(format!(
                "Normal encoding {:?} does not provide a declared three-component static normal input",
                texture.format
            ));
        }
    };
    Ok(pixels)
}

fn signed_component(value: u8) -> f32 {
    (f32::from(value as i8) / 127.0).max(-1.0)
}

pub(super) fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn directional_weights(normal: [f32; 3], encoding: NormalEncoding) -> Result<[f32; 3], String> {
    if normal.iter().any(|value| !value.is_finite()) {
        return Err("Directional normal components must be finite".into());
    }
    if encoding == NormalEncoding::SsBump {
        if normal.iter().any(|value| *value < 0.0) {
            return Err("SSBump coefficients must be nonnegative".into());
        }
        return Ok(normal);
    }
    let normal = glam::Vec3::from_array(normal);
    let weights = normals::basis().map(|basis| normal.dot(basis.as_vec3()).clamp(0.0, 1.0).powi(2));
    let sum: f32 = weights.iter().sum();
    if !sum.is_finite() || sum <= 0.0 {
        return Err("Filtered tangent normal has no positive directional projection".into());
    }
    Ok(weights.map(|value| value / sum))
}
