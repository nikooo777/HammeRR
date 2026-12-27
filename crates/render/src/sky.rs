use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_PAYLOAD: AtomicU64 = AtomicU64::new(1);

use source_formats::gamefs::GameFs;
use source_formats::vmt::{Material, texture_path};
use source_formats::vtf::Vtf;

mod hdr;
pub use hdr::{hdr_mip_bytes, validate_hdr_texture};

pub use crate::LightingChannel as Channel;

pub const HDR_POLICY: &str = "HammeRR sky-only preview: linear RGBA16F RGB, or RGBA16 UNORM RGB ×16; finite nonnegative radiance, opaque output; exposure 2^EV and per-channel Reinhard x/(1+x), then one sRGB target encoding. No game hardware mode, native tonemap/exposure adaptation, baked lighting, fog or material tint. Six direct static Sky materials only; no compressed HDR, Patch or LDR substitution. Source bounds: 128 lookups, 64 MiB aggregate, 1 MiB VMT, 16 MiB VTF, 4096 pixels/axis. One cached HDR family, 64 MiB encoded and 64 MiB GPU texture bytes per set (replacement can briefly retain old and new sets); temporary CPU source+parse copies at most 128 MiB plus one 16 MiB conversion buffer.";

pub const SUFFIXES: [&str; 6] = ["rt", "bk", "lf", "ft", "up", "dn"];
const MAX_TEXTURE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TEXTURE_SIZE: u32 = 4096;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Preview {
    pub background: bool,
    pub miniature: bool,
}

impl Preview {
    pub fn for_surface(self, sky: bool, sky3d_eligible: bool) -> Self {
        Self {
            background: self.background && sky,
            miniature: self.miniature && sky3d_eligible,
        }
    }

    pub fn active(self) -> bool {
        self.background || self.miniature
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShaderFamily {
    Sky,
    UnlitGeneric,
}

#[derive(Debug)]
pub struct Face {
    pub shader_family: Option<ShaderFamily>,
    pub no_fog: Option<bool>,
    pub hdr_texture: Option<Arc<Vtf>>,
    pub texture_path: Option<String>,
    pub source: Option<crate::icons::Source>,
    pub texture_source: Option<crate::icons::Source>,
    pub material: String,
    pub texture: Option<Vtf>,
    pub issue: Option<String>,
    pub transform: [f32; 4],
}

#[derive(Debug)]
pub struct Skybox {
    pub payload_id: u64,
    pub channel: Channel,
    pub name: String,
    pub faces: [Face; 6],
}

impl Skybox {
    pub fn fog_compatibility(&self) -> Result<(), String> {
        if !self.ready() {
            return Err("Requested 2D sky assets are unavailable alongside 3D sky fog".into());
        }
        for face in &self.faces {
            if face.shader_family != Some(ShaderFamily::Sky)
                && !(face.shader_family == Some(ShaderFamily::UnlitGeneric)
                    && face.no_fog == Some(true))
            {
                return Err(format!(
                    "2D sky material {} needs the Sky shader or explicit $nofog 1 for combined 3D sky fog",
                    face.material
                ));
            }
        }
        Ok(())
    }

    pub fn hdr(name: String, mut faces: [Face; 6]) -> Self {
        let mut checked = std::collections::HashMap::new();
        for face in &mut faces {
            if let Some(texture) = &face.hdr_texture {
                let result = checked
                    .entry(Arc::as_ptr(texture) as usize)
                    .or_insert_with(|| validate_hdr_texture(texture));
                if let Err(error) = result {
                    face.issue = Some(error.clone());
                    face.hdr_texture = None;
                }
            }
        }
        Self {
            payload_id: NEXT_PAYLOAD.fetch_add(1, Ordering::Relaxed),
            channel: Channel::Hdr,
            name,
            faces,
        }
    }
    pub fn load(fs: &GameFs, name: &str) -> Self {
        let name = name.trim().to_ascii_lowercase();
        Self {
            payload_id: NEXT_PAYLOAD.fetch_add(1, Ordering::Relaxed),
            channel: Channel::Ldr,
            faces: SUFFIXES.map(|suffix| Face::load(fs, &format!("skybox/{name}{suffix}"))),
            name,
        }
    }

    pub fn ready(&self) -> bool {
        self.faces.iter().all(|face| face.image().is_some())
    }

    pub fn summary(&self) -> String {
        if self.ready() {
            return format!(
                "{} · six {} faces ready",
                self.name,
                self.channel.name().to_ascii_uppercase()
            );
        }
        let issues = self
            .faces
            .iter()
            .zip(SUFFIXES)
            .filter_map(|(face, suffix)| {
                face.issue
                    .as_ref()
                    .map(|issue| format!("{suffix}: {issue}"))
            })
            .collect::<Vec<_>>();
        format!("{} · unavailable ({})", self.name, issues.join("; "))
    }
}

impl Face {
    pub fn image(&self) -> Option<&Vtf> {
        self.texture.as_ref().or(self.hdr_texture.as_deref())
    }
    pub fn hdr(
        texture: Option<Arc<Vtf>>,
        material: String,
        transform: Option<&str>,
        source: Option<crate::icons::Source>,
        texture_path: Option<String>,
        texture_source: Option<crate::icons::Source>,
        mut issue: Option<String>,
    ) -> Self {
        let transform = match texture_transform(transform) {
            Ok(value) => value,
            Err(error) => {
                issue.get_or_insert(error);
                [1.0, 1.0, 0.0, 0.0]
            }
        };
        Self {
            shader_family: Some(ShaderFamily::Sky),
            no_fog: None,
            hdr_texture: if issue.is_none() { texture } else { None },
            texture: None,
            material,
            transform,
            source,
            texture_path,
            texture_source,
            issue: issue.map(|error| error.chars().take(1024).collect()),
        }
    }
    fn load(fs: &GameFs, name: &str) -> Self {
        let result = load_texture(fs, name);
        let (texture, issue) = match result {
            Ok(loaded) => {
                return Self {
                    shader_family: Some(loaded.shader_family),
                    no_fog: loaded.no_fog,
                    hdr_texture: None,
                    texture_path: None,
                    source: None,
                    texture_source: None,
                    material: name.to_owned(),
                    texture: Some(loaded.texture),
                    issue: None,
                    transform: loaded.transform,
                };
            }
            Err(issue) => (None, Some(issue)),
        };
        Self {
            shader_family: None,
            no_fog: None,
            hdr_texture: None,
            texture_path: None,
            source: None,
            texture_source: None,
            material: name.to_owned(),
            texture,
            issue,
            transform: [1.0, 1.0, 0.0, 0.0],
        }
    }
}

struct LoadedTexture {
    texture: Vtf,
    transform: [f32; 4],
    shader_family: ShaderFamily,
    no_fog: Option<bool>,
}

fn load_texture(fs: &GameFs, name: &str) -> Result<LoadedTexture, String> {
    source_formats::gamefs::asset_relative(name).map_err(|error| error.to_string())?;
    let material = Material::load(fs, name)
        .map_err(|error| error.to_string())?
        .ok_or("missing material")?;
    if !matches!(material.shader.as_str(), "unlitgeneric" | "sky") {
        return Err(format!("unsupported shader {}", material.shader));
    }
    if !material.blocks.is_empty() {
        return Err("nested material effects or animation are unsupported".into());
    }
    for (key, _) in &material.params {
        if !matches!(
            key.as_str(),
            "$basetexture"
                | "$basetexturetransform"
                | "$hdrbasetexture"
                | "$hdrcompressedtexture"
                | "$hdrcompressedtexture0"
                | "$hdrcompressedtexture1"
                | "$hdrcompressedtexture2"
                | "$nofog"
                | "$ignorez"
                | "$surfaceprop"
                | "$surfaceprop2"
                | "$srgb"
                | "%tooltexture"
                | "%keywords"
        ) {
            return Err(format!("unsupported sky material parameter {key}"));
        }
    }
    let transform = texture_transform(material.get("$basetexturetransform"))?;
    let path = material
        .get("$basetexture")
        .filter(|value| !value.trim().is_empty())
        .ok_or("no LDR $basetexture")?;
    let bytes = fs
        .read_limited(&texture_path(path), MAX_TEXTURE_BYTES)
        .map_err(|error| error.to_string())?
        .ok_or("missing LDR texture")?;
    let texture = Vtf::parse(bytes).map_err(|error| error.to_string())?;
    if texture.format == source_formats::vtf::ImageFormat::Rgba16161616F {
        return Err("HDR-only base textures are unsupported".into());
    }
    if texture.frames != 1 || texture.faces != 1 || texture.depth != 1 {
        return Err("animated, cubemap or volume textures are unsupported".into());
    }
    if texture.width > MAX_TEXTURE_SIZE || texture.height > MAX_TEXTURE_SIZE {
        return Err(format!("texture exceeds {MAX_TEXTURE_SIZE} pixels"));
    }
    Ok(LoadedTexture {
        texture,
        transform,
        shader_family: if material.shader == "sky" {
            ShaderFamily::Sky
        } else {
            ShaderFamily::UnlitGeneric
        },
        no_fog: material.get("$nofog").and_then(|value| match value.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }),
    })
}

pub(crate) fn texture_transform(value: Option<&str>) -> Result<[f32; 4], String> {
    source_formats::vmt::texture_transform(
        value,
        source_formats::vmt::DuplicateOperations::LastWins,
    )
    .map_err(|error| match error {
        source_formats::vmt::TransformError::Syntax => "unsupported texture transform".into(),
        source_formats::vmt::TransformError::Duplicate => "duplicate texture transform".into(),
        source_formats::vmt::TransformError::Incomplete => "incomplete texture transform".into(),
        source_formats::vmt::TransformError::Invalid => "invalid texture transform".into(),
        source_formats::vmt::TransformError::Bounds => "invalid texture transform".into(),
        source_formats::vmt::TransformError::Rotation => {
            "rotated texture transforms are unsupported".into()
        }
    })
}
