use glam::DVec3;
use source_formats::bsp::LightingKind;
use source_formats::vmf::{Entity, parse_vec3, unique_property};
use std::collections::BTreeMap;

const MAX_PARAMETER_NAME_BYTES: usize = 64;

pub fn parameter_name(value: &str) -> Option<&str> {
    let name = value.strip_prefix('$')?;
    let bytes = name.as_bytes();
    if bytes.is_empty()
        || bytes.len() > MAX_PARAMETER_NAME_BYTES
        || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        return None;
    }
    Some(name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Color,
    HdrGain,
    FalloffDistance,
    FalloffRadius,
    HardFalloff,
    AttenuationCoefficient,
    SunSpreadAngle,
    SpotlightAngle,
    SpotlightFocus,
    SpotlightPitch,
}

const ALL_VALUE_CLASSES: &[&str] = &["light", "light_spot", "light_environment"];
const POINT_VALUE_CLASSES: &[&str] = &["light", "light_spot"];
const SUN_VALUE_CLASSES: &[&str] = &["light_environment"];
const SPOT_VALUE_CLASSES: &[&str] = &["light_spot"];
static VALUE_FIELDS: [(&str, &[&str], ValueKind); 18] = [
    ("_light", ALL_VALUE_CLASSES, ValueKind::Color),
    ("_lightHDR", ALL_VALUE_CLASSES, ValueKind::Color),
    ("_ambient", SUN_VALUE_CLASSES, ValueKind::Color),
    ("_ambientHDR", SUN_VALUE_CLASSES, ValueKind::Color),
    ("_lightscaleHDR", ALL_VALUE_CLASSES, ValueKind::HdrGain),
    ("_AmbientScaleHDR", SUN_VALUE_CLASSES, ValueKind::HdrGain),
    (
        "_fifty_percent_distance",
        POINT_VALUE_CLASSES,
        ValueKind::FalloffDistance,
    ),
    (
        "_zero_percent_distance",
        POINT_VALUE_CLASSES,
        ValueKind::FalloffDistance,
    ),
    (
        "SunSpreadAngle",
        SUN_VALUE_CLASSES,
        ValueKind::SunSpreadAngle,
    ),
    ("_inner_cone", SPOT_VALUE_CLASSES, ValueKind::SpotlightAngle),
    ("_cone", SPOT_VALUE_CLASSES, ValueKind::SpotlightAngle),
    ("_exponent", SPOT_VALUE_CLASSES, ValueKind::SpotlightFocus),
    ("pitch", SPOT_VALUE_CLASSES, ValueKind::SpotlightPitch),
    (
        "_constant_attn",
        POINT_VALUE_CLASSES,
        ValueKind::AttenuationCoefficient,
    ),
    (
        "_linear_attn",
        POINT_VALUE_CLASSES,
        ValueKind::AttenuationCoefficient,
    ),
    (
        "_quadratic_attn",
        POINT_VALUE_CLASSES,
        ValueKind::AttenuationCoefficient,
    ),
    ("_distance", POINT_VALUE_CLASSES, ValueKind::FalloffRadius),
    ("_hardfalloff", POINT_VALUE_CLASSES, ValueKind::HardFalloff),
];

pub fn value_fields() -> impl Iterator<Item = (&'static str, &'static [&'static str], ValueKind)> {
    VALUE_FIELDS.iter().copied()
}

pub fn value_kind(classname: &str, key: &str) -> Option<ValueKind> {
    value_fields().find_map(|(name, classes, kind)| {
        (classes.contains(&classname) && key.eq_ignore_ascii_case(name)).then_some(kind)
    })
}

pub fn value_parameter<'a>(classname: &str, key: &str, value: &'a str) -> Option<&'a str> {
    value_kind(classname, key)?;
    parameter_name(value)
}

pub fn color_field(classname: &str, key: &str) -> bool {
    value_kind(classname, key) == Some(ValueKind::Color)
}

pub fn color_parameter<'a>(classname: &str, key: &str, value: &'a str) -> Option<&'a str> {
    if !color_field(classname, key) {
        return None;
    }
    parameter_name(value)
}

pub type Targets<'a> = BTreeMap<&'a str, Vec<DVec3>>;

pub fn scene_targets<'a>(entities: impl Iterator<Item = &'a Entity>) -> Targets<'a> {
    let mut targets = Targets::new();
    for entity in entities {
        if entity.classname().is_some_and(|class| {
            class.eq_ignore_ascii_case("info_lighting")
                || class.eq_ignore_ascii_case("func_instance")
        }) {
            continue;
        }
        if let (Some(name), Some(origin)) = (
            entity
                .properties
                .get("targetname")
                .filter(|name| !name.is_empty()),
            entity.origin(),
        ) {
            targets.entry(name).or_default().push(origin);
        }
    }
    targets
}

pub fn target(name: Option<&str>, targets: &Targets<'_>) -> Result<Option<DVec3>, String> {
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        return Ok(None);
    };
    let matches = targets
        .get(name)
        .ok_or("Spotlight target must name one visible entity with an origin")?;
    if matches.len() != 1 {
        return Err("Spotlight target resolves to multiple entities".into());
    }
    Ok(Some(matches[0]))
}

fn scalar(value: Option<&str>, name: &str) -> Result<f64, String> {
    let value = value
        .unwrap_or("0")
        .parse::<f64>()
        .map_err(|_| format!("Invalid light {name}"))?;
    if !value.is_finite() {
        return Err(format!("Light {name} must be finite"));
    }
    Ok(value)
}

pub(crate) fn directional(entity: &Entity) -> bool {
    entity.classname().is_some_and(|name| {
        name.eq_ignore_ascii_case("light_spot") || name.eq_ignore_ascii_case("light_environment")
    })
}

pub fn is_dynamic(classname: &str) -> bool {
    classname.eq_ignore_ascii_case("light_dynamic")
}

fn source_angles(angles: DVec3, angle: f64, pitch: f64) -> DVec3 {
    let yaw = if angle == 0.0 { angles.y } else { angle };
    let elevation = if pitch == 0.0 { angles.x } else { pitch };
    DVec3::new(-elevation, yaw, angles.z)
}

pub(crate) fn orientation(entity: &Entity, angles: DVec3) -> Result<DVec3, String> {
    let angle = scalar(entity.properties.unique("angle")?, "angle")?;
    let pitch = scalar(entity.properties.unique("pitch")?, "pitch")?;
    if let Some(vertical) = crate::query::vertical_angle(angle) {
        return Ok(DVec3::new(vertical, 0.0, angles.z));
    }
    Ok(source_angles(angles, angle, pitch))
}

pub fn direction(
    angles: Option<&str>,
    angle: Option<&str>,
    pitch: Option<&str>,
    origin: DVec3,
    target: Option<DVec3>,
) -> Result<DVec3, String> {
    read_direction(angles, angle, pitch, origin, target, false)?
        .ok_or_else(|| "Light pitch is unresolved".into())
}

pub fn aimed_direction(
    properties: &[(String, String)],
    targets: &Targets<'_>,
    origin: DVec3,
) -> Result<DVec3, String> {
    aim(properties, targets, origin, false)?.ok_or_else(|| "Light pitch is unresolved".into())
}

pub fn dynamic_direction(
    entity: &Entity,
    targets: &Targets<'_>,
    origin: DVec3,
) -> Result<DVec3, String> {
    if let Some(target) = target(entity.properties.unique("target")?, targets)? {
        return target_direction(origin, target);
    }
    let angles = crate::query::checked_point_entity_angles(entity)?;
    Ok(crate::query::source_angle_basis(angles).x_axis)
}

fn target_direction(origin: DVec3, target: DVec3) -> Result<DVec3, String> {
    (target - origin)
        .try_normalize()
        .filter(|point| point.is_finite())
        .ok_or_else(|| "Light target must be finite and distinct from its origin".into())
}

fn aim(
    properties: &[(String, String)],
    targets: &Targets<'_>,
    origin: DVec3,
    defer_pitch: bool,
) -> Result<Option<DVec3>, String> {
    let target = target(unique_property(properties, "target")?, targets)?;
    read_direction(
        unique_property(properties, "angles")?,
        unique_property(properties, "angle")?,
        unique_property(properties, "pitch")?,
        origin,
        target,
        defer_pitch,
    )
}

fn read_direction(
    angles: Option<&str>,
    angle: Option<&str>,
    pitch: Option<&str>,
    origin: DVec3,
    target: Option<DVec3>,
    defer_pitch: bool,
) -> Result<Option<DVec3>, String> {
    if let Some(target) = target {
        return target_direction(origin, target).map(Some);
    }
    let angles = angles.map_or(Ok(DVec3::ZERO), |raw| {
        parse_vec3(raw)
            .filter(|point| point.is_finite())
            .ok_or_else(|| "Light angles must contain finite Pitch Yaw Roll".to_string())
    })?;
    let angle = scalar(angle, "angle")?;
    if let Some(vertical) = crate::query::vertical_angle(angle) {
        return Ok(Some(DVec3::Z * -vertical.signum()));
    }
    if defer_pitch && pitch.and_then(parameter_name).is_some() {
        return Ok(None);
    }
    let orientation = source_angles(angles, angle, scalar(pitch, "pitch")?);
    let yaw = orientation.y.rem_euclid(360.0).to_radians();
    let pitch = (-orientation.x).rem_euclid(360.0).to_radians();
    Ok(Some(DVec3::new(
        pitch.cos() * yaw.cos(),
        pitch.cos() * yaw.sin(),
        pitch.sin(),
    )))
}

pub fn number(value: Option<&str>, name: &str) -> Result<f64, String> {
    nonnegative(
        value.filter(|raw| !raw.trim().is_empty()).unwrap_or("0"),
        name,
    )
}

pub fn spawnflags(properties: &[(String, String)]) -> Result<u32, String> {
    unique_property(properties, "spawnflags")?
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("0")
        .parse()
        .map_err(|_| "Light spawnflags must be a nonnegative integer".into())
}

pub fn nonnegative(value: &str, name: &str) -> Result<f64, String> {
    let value = value
        .trim()
        .parse::<f64>()
        .map_err(|_| format!("Invalid light {name}"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("Light {name} must be finite and nonnegative"));
    }
    Ok(value)
}

#[derive(Clone, Copy)]
pub struct LightColor {
    pub components: [f64; 3],
    pub brightness: f64,
}

impl LightColor {
    pub fn ldr(value: Option<&str>) -> Result<Self, String> {
        let color = Self::parse(
            value.ok_or("Light needs a brightness value in _light")?,
            LightingKind::Ldr,
        )?;
        if color
            .components
            .iter()
            .any(|value| !(0.0..=255.0).contains(value))
            || !color.brightness.is_finite()
            || color.brightness < 0.0
        {
            return Err("Light colors must be 0–255 with finite nonnegative brightness".into());
        }
        Ok(color)
    }

    pub fn parse(value: &str, kind: LightingKind) -> Result<Self, String> {
        let values: Vec<f64> = value
            .split_whitespace()
            .take(9)
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| "Invalid point-light color/brightness")?;
        let offset = usize::from(kind == LightingKind::Hdr && values.len() == 8) * 4;
        let components = match values.len() {
            1 => [values[0]; 3],
            3 | 4 | 8 => [values[offset], values[offset + 1], values[offset + 2]],
            _ => {
                return Err(
                    "Point light brightness needs one, three, four or eight numbers".into(),
                );
            }
        };
        let brightness = if values.len() >= 4 {
            values[offset + 3]
        } else {
            255.0
        };
        Ok(Self {
            components,
            brightness,
        })
    }

    pub fn intensity(self, gain: f64) -> DVec3 {
        DVec3::from_array(
            self.components
                .map(|value| (value / 255.0).powf(2.2) * self.brightness * gain),
        )
    }
}

pub enum Spotlight {
    Point,
    Cone {
        direction: DVec3,
        inner: f64,
        outer: f64,
        exponent: f64,
    },
    Unresolved,
}

pub fn spotlight(
    properties: &[(String, String)],
    targets: &Targets<'_>,
    origin: DVec3,
    defer_parameters: bool,
) -> Result<Spotlight, String> {
    let scalar = |key| {
        let value = unique_property(properties, key)?;
        if defer_parameters && value.and_then(parameter_name).is_some() {
            return Ok(None);
        }
        number(value, key).map(Some)
    };
    let inner = scalar("_inner_cone")?;
    let inner = inner.map(|inner| if inner == 0.0 { 10.0 } else { inner });
    let outer = scalar("_cone")?;
    let outer = if outer == Some(0.0) { inner } else { outer };
    if inner == Some(180.0) && outer == Some(180.0) {
        return Ok(Spotlight::Point);
    }
    if inner
        .into_iter()
        .chain(outer)
        .any(|angle| angle > 90.0 && angle != 180.0)
        || matches!((inner, outer), (Some(inner), Some(outer)) if inner > 90.0 || outer > 90.0 || outer < inner)
    {
        return Err(
            "Spotlight cones need inner ≤ outer ≤ 90 degrees, or both 180 for a point light".into(),
        );
    }
    if inner.is_none_or(|inner| inner == 180.0) && outer.is_none_or(|outer| outer == 180.0) {
        return Ok(Spotlight::Unresolved);
    }
    if let Some(outer) = outer {
        let outer_stop = outer.to_radians().cos() as f32;
        if outer_stop >= 1.0 {
            return Err("Spotlight outer cone is too narrow at native float precision".into());
        }
        if let Some(inner) = inner
            && inner < outer
            && inner.to_radians().cos() as f32 <= outer_stop
        {
            return Err("Spotlight cone interval collapses at native float precision".into());
        }
    }
    let exponent = scalar("_exponent")?;
    if exponent.is_some_and(|exponent| exponent > f64::from(f32::MAX)) {
        return Err("Spotlight focus exceeds native float limits".into());
    }
    let direction = aim(properties, targets, origin, defer_parameters)?;
    let (Some(inner), Some(outer), Some(exponent), Some(direction)) =
        (inner, outer, exponent, direction)
    else {
        return Ok(Spotlight::Unresolved);
    };
    Ok(Spotlight::Cone {
        direction,
        inner,
        outer,
        exponent,
    })
}
