use std::io;

use crate::{entity_resources::ModelUse, vmf::Entity};

pub const MAX_HDR_RADIANCE: f64 = 65_504.0;
pub const NORMAL: u8 = 0;
pub const COLOR: u8 = 1;
pub const TEXTURE: u8 = 2;
pub const GLOW: u8 = 3;
pub const SOLID: u8 = 4;
pub const ADDITIVE: u8 = 5;
pub const ADDITIVE_FRAME_BLEND: u8 = 7;
pub const WORLD_GLOW: u8 = 9;
pub const NONE: u8 = 10;
pub const RAGDOLL_FX: u8 = 23;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxSample {
    pub seconds: f32,
    pub entity_index: u32,
    pub updates: u8,
    pub jitter: i8,
    pub view_depth: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RenderFx {
    None = 0,
    PulseSlow,
    PulseFast,
    PulseSlowWide,
    PulseFastWide,
    FadeSlow,
    FadeFast,
    SolidSlow,
    SolidFast,
    StrobeSlow,
    StrobeFast,
    StrobeFaster,
    FlickerSlow,
    FlickerFast,
    ConstantGlow,
    Distort,
    Hologram,
    Explode,
    GlowShell,
    ClampMinScale,
    EnvRain,
    EnvSnow,
    Spotlight,
    PulseFastWider = 24,
    FadeNear = 26,
}

impl RenderFx {
    pub const CHOICES: [(Self, &'static str); 16] = [
        (Self::None, "None"),
        (Self::PulseSlow, "Slow pulse"),
        (Self::PulseFast, "Fast pulse"),
        (Self::PulseSlowWide, "Slow wide pulse"),
        (Self::PulseFastWide, "Fast wide pulse"),
        (Self::FadeSlow, "Slow fade out"),
        (Self::FadeFast, "Fast fade out"),
        (Self::SolidSlow, "Slow fade in"),
        (Self::SolidFast, "Fast fade in"),
        (Self::StrobeSlow, "Slow strobe"),
        (Self::StrobeFast, "Fast strobe"),
        (Self::StrobeFaster, "Faster strobe"),
        (Self::FlickerSlow, "Slow flicker"),
        (Self::FlickerFast, "Fast flicker"),
        (Self::ConstantGlow, "Constant glow"),
        (Self::PulseFastWider, "Fast full pulse"),
    ];

    pub(crate) const EXPLODE_CHOICE: (Self, &'static str) = (Self::Explode, "Explode");

    const PROP_SPRITE_FX: [(Self, &'static str); 3] = [
        (Self::Distort, "Distort"),
        (Self::Hologram, "Hologram"),
        Self::EXPLODE_CHOICE,
    ];

    const ORDINARY_PROP_FX: [(Self, &'static str); 6] = [
        (Self::GlowShell, "Glow shell · no model effect"),
        (Self::ClampMinScale, "Clamp scale · no model effect"),
        (Self::EnvRain, "Rain · no model effect"),
        (Self::EnvSnow, "Snow · no model effect"),
        (Self::Spotlight, "Spotlight · no model effect"),
        (Self::FadeNear, "Fade near · no model effect"),
    ];

    pub fn choices(dynamic_prop: bool, sprite: bool) -> impl Iterator<Item = (Self, &'static str)> {
        Self::CHOICES
            .into_iter()
            .chain(
                Self::PROP_SPRITE_FX
                    .into_iter()
                    .filter(move |_| dynamic_prop || sprite),
            )
            .chain(
                Self::ORDINARY_PROP_FX
                    .into_iter()
                    .filter(move |_| dynamic_prop),
            )
    }

    pub fn label(self) -> Option<&'static str> {
        Self::choices(true, false).find_map(|(fx, label)| (fx == self).then_some(label))
    }

    pub fn parse(value: u8) -> Result<Self, String> {
        Self::parse_for(value, false, true)
    }

    fn parse_for(value: u8, dynamic_prop: bool, sprite: bool) -> Result<Self, String> {
        if dynamic_prop && value == RAGDOLL_FX {
            return Err("Render FX 23 requests a runtime ragdoll in CS:S. Model preview cannot simulate it.".into());
        }
        Self::choices(dynamic_prop, sprite)
            .find_map(|(fx, _)| (fx as u8 == value).then_some(fx))
            .ok_or_else(|| format!("Render FX {value} has no editor preview"))
    }

    pub fn blend(self, amount: u8, sample: FxSample) -> u8 {
        let offset = (f64::from(sample.entity_index) * 363.0) as f32;
        let wave = |rate: f32| (sample.seconds * rate + offset).sin();
        let pulse = |rate, width: f32| (f32::from(amount) + width * wave(rate)) as u8;
        let gate = |signal: f32| {
            if ((20.0 * signal) as i32) < 0 {
                0
            } else {
                amount
            }
        };
        let flicker = |first: f32, second| gate((sample.seconds * first).sin() + wave(second));
        match self {
            Self::None
            | Self::ConstantGlow
            | Self::Explode
            | Self::GlowShell
            | Self::ClampMinScale
            | Self::EnvRain
            | Self::EnvSnow
            | Self::Spotlight
            | Self::FadeNear => amount,
            Self::PulseSlow => pulse(2.0, 16.0),
            Self::PulseFast => pulse(8.0, 16.0),
            Self::PulseSlowWide => pulse(2.0, 64.0),
            Self::PulseFastWide => pulse(8.0, 64.0),
            Self::PulseFastWider => (255.0 * wave(12.0).abs()) as u8,
            Self::FadeSlow => amount.saturating_sub(sample.updates),
            Self::FadeFast => amount.saturating_sub(sample.updates.saturating_mul(4)),
            Self::SolidSlow => amount.saturating_add(sample.updates),
            Self::SolidFast => amount.saturating_add(sample.updates.saturating_mul(4)),
            Self::StrobeSlow => gate(wave(4.0)),
            Self::StrobeFast => gate(wave(16.0)),
            Self::StrobeFaster => gate(wave(36.0)),
            Self::FlickerSlow => flicker(2.0, 17.0),
            Self::FlickerFast => flicker(16.0, 23.0),
            Self::Distort | Self::Hologram => {
                let depth = if self == Self::Distort {
                    1.0
                } else {
                    sample.view_depth
                };
                if depth <= 0.0 {
                    return 0;
                }
                let base = if depth <= 100.0 {
                    180
                } else {
                    ((1.0 - f64::from(depth - 100.0) * (1.0 / 400.0)) * 180.0) as i32
                };
                base.saturating_add(i32::from(sample.jitter)).clamp(0, 255) as u8
            }
        }
    }
}

pub const MODEL_MODES: [(u8, &str, &str); 8] = [
    (NORMAL, "normal", "Normal"),
    (COLOR, "color", "Color"),
    (TEXTURE, "texture", "Texture · opacity"),
    (SOLID, "solid", "Solid"),
    (ADDITIVE, "additive", "Additive"),
    (
        ADDITIVE_FRAME_BLEND,
        "additive_frame_blend",
        "Additive frame blend",
    ),
    (8, "alpha_additive", "Alpha additive"),
    (NONE, "none", "Do not render"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelAppearance {
    pub mode: u8,
    pub amount: u8,
    pub fx: RenderFx,
}

impl ModelAppearance {
    pub fn plain(self) -> bool {
        self.mode == NORMAL
            && (matches!(
                self.fx,
                RenderFx::None | RenderFx::ConstantGlow | RenderFx::Explode
            ) || RenderFx::ORDINARY_PROP_FX
                .iter()
                .any(|&(fx, _)| self.fx == fx))
    }

    pub fn blend(self, sample: FxSample) -> u8 {
        if self.mode == NONE {
            0
        } else if self.plain() {
            u8::MAX
        } else {
            self.fx.blend(self.amount, sample)
        }
    }

    pub fn can_be_visible(self) -> bool {
        self.mode != NONE
            && (self.plain()
                || self.amount != 0
                || matches!(
                    self.fx,
                    RenderFx::PulseSlow
                        | RenderFx::PulseFast
                        | RenderFx::PulseSlowWide
                        | RenderFx::PulseFastWide
                        | RenderFx::PulseFastWider
                        | RenderFx::SolidSlow
                        | RenderFx::SolidFast
                        | RenderFx::Distort
                        | RenderFx::Hologram
                ))
    }
}

pub fn appearance(entity: &Entity) -> Result<ModelAppearance, String> {
    let appearance = parse_model_appearance(
        entity.properties.unique("rendermode")?,
        entity.properties.unique("renderamt")?,
        entity.properties.unique("renderfx")?,
        is_dynamic_prop(entity),
    )?;
    if is_static(entity) && (appearance.mode != NORMAL || appearance.fx != RenderFx::None) {
        return Err("Static-prop output does not support authored render modes or FX; use prop_dynamic for model opacity".into());
    }
    Ok(appearance)
}

pub fn is_dynamic_prop(entity: &Entity) -> bool {
    entity.classname().is_some_and(is_dynamic_prop_class)
}

pub(crate) fn is_dynamic_prop_class(name: &str) -> bool {
    ModelUse::prop(&name.to_ascii_lowercase()) == Some(ModelUse::Dynamic)
}

fn is_static(entity: &Entity) -> bool {
    entity
        .classname()
        .is_some_and(|name| name.eq_ignore_ascii_case("prop_static"))
}

pub fn model_tint(entity: &Entity) -> Result<[u8; 3], String> {
    let tint = rgb(entity.properties.unique("rendercolor")?).map_err(|error| error.to_string())?;
    if tint != [255; 3] && is_static(entity) {
        return Err("Tinted static props are not supported by the current static-prop output; use prop_dynamic for model tint".into());
    }
    Ok(tint)
}

pub fn model_appearance(
    mode: Option<&str>,
    amount: Option<&str>,
    effects: Option<&str>,
) -> Result<ModelAppearance, String> {
    parse_model_appearance(mode, amount, effects, false)
}

fn parse_model_appearance(
    mode: Option<&str>,
    amount: Option<&str>,
    effects: Option<&str>,
    dynamic_prop: bool,
) -> Result<ModelAppearance, String> {
    let mode = mode
        .map_or(Ok(NORMAL), str::parse::<u8>)
        .map_err(|_| "Model render mode must be an integer from 0 to 255")?;
    if !MODEL_MODES.iter().any(|&(value, _, _)| value == mode) {
        return Err(format!("Model render mode {mode} has no editor preview"));
    }
    let amount = amount
        .map_or(Ok(u8::MAX), str::parse::<u8>)
        .map_err(|_| "Model opacity renderamt must be an integer from 0 to 255".to_owned())?;
    let fx = RenderFx::parse_for(
        effects
            .map_or(Ok(0), str::parse::<u8>)
            .map_err(|_| "Model render FX must be an integer from 0 to 255")?,
        dynamic_prop,
        false,
    )?;
    Ok(ModelAppearance { mode, amount, fx })
}

pub fn sprite_rgb(value: &str) -> Result<[u8; 3], String> {
    if value.split_whitespace().count() == 3
        && let Ok(color) = rgb(Some(value))
    {
        return Ok(color);
    }
    Err("FX Color requires three integer RGB channels from 0 to 255".into())
}

pub fn rgb(value: Option<&str>) -> io::Result<[u8; 3]> {
    let Some(value) = value else {
        return Ok([255; 3]);
    };
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Model tint needs three integer RGB channels from 0 to 255; an optional nonnegative fourth number does not set model opacity",
        )
    };
    let mut components = value.split_whitespace();
    let mut color = [0; 3];
    for channel in &mut color {
        *channel = components
            .next()
            .ok_or_else(invalid)?
            .parse()
            .map_err(|_| invalid())?;
    }
    if let Some(extra) = components.next()
        && (!extra
            .parse::<f64>()
            .is_ok_and(|v| v.is_finite() && v >= 0.0)
            || components.next().is_some())
    {
        return Err(invalid());
    }
    Ok(color)
}
