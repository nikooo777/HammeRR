use source_formats::gamefs::{AssetOrigin, GameFs, asset_relative};
use source_formats::keyvalues;
use source_formats::vmt::{Material, texture_path};
use source_formats::vtf::{ImageFormat, ParticleSheet, Vtf};

use crate::icons::Blend;
use crate::materials::{MaterialInfo, validate_static_color_texture};
use crate::normal_maps::validate_static_texture;

use super::REFRACT_AMOUNT;

const MAX_PATH_BYTES: usize = 256;
const REQUIRED_FLAGS: [&str; 3] = ["$vertexcolor", "$vertexalpha", "$translucent"];
const ADDITIVE_FLAGS: [&str; 2] = ["$additive", "$nocull"];
const REFRACT_FLAGS: [&str; 4] = [
    "$forcerefract",
    "$bluramount",
    "$nofog",
    "$vertexcolormodulate",
];
const REFRACT_AXIS: u32 = 128;
const VTF_SRGB: u32 = 0x0040;
const VTF_NORMAL: u32 = 0x0080;
const VTF_NOLOD: u32 = 0x0200;
const VTF_EIGHT_BIT_ALPHA: u32 = 0x2000;
pub(super) const VERTICAL_SEQUENCE_FRAMES: u8 = 16;
const DIRECT_MATERIAL_REQUIRED: &str =
    "Requires one direct UnlitGeneric, SpriteCard or Refract block";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CardKind {
    MediumFire,
    SmallFire,
    Ember,
    VerticalSplash,
    Droplet,
}

#[derive(Clone, Copy)]
pub(super) struct CardTexture<'a> {
    pub(super) kind: CardKind,
    pub(super) sequences: &'a [u8],
}

struct SpriteCardProfile<'a> {
    texture: CardTexture<'a>,
    size: [u32; 2],
    texture_flags: u32,
    frames: u8,
    add_self: f32,
    overbright: f32,
}

#[derive(Debug)]
pub(crate) struct SpriteCard {
    pub(super) kind: CardKind,
    pub(crate) sheet: Option<ParticleSheet>,
    pub(crate) add_self: f32,
    pub(crate) overbright: f32,
}

#[derive(Debug)]
pub(crate) struct Appearance {
    pub(crate) material: MaterialInfo,
    pub(crate) blend: Blend,
    pub(crate) clamp_edges: bool,
    pub(crate) sprite_card: Option<SpriteCard>,
    pub(crate) refractive: bool,
}

impl Appearance {
    pub(super) fn load(
        fs: &GameFs,
        material: &str,
        card: Option<CardTexture<'_>>,
    ) -> Result<Self, String> {
        let profile = card.map(SpriteCardProfile::new).transpose()?;
        let path = material.to_owned();
        let mounted = fs
            .read_asset_limited(&path, crate::icons::MAX_MATERIAL_BYTES)
            .map_err(|error| format!("Particle material {path}: {error}"))?
            .ok_or_else(|| format!("Particle material {path} was not found"))?;
        let material_source = mounted_source(&path, &mounted.origin);
        let text = std::str::from_utf8(&mounted.data)
            .map_err(|error| format!("Particle material {material_source}: {error}"))?;
        let (material, blend) = parse_material(text, profile.as_ref())
            .map_err(|error| format!("Particle material {material_source}: {error}"))?;
        let refractive = material.shader == "refract";
        let texture_key = if refractive {
            "$normalmap"
        } else {
            "$basetexture"
        };
        let texture_name = material
            .get(texture_key)
            .ok_or_else(|| format!("Particle material {material_source} requires {texture_key}"))?;
        let texture_name = bounded_asset_name(texture_name).map_err(|error| {
            format!("Particle material {material_source} {texture_key}: {error}")
        })?;
        let texture_path = texture_path(&texture_name);
        if texture_path
            .rsplit('/')
            .next()
            .is_some_and(|filename| filename.starts_with("_rt_"))
        {
            return Err(format!(
                "Particle material {material_source} uses live render target {texture_path}"
            ));
        }
        let mounted = fs
            .read_asset_limited(&texture_path, crate::icons::MAX_TEXTURE_BYTES)
            .map_err(|error| format!("Particle texture {texture_path}: {error}"))?
            .ok_or_else(|| format!("Particle texture {texture_path} was not found"))?;
        let texture_source = mounted_source(&texture_path, &mounted.origin);
        let texture = Vtf::parse(mounted.data)
            .map_err(|error| format!("Particle texture {texture_source}: {error}"))?;
        let (maximum_axis, sprite_card) = match profile {
            Some(profile) => {
                let sprite_card = profile
                    .load_texture(&texture)
                    .map_err(|error| format!("Particle texture {texture_source}: {error}"))?;
                (profile.size[0], Some(sprite_card))
            }
            None => {
                if texture.has_particle_sheet() {
                    return Err(format!(
                        "Particle texture {texture_source} has an unsupported VTF sprite sheet"
                    ));
                }
                (crate::icons::MAX_AXIS, None)
            }
        };
        let sampling = if refractive {
            validate_refract_texture(&texture).map(|()| false)
        } else {
            validate_static_color_texture(&texture, maximum_axis, sprite_card.is_none())
        };
        let clamp_edges = sampling
            .and_then(|clamp_edges| {
                texture
                    .validate_native_mips()
                    .map(|()| clamp_edges)
                    .map_err(|error| error.to_string())
            })
            .map_err(|error| format!("Particle texture {texture_source}: {error}"))?;
        Ok(Self {
            material: MaterialInfo::from_resolved(
                &path,
                Some(&material),
                Some(texture),
                None,
                Some(texture_path),
            ),
            blend,
            clamp_edges,
            sprite_card,
            refractive,
        })
    }
}

fn parse_material(
    text: &str,
    profile: Option<&SpriteCardProfile<'_>>,
) -> Result<(Material, Blend), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let roots =
        keyvalues::parse_static_material_bounded(text, 2, 32).map_err(|error| error.to_string())?;
    let [root] = roots.as_slice() else {
        return Err(DIRECT_MATERIAL_REQUIRED.into());
    };
    let shader = root.key.to_ascii_lowercase();
    let children = root
        .children()
        .filter(|_| matches!(shader.as_str(), "unlitgeneric" | "spritecard" | "refract"))
        .ok_or(DIRECT_MATERIAL_REQUIRED)?;
    let sprite_card = shader == "spritecard";
    if sprite_card != profile.is_some() {
        return Err("Particle renderer and mounted material use different sprite profiles".into());
    }
    let refractive = shader == "refract";
    let texture_key = if refractive {
        "$normalmap"
    } else {
        "$basetexture"
    };
    let mut params = Vec::with_capacity(children.len());
    for node in children {
        let key = node.key.to_ascii_lowercase();
        let value = node
            .as_str()
            .ok_or("Particle material parameters must be scalar")?;
        let supported = match profile.map(|profile| profile.texture.kind) {
            Some(CardKind::MediumFire | CardKind::SmallFire) => matches!(
                key.as_str(),
                "$addself" | "$overbrightfactor" | "$depthblend"
            ),
            Some(CardKind::Ember) => {
                value == "1" && (REQUIRED_FLAGS.contains(&key.as_str()) || key == "$additive")
            }
            Some(CardKind::Droplet) => value == "1" && REQUIRED_FLAGS.contains(&key.as_str()),
            Some(CardKind::VerticalSplash) => matches!(
                key.as_str(),
                "$blendframes" | "$maxsize" | "$startfadesize" | "$endfadesize" | "$depthblend"
            ),
            None if refractive => {
                key == "$refractamount"
                    || value == "1"
                        && (REQUIRED_FLAGS.contains(&key.as_str())
                            || REFRACT_FLAGS.contains(&key.as_str()))
            }
            None => {
                value == "1"
                    && (REQUIRED_FLAGS.contains(&key.as_str())
                        || ADDITIVE_FLAGS.contains(&key.as_str()))
            }
        };
        if key != texture_key && !supported {
            return Err(format!(
                "Unsupported particle material parameter {}",
                key.chars().take(128).collect::<String>()
            ));
        }
        if params.iter().any(|(previous, _)| previous == &key) {
            return Err(format!("Duplicate particle material parameter {key}"));
        }
        params.push((key, value.to_owned()));
    }
    let material = Material {
        shader,
        params,
        blocks: Vec::new(),
    };
    let blend = if let Some(profile) = profile {
        profile.validate_material(&material)?
    } else if refractive {
        validate_refract_material(&material)?;
        Blend::Alpha
    } else {
        unlit_blend(&material)?
    };
    Ok((material, blend))
}

fn validate_refract_material(material: &Material) -> Result<(), String> {
    let amount = material
        .get("$refractamount")
        .and_then(|value| value.parse::<f32>().ok());
    if material.get("$normalmap").is_none()
        || amount != Some(REFRACT_AMOUNT)
        || REQUIRED_FLAGS
            .iter()
            .chain(REFRACT_FLAGS.iter())
            .any(|key| material.get(key).is_none())
    {
        return Err(format!(
            "Refract requires $normalmap, $refractamount {REFRACT_AMOUNT} and explicit 1 for $vertexcolor, $vertexalpha, $translucent, $forcerefract, $bluramount, $nofog and $vertexcolormodulate"
        ));
    }
    Ok(())
}

fn validate_refract_texture(texture: &Vtf) -> Result<(), String> {
    validate_static_texture(texture, REFRACT_AXIS)?;
    if [texture.width, texture.height] != [REFRACT_AXIS; 2]
        || texture.format != ImageFormat::Bgra8888
        || texture.flags != (VTF_NORMAL | VTF_NOLOD | VTF_EIGHT_BIT_ALPHA)
        || texture.first_frame != 0
    {
        return Err(format!(
            "Refract requires a {REFRACT_AXIS}×{REFRACT_AXIS} linear BGRA8888 normal with eight-bit alpha, NOLOD and repeat sampling"
        ));
    }
    Ok(())
}

fn unlit_blend(material: &Material) -> Result<Blend, String> {
    if material.get("$basetexture").is_none()
        || REQUIRED_FLAGS.iter().any(|key| material.get(key).is_none())
    {
        return Err(
            "Requires $basetexture and explicit 1 for $vertexcolor, $vertexalpha and $translucent"
                .into(),
        );
    }
    match (material.get("$additive"), material.get("$nocull")) {
        (None, None) => Ok(Blend::Alpha),
        (Some(_), Some(_)) => Ok(Blend::Additive),
        _ => Err("Particle additive materials require both $additive 1 and $nocull 1".into()),
    }
}

impl<'a> SpriteCardProfile<'a> {
    fn new(texture: CardTexture<'a>) -> Result<Self, String> {
        let (size, texture_flags, frames, add_self, overbright) =
            match (texture.kind, texture.sequences) {
                (CardKind::MediumFire, [0]) => {
                    ([1024, 512], VTF_SRGB | VTF_EIGHT_BIT_ALPHA, 18, 1.5, 1.5)
                }
                (CardKind::SmallFire, [1] | [2] | [1, 2] | [2, 1]) => {
                    ([2048, 128], VTF_EIGHT_BIT_ALPHA, 16, 0.75, 3.5)
                }
                (CardKind::VerticalSplash, [0]) => (
                    [512, 256],
                    VTF_EIGHT_BIT_ALPHA,
                    VERTICAL_SEQUENCE_FRAMES,
                    0.0,
                    1.0,
                ),
                (CardKind::Ember, []) => ([256, 256], VTF_SRGB | VTF_EIGHT_BIT_ALPHA, 0, 0.0, 1.0),
                (CardKind::Droplet, []) => {
                    ([128, 128], VTF_SRGB | VTF_EIGHT_BIT_ALPHA, 0, 0.0, 1.0)
                }
                _ => return Err("Unsupported SpriteCard sequence selection".into()),
            };
        Ok(Self {
            texture,
            size,
            texture_flags,
            frames,
            add_self,
            overbright,
        })
    }

    fn validate_material(&self, material: &Material) -> Result<Blend, String> {
        if material.get("$basetexture").is_none() {
            return Err("SpriteCard requires a mounted $basetexture".into());
        }
        let factor = |key| {
            material
                .get(key)
                .and_then(|value| value.parse::<f32>().ok())
        };
        match self.texture.kind {
            CardKind::Ember | CardKind::Droplet => {
                if REQUIRED_FLAGS.iter().any(|key| material.get(key).is_none()) {
                    return Err("Static SpriteCard requires explicit 1 for $vertexcolor, $vertexalpha and $translucent".into());
                }
                if self.texture.kind == CardKind::Ember {
                    if material.get("$additive").is_none() {
                        return Err("Ember SpriteCard requires explicit $additive 1".into());
                    }
                    return Ok(Blend::Additive);
                }
            }
            CardKind::VerticalSplash => {
                if factor("$blendframes") != Some(0.0)
                    || factor("$maxsize") != Some(0.85)
                    || factor("$startfadesize") != Some(0.675)
                    || factor("$endfadesize") != Some(0.75)
                    || material.get("$depthblend") != Some("1")
                {
                    return Err("Vertical splash SpriteCard needs no frame blending, the native splash size limits and depth blending".into());
                }
            }
            CardKind::MediumFire | CardKind::SmallFire => {
                if factor("$addself") != Some(self.add_self)
                    || factor("$overbrightfactor") != Some(self.overbright)
                    || material.get("$depthblend") != Some("1")
                {
                    return Err(format!(
                        "SpriteCard requires $addself {}, $overbrightfactor {} and $depthblend 1",
                        self.add_self, self.overbright
                    ));
                }
            }
        }
        Ok(Blend::Alpha)
    }

    fn load_texture(&self, texture: &Vtf) -> Result<SpriteCard, String> {
        if [texture.width, texture.height] != self.size
            || texture.format != ImageFormat::Dxt5
            || texture.flags != self.texture_flags
        {
            let [width, height] = self.size;
            let encoding = if self.texture_flags & VTF_SRGB != 0 {
                "sRGB DXT5"
            } else {
                "DXT5"
            };
            return Err(format!(
                "SpriteCard requires a {width}×{height} {encoding} texture with eight-bit alpha and repeat sampling"
            ));
        }
        let sheet = if self.frames != 0 {
            Some(
                texture
                    .particle_sheet(self.texture.sequences, self.frames)
                    .map_err(|error| error.to_string())?
                    .ok_or("SpriteCard requires a VTF particle sheet")?,
            )
        } else {
            if texture.has_particle_sheet() {
                return Err("Static SpriteCard requires a VTF without a particle sheet".into());
            }
            None
        };
        Ok(SpriteCard {
            kind: self.texture.kind,
            sheet,
            add_self: self.add_self,
            overbright: self.overbright,
        })
    }
}

fn bounded_asset_name(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.len() > MAX_PATH_BYTES {
        return Err(format!("Mounted asset name exceeds {MAX_PATH_BYTES} bytes"));
    }
    let path = asset_relative(value).map_err(|error| error.to_string())?;
    if path.is_empty() {
        return Err("Requires a mounted asset name".into());
    }
    Ok(path)
}

fn mounted_source(path: &str, origin: &AssetOrigin) -> String {
    let source = match origin {
        AssetOrigin::Directory { file, .. } => file,
        AssetOrigin::Vpk { index, .. } => index,
    };
    format!("{path} ({})", source.display())
}

pub(crate) fn quad(center: [f32; 3], radius: f32, rotation: f32) -> Result<[[f32; 3]; 4], String> {
    if !radius.is_finite() || radius <= 0.0 || !rotation.is_finite() {
        return Err("Particle quad requires finite rotation and a positive finite radius".into());
    }
    let (sine, cosine) = (-rotation).sin_cos();
    let corners = [[-1.0, 1.0], [1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]].map(|[u, v]| {
        [
            center[0] + radius * (cosine * u + sine * v),
            center[1] + radius * (sine * u - cosine * v),
            center[2],
        ]
    });
    if !corners
        .iter()
        .flatten()
        .all(|coordinate| coordinate.is_finite())
    {
        return Err("Particle quad corners must be finite".into());
    }
    Ok(corners)
}
