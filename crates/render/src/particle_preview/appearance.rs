use source_formats::gamefs::{AssetOrigin, GameFs, asset_relative};
use source_formats::keyvalues;
use source_formats::vmt::{Material, texture_path};
use source_formats::vtf::{
    FLAG_NOMIP, ImageFormat, ParticleAnimatedAtlas, ParticleSheet, ParticleStaticAtlas, Vtf,
};

use crate::materials::{MaterialInfo, validate_static_color_texture};
use crate::normal_maps::validate_static_texture;

const MAX_PATH_BYTES: usize = 256;
const REQUIRED_FLAGS: [&str; 3] = ["$vertexcolor", "$vertexalpha", "$translucent"];
const ADDITIVE_FLAGS: [&str; 2] = ["$additive", "$nocull"];
const REFRACT_FLAGS: [&str; 4] = [
    "$forcerefract",
    "$bluramount",
    "$nofog",
    "$vertexcolormodulate",
];
const VISTA_SMOKE_ZOOM: f32 = 4.0;
const VISTA_SMOKE_FRAMES: u8 = 16;
const RING_REFRACT_AMOUNT: f32 = -0.2;
const SPLASH_REFRACT_AMOUNT: f32 = -0.175;
const VTF_SRGB: u32 = 0x0040;
const VTF_NORMAL: u32 = 0x0080;
const VTF_NOLOD: u32 = 0x0200;
const VTF_EIGHT_BIT_ALPHA: u32 = 0x2000;
pub(super) const BUBBLE_MATERIAL: &str = "materials/effects/bubble.vmt";
const BUBBLE_TEXTURE: &str = "effects/bubble";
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
    ImpactDroplet,
    Dust,
    Smoke,
    VistaSmoke,
}

impl CardKind {
    pub(super) fn size_limits(self) -> [f32; 3] {
        match self {
            Self::VerticalSplash => [0.675, 0.75, 0.85],
            Self::Dust => [0.4, 0.65, 20.0],
            Self::Smoke => [0.9, 1.3, 20.0],
            Self::VistaSmoke => [1.0, 1.4, 20.0],
            Self::ImpactDroplet => [10.0, 20.0, 0.35],
            _ => [10.0, 20.0, 20.0],
        }
    }

    fn depth_scale(self) -> f32 {
        match self {
            Self::ImpactDroplet => 8.0,
            _ => 50.0,
        }
    }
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
    pub(super) static_atlas: Option<ParticleStaticAtlas>,
    pub(super) animated_atlas: Option<ParticleAnimatedAtlas>,
    pub(crate) add_self: f32,
    pub(crate) overbright: f32,
    pub(crate) depth_scale: f32,
}

impl SpriteCard {
    pub(crate) fn dual_sequence_zoom(&self) -> Option<f32> {
        (self.kind == CardKind::VistaSmoke).then_some(VISTA_SMOKE_ZOOM)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Blend {
    Alpha,
    Additive,
}

#[derive(Debug)]
pub(crate) struct Appearance {
    pub(crate) material: MaterialInfo,
    pub(crate) blend: Blend,
    pub(crate) clamp_edges: bool,
    pub(crate) sprite_card: Option<SpriteCard>,
    pub(crate) refractive: bool,
    pub(crate) refract_amount: f32,
}

#[derive(Clone, Copy)]
enum RefractProfile {
    Ring,
    SurfaceSplash,
}

impl Appearance {
    pub(super) fn load(
        fs: &GameFs,
        material: &str,
        card: Option<CardTexture<'_>>,
        bubble: bool,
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
        let (material, blend, refraction) = parse_material(text, profile.as_ref(), bubble)
            .map_err(|error| format!("Particle material {material_source}: {error}"))?;
        let texture_key = if refraction.is_some() {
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
        if bubble
            && (texture.width != 32
                || texture.height != 32
                || texture.format != ImageFormat::Dxt5
                || texture.flags != (VTF_SRGB | VTF_EIGHT_BIT_ALPHA))
        {
            return Err(format!(
                "Particle texture {texture_source} requires the 32×32 sRGB DXT5 bubble profile"
            ));
        }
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
        let sampling = if let Some(refraction) = refraction {
            refraction.validate_texture(&texture).map(|()| false)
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
            refractive: refraction.is_some(),
            refract_amount: refraction.map_or(0.0, RefractProfile::amount),
        })
    }
}

fn parse_material(
    text: &str,
    profile: Option<&SpriteCardProfile<'_>>,
    bubble: bool,
) -> Result<(Material, Blend, Option<RefractProfile>), String> {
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
    if bubble && shader != "unlitgeneric" {
        return Err("Ambient bubbles require the UnlitGeneric material".into());
    }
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
        let kind = profile.map(|profile| profile.texture.kind);
        let key = if matches!(kind, Some(CardKind::Dust | CardKind::Smoke))
            && key == "!lowfill?$depthblend"
        {
            "$depthblend".to_owned()
        } else {
            key
        };
        let supported = match kind {
            Some(CardKind::MediumFire | CardKind::SmallFire) => matches!(
                key.as_str(),
                "$addself" | "$overbrightfactor" | "$depthblend"
            ),
            Some(CardKind::Ember) => {
                value == "1" && (REQUIRED_FLAGS.contains(&key.as_str()) || key == "$additive")
            }
            Some(CardKind::Droplet) => value == "1" && REQUIRED_FLAGS.contains(&key.as_str()),
            Some(CardKind::ImpactDroplet) => {
                value == "1" && REQUIRED_FLAGS.contains(&key.as_str())
                    || matches!(
                        key.as_str(),
                        "$maxsize" | "$depthblendscale" | "$depthblend" | "$blendframes"
                    )
            }
            Some(CardKind::VerticalSplash) => matches!(
                key.as_str(),
                "$blendframes" | "$maxsize" | "$startfadesize" | "$endfadesize" | "$depthblend"
            ),
            Some(CardKind::VistaSmoke) => matches!(
                key.as_str(),
                "$dualsequence"
                    | "$sequence_blend_mode"
                    | "$maxlumframeblend1"
                    | "$maxlumframeblend2"
                    | "$zoomanimateseq2"
                    | "$depthblend"
                    | "$blendframes"
                    | "!srgb?$overbrightfactor"
                    | "$startfadesize"
                    | "$endfadesize"
            ),
            Some(CardKind::Dust | CardKind::Smoke) => match key.as_str() {
                "$startfadesize" | "$endfadesize" => true,
                "lowfill?$blendframes" | "lowfill?$depthblend" => value == "0",
                "lowfill?$minfadesize" | "lowfill?$maxfadesize" => value
                    .parse::<f32>()
                    .is_ok_and(|value| (0.0..=20.0).contains(&value)),
                _ => {
                    value == "1"
                        && (REQUIRED_FLAGS.contains(&key.as_str())
                            || matches!(key.as_str(), "$nocull" | "$depthblend"))
                }
            },
            None if refractive => {
                key == "$refractamount"
                    || value == "1"
                        && (REQUIRED_FLAGS.contains(&key.as_str())
                            || REFRACT_FLAGS.contains(&key.as_str()))
            }
            None if bubble => {
                value == "1" && REQUIRED_FLAGS.contains(&key.as_str())
                    || key == "$groupbame" && value == "bubble"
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
    if bubble && material.get("$basetexture") != Some(BUBBLE_TEXTURE) {
        return Err("Ambient bubbles require the effects/bubble texture".into());
    }
    let (blend, refraction) = if let Some(profile) = profile {
        (profile.validate_material(&material)?, None)
    } else if refractive {
        (
            Blend::Alpha,
            Some(RefractProfile::from_material(&material)?),
        )
    } else {
        (unlit_blend(&material)?, None)
    };
    Ok((material, blend, refraction))
}

impl RefractProfile {
    fn from_material(material: &Material) -> Result<Self, String> {
        if material.get("$normalmap").is_none()
            || REQUIRED_FLAGS
                .iter()
                .chain(REFRACT_FLAGS.iter())
                .any(|key| material.get(key).is_none())
        {
            return Err("Refract requires $normalmap and explicit 1 for $vertexcolor, $vertexalpha, $translucent, $forcerefract, $bluramount, $nofog and $vertexcolormodulate".into());
        }
        match material
            .get("$refractamount")
            .and_then(|value| value.parse::<f32>().ok())
        {
            Some(RING_REFRACT_AMOUNT) => Ok(Self::Ring),
            Some(SPLASH_REFRACT_AMOUNT) => Ok(Self::SurfaceSplash),
            _ => Err(format!(
                "Refract requires $refractamount {RING_REFRACT_AMOUNT} or {SPLASH_REFRACT_AMOUNT}"
            )),
        }
    }

    fn amount(self) -> f32 {
        match self {
            Self::Ring => RING_REFRACT_AMOUNT,
            Self::SurfaceSplash => SPLASH_REFRACT_AMOUNT,
        }
    }

    fn validate_texture(self, texture: &Vtf) -> Result<(), String> {
        let flags = VTF_NORMAL | VTF_EIGHT_BIT_ALPHA;
        let (axis, format, flags, expected) = match self {
            Self::Ring => (
                128,
                ImageFormat::Bgra8888,
                flags | VTF_NOLOD,
                "128×128 linear BGRA8888 normal with eight-bit alpha, NOLOD and repeat sampling",
            ),
            Self::SurfaceSplash => (
                256,
                ImageFormat::Dxt5,
                flags,
                "256×256 linear DXT5 normal with eight-bit alpha and repeat sampling",
            ),
        };
        validate_static_texture(texture, axis)?;
        if [texture.width, texture.height] != [axis; 2]
            || texture.format != format
            || texture.flags != flags
            || texture.first_frame != 0
        {
            return Err(format!("Refract requires a {expected}"));
        }
        Ok(())
    }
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
                (CardKind::SmallFire, [_, ..]) => ([2048, 128], VTF_EIGHT_BIT_ALPHA, 16, 0.75, 3.5),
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
                (CardKind::ImpactDroplet, [_, ..]) => {
                    ([1024, 1024], VTF_SRGB | VTF_EIGHT_BIT_ALPHA, 0, 0.0, 1.0)
                }
                (CardKind::VistaSmoke, [_, ..]) => (
                    [1024, 1024],
                    FLAG_NOMIP | VTF_NOLOD | VTF_EIGHT_BIT_ALPHA,
                    VISTA_SMOKE_FRAMES,
                    0.0,
                    1.0,
                ),
                (CardKind::Dust | CardKind::Smoke, [_, ..]) => {
                    ([1024, 256], VTF_EIGHT_BIT_ALPHA, 1, 0.0, 1.0)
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
        let [fade_start, fade_end, size_limit] = self.texture.kind.size_limits();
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
            CardKind::ImpactDroplet => {
                if REQUIRED_FLAGS.iter().any(|key| material.get(key).is_none())
                    || material
                        .get("$depthblend")
                        .is_some_and(|value| value != "1")
                    || material
                        .get("$blendframes")
                        .is_some_and(|value| value != "1")
                    || factor("$maxsize") != Some(size_limit)
                    || factor("$depthblendscale") != Some(self.texture.kind.depth_scale())
                {
                    return Err("Impact droplet SpriteCard requires vertex color and alpha, translucency, frame and depth blending, $maxsize 0.35 and $depthblendscale 8".into());
                }
            }
            CardKind::VerticalSplash => {
                if factor("$blendframes") != Some(0.0)
                    || factor("$maxsize") != Some(size_limit)
                    || factor("$startfadesize") != Some(fade_start)
                    || factor("$endfadesize") != Some(fade_end)
                    || material.get("$depthblend") != Some("1")
                {
                    return Err("Vertical splash SpriteCard needs no frame blending, the native splash size limits and depth blending".into());
                }
            }
            CardKind::VistaSmoke => {
                if material.get("$dualsequence") != Some("1")
                    || material.get("$sequence_blend_mode") != Some("1")
                    || material.get("$maxlumframeblend1") != Some("0")
                    || material.get("$maxlumframeblend2") != Some("1")
                    || material
                        .get("$blendframes")
                        .is_some_and(|value| value != "1")
                    || material.get("$depthblend") != Some("1")
                    || factor("$zoomanimateseq2") != Some(VISTA_SMOKE_ZOOM)
                    || factor("$startfadesize") != Some(fade_start)
                    || factor("$endfadesize") != Some(fade_end)
                    || material.get("!srgb?$overbrightfactor").is_some()
                        && factor("!srgb?$overbrightfactor") != Some(1.2)
                {
                    return Err("Vista smoke SpriteCard requires the native dual-sequence alpha mask, secondary max-luminance and zoom parameters, depth blending, and near-fade sizes".into());
                }
            }
            CardKind::Dust | CardKind::Smoke => {
                if REQUIRED_FLAGS.iter().any(|key| material.get(key).is_none())
                    || material.get("$nocull") != Some("1")
                    || material.get("$depthblend") != Some("1")
                    || factor("$startfadesize") != Some(fade_start)
                    || factor("$endfadesize") != Some(fade_end)
                {
                    return Err("Smoke and dust SpriteCards need vertex color and alpha, translucent two-sided drawing, native near-fade sizes and depth blending".into());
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
        let (sheet, static_atlas, animated_atlas) = match self.texture.kind {
            CardKind::VistaSmoke => (
                None,
                None,
                Some(
                    texture
                        .particle_looping_atlas(self.texture.sequences, self.frames)
                        .map_err(|error| error.to_string())?
                        .ok_or("Vista smoke requires a looping VTF particle sheet")?,
                ),
            ),
            CardKind::ImpactDroplet => (
                None,
                None,
                Some(
                    texture
                        .particle_animated_atlas(self.texture.sequences)
                        .map_err(|error| error.to_string())?
                        .ok_or("Impact droplet SpriteCard requires a VTF particle sheet")?,
                ),
            ),
            CardKind::Dust | CardKind::Smoke => (
                None,
                Some(
                    texture
                        .particle_static_atlas(self.texture.sequences)
                        .map_err(|error| error.to_string())?
                        .ok_or("Smoke and dust SpriteCards require a VTF particle sheet")?,
                ),
                None,
            ),
            _ if self.frames != 0 => (
                Some(
                    texture
                        .particle_sheet(self.texture.sequences, self.frames)
                        .map_err(|error| error.to_string())?
                        .ok_or("SpriteCard requires a VTF particle sheet")?,
                ),
                None,
                None,
            ),
            _ if texture.has_particle_sheet() => {
                return Err("Static SpriteCard requires a VTF without a particle sheet".into());
            }
            _ => (None, None, None),
        };
        Ok(SpriteCard {
            kind: self.texture.kind,
            sheet,
            static_atlas,
            animated_atlas,
            add_self: self.add_self,
            overbright: self.overbright,
            depth_scale: self.texture.kind.depth_scale(),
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
