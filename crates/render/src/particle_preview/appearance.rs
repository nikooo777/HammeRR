use source_formats::gamefs::{AssetOrigin, GameFs, asset_relative};
use source_formats::keyvalues;
use source_formats::vmt::{Material, material_path, texture_path};
use source_formats::vtf::{ImageFormat, ParticleSheet, Vtf};

use crate::icons::Blend;
use crate::materials::{MaterialInfo, validate_static_color_texture};

const MAX_PATH_BYTES: usize = 256;
const REQUIRED_FLAGS: [&str; 3] = ["$vertexcolor", "$vertexalpha", "$translucent"];
const ADDITIVE_FLAGS: [&str; 2] = ["$additive", "$nocull"];
const SPRITE_CARD_SIZE: [u32; 2] = [1024, 512];
const VTF_SRGB: u32 = 0x0040;
const VTF_EIGHT_BIT_ALPHA: u32 = 0x2000;
const DIRECT_MATERIAL_REQUIRED: &str = "Requires one direct UnlitGeneric or SpriteCard block";

enum MaterialProfile {
    Unlit(Blend),
    SpriteCard { add_self: f32, overbright: f32 },
}

#[derive(Debug)]
pub(crate) struct SpriteCard {
    pub(crate) sheet: ParticleSheet,
    pub(crate) add_self: f32,
    pub(crate) overbright: f32,
}

#[derive(Debug)]
pub(crate) struct Appearance {
    pub(crate) material: MaterialInfo,
    pub(crate) blend: Blend,
    pub(crate) clamp_edges: bool,
    pub(crate) sprite_card: Option<SpriteCard>,
}

impl Appearance {
    pub(crate) fn load(fs: &GameFs, material: &str) -> Result<Self, String> {
        let name = bounded_asset_name(material)
            .map_err(|error| format!("Particle material path: {error}"))?;
        let path = material_path(&name);
        let mounted = fs
            .read_asset_limited(&path, crate::icons::MAX_MATERIAL_BYTES)
            .map_err(|error| format!("Particle material {path}: {error}"))?
            .ok_or_else(|| format!("Particle material {path} was not found"))?;
        let material_source = mounted_source(&path, &mounted.origin);
        let text = std::str::from_utf8(&mounted.data)
            .map_err(|error| format!("Particle material {material_source}: {error}"))?;
        let (material, profile) = parse_material(text)
            .map_err(|error| format!("Particle material {material_source}: {error}"))?;
        let texture_name = material.get("$basetexture").unwrap_or_default();
        let texture_name = bounded_asset_name(texture_name).map_err(|error| {
            format!("Particle material {material_source} $basetexture: {error}")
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
        let (maximum_axis, blend, sprite_card) = match profile {
            MaterialProfile::Unlit(blend) => {
                if texture.has_particle_sheet() {
                    return Err(format!(
                        "Particle texture {texture_source} has an unsupported VTF sprite sheet"
                    ));
                }
                (crate::icons::MAX_AXIS, blend, None)
            }
            MaterialProfile::SpriteCard {
                add_self,
                overbright,
            } => {
                let sheet = sprite_card_sheet(&texture)
                    .map_err(|error| format!("Particle texture {texture_source}: {error}"))?;
                let sprite_card = SpriteCard {
                    sheet,
                    add_self,
                    overbright,
                };
                (SPRITE_CARD_SIZE[0], Blend::Alpha, Some(sprite_card))
            }
        };
        let clamp_edges =
            validate_static_color_texture(&texture, maximum_axis, sprite_card.is_none())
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
        })
    }
}

fn parse_material(text: &str) -> Result<(Material, MaterialProfile), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let roots =
        keyvalues::parse_static_material_bounded(text, 2, 32).map_err(|error| error.to_string())?;
    let [root] = roots.as_slice() else {
        return Err(DIRECT_MATERIAL_REQUIRED.into());
    };
    let shader = root.key.to_ascii_lowercase();
    let children = root
        .children()
        .filter(|_| matches!(shader.as_str(), "unlitgeneric" | "spritecard"))
        .ok_or(DIRECT_MATERIAL_REQUIRED)?;
    let sprite_card = shader == "spritecard";
    let mut params = Vec::with_capacity(children.len());
    for node in children {
        let key = node.key.to_ascii_lowercase();
        let value = node
            .as_str()
            .ok_or("Particle material parameters must be scalar")?;
        let supported = if sprite_card {
            matches!(
                key.as_str(),
                "$addself" | "$overbrightfactor" | "$depthblend"
            )
        } else {
            value == "1"
                && (REQUIRED_FLAGS.contains(&key.as_str())
                    || ADDITIVE_FLAGS.contains(&key.as_str()))
        };
        if key != "$basetexture" && !supported {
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
    let profile = if sprite_card {
        sprite_card_profile(&material)?
    } else {
        MaterialProfile::Unlit(unlit_blend(&material)?)
    };
    Ok((material, profile))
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

fn sprite_card_profile(material: &Material) -> Result<MaterialProfile, String> {
    const FACTOR: f32 = 1.5;
    let factor = |key| {
        material
            .get(key)
            .and_then(|value| value.parse::<f32>().ok())
    };
    if material.get("$basetexture").is_none()
        || factor("$addself") != Some(FACTOR)
        || factor("$overbrightfactor") != Some(FACTOR)
        || material.get("$depthblend") != Some("1")
    {
        return Err(format!(
            "SpriteCard requires $basetexture, $addself {FACTOR}, $overbrightfactor {FACTOR} and $depthblend 1"
        ));
    }
    Ok(MaterialProfile::SpriteCard {
        add_self: FACTOR,
        overbright: FACTOR,
    })
}

fn sprite_card_sheet(texture: &Vtf) -> Result<ParticleSheet, String> {
    if [texture.width, texture.height] != SPRITE_CARD_SIZE
        || texture.format != ImageFormat::Dxt5
        || texture.flags != (VTF_SRGB | VTF_EIGHT_BIT_ALPHA)
    {
        let [width, height] = SPRITE_CARD_SIZE;
        return Err(format!(
            "SpriteCard requires a {width}×{height} sRGB DXT5 texture with eight-bit alpha and repeat sampling"
        ));
    }
    texture
        .particle_sheet()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "SpriteCard requires a VTF particle sheet".into())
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
