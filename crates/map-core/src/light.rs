use glam::DVec3;
use source_formats::bsp::LightingKind;
use source_formats::vmf::{Entity, Solid, parse_vec3, unique_property};
use std::collections::{BTreeMap, BTreeSet};

use crate::{brush::BrushGeometry, overlay};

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

const NOT_COMPILED_AS_ENTITIES: &[&str] = &[
    "detail_prop",
    "info_lighting",
    "info_overlay",
    "info_overlay_transition",
    "prop_detail",
    "prop_detail_sprite",
    "prop_static",
];
const REMOVED_BY_THE_BUILD: &[&str] = &[
    "env_cubemap",
    "func_detail",
    "func_instance",
    "func_instance_parms",
    "func_viscluster",
];
const REMOVED_BY_THE_GAME: &[&str] = &[
    "info_null",
    "point_devshot_camera",
    "trigger_autosave",
    "trigger_togglesave",
];
const REMOVED_WITHOUT_A_NAME: &[&str] = &[
    "info_projecteddecal",
    "infodecal",
    "light",
    "light_environment",
    "light_glspot",
    "light_spot",
];
const COMPILED_INTO_THE_WORLD: &[&str] = &[
    "env_cubemap",
    "func_areaportal",
    "func_areaportalwindow",
    "func_detail",
    "func_instance",
    "func_instance_parms",
    "func_occluder",
    "func_viscluster",
];

const NEED_A_VISIBLE_BRUSH: &[&str] =
    &["func_areaportal", "func_areaportalwindow", "func_occluder"];

pub fn is_not_compiled_as_entity(classname: &str) -> bool {
    NOT_COMPILED_AS_ENTITIES
        .iter()
        .any(|known| classname.eq_ignore_ascii_case(known))
}

/// The class that the game sees. The build or the start of the map removes some
/// entities, some only without a name, and a named overlay becomes an accessor.
pub(crate) const OVERLAY_IN_GAME: &str = "info_overlay_accessor";

/// The build writes the accessors of these after all other entities. One that
/// is placed in the map stays where it is, like any entity.
pub(crate) fn is_named_overlay(classname: &str, name: &str) -> bool {
    classname.eq_ignore_ascii_case("info_overlay") && !name.trim().is_empty()
}

pub(crate) fn is_overlay_with_name(entity: &Entity) -> bool {
    is_named_overlay(
        entity.classname().unwrap_or_default(),
        entity.properties.get("targetname").unwrap_or_default(),
    )
}

pub(crate) fn class_in_game<'a>(classname: &'a str, name: &str) -> Option<&'a str> {
    if classname.eq_ignore_ascii_case("info_overlay") {
        return is_named_overlay(classname, name).then_some(OVERLAY_IN_GAME);
    }
    let is_one_of = |known: &[&str]| {
        known
            .iter()
            .any(|known| classname.eq_ignore_ascii_case(known))
    };
    let removed = is_not_compiled_as_entity(classname)
        || is_one_of(REMOVED_BY_THE_BUILD)
        || is_one_of(REMOVED_BY_THE_GAME)
        || name.is_empty() && is_one_of(REMOVED_WITHOUT_A_NAME);
    (!removed).then_some(classname)
}

pub(crate) fn own_class_in_game(entity: &Entity) -> Option<&str> {
    class_in_game(
        entity.classname().unwrap_or_default(),
        entity.properties.get("targetname").unwrap_or_default(),
    )
}

/// Hidden entities are not part of the build, and some classes also need a visible brush.
pub(crate) fn is_left_out(entity: &Entity) -> bool {
    is_left_out_as(entity, entity.classname().unwrap_or_default())
}

pub(crate) fn is_left_out_as(entity: &Entity, classname: &str) -> bool {
    let needs_brush = || {
        NEED_A_VISIBLE_BRUSH
            .iter()
            .any(|known| classname.eq_ignore_ascii_case(known))
    };
    entity.hidden || needs_brush() && entity.solids.iter().all(|solid| solid.hidden)
}

pub(crate) fn exists_in_game(entity: &Entity) -> bool {
    own_class_in_game(entity).is_some()
}

fn stays_an_entity(classname: &str) -> bool {
    !is_not_compiled_as_entity(classname)
        && !COMPILED_INTO_THE_WORLD
            .iter()
            .any(|known| classname.eq_ignore_ascii_case(known))
}

/// Whether the build can use the position of an entity for a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) enum Usable {
    #[default]
    No,
    /// It takes the name for itself, but its position is missing or invalid.
    WithoutPosition,
    BuildDecides,
    Yes,
}

pub(crate) fn has_position(entity: &Entity) -> bool {
    entity
        .properties
        .unique("origin")
        .ok()
        .flatten()
        .and_then(parse_vec3)
        .is_some_and(is_inside_the_map)
}

fn is_inside_the_map(position: DVec3) -> bool {
    position.is_finite() && position.abs().max_element() <= crate::checks::SOURCE_COORDINATE_LIMIT
}

fn visible_solids(entity: &Entity) -> impl Iterator<Item = &Solid> {
    entity.solids.iter().filter(|solid| !solid.hidden)
}

/// The build refuses an entity whose only brush is an origin brush, so a single
/// brush never gives a position.
pub(crate) fn usable_as_aim(entity: &Entity) -> Usable {
    if !entity.classname().is_none_or(stays_an_entity) {
        Usable::No
    } else if entity.properties.get("origin").is_some() {
        if entity.origin().is_some_and(is_inside_the_map) {
            Usable::Yes
        } else {
            Usable::No
        }
    } else if visible_solids(entity).nth(1).is_some() {
        Usable::BuildDecides
    } else {
        Usable::No
    }
}

pub(crate) fn usable_as_lighting_origin(entity: &Entity) -> Usable {
    let class = entity.classname();
    if !class.is_some_and(|class| class.eq_ignore_ascii_case("info_lighting")) {
        Usable::No
    } else if has_position(entity) {
        Usable::Yes
    } else {
        Usable::WithoutPosition
    }
}

fn aim_position(
    entity: &Entity,
    is_origin_material: &mut impl FnMut(&str) -> bool,
) -> Option<DVec3> {
    if is_overlay_with_name(entity) {
        return overlay::position(entity);
    }
    let mut solids = visible_solids(entity);
    solids
        .find(|solid| {
            let mut sides = solid.sides.iter();
            sides.any(|side| is_origin_material(side.material.trim()))
        })
        .and_then(|solid| BrushGeometry::from_solid(solid).ok())
        .map(|geometry| geometry.center())
        .or_else(|| entity.origin())
}

/// Where the lights that the build calculates aim.
pub fn scene_targets<'a>(
    entities: &[&'a Entity],
    is_origin_material: impl FnMut(&str) -> bool,
) -> Targets<'a> {
    let can_be_found = |entity: &Entity| entity.classname().is_none_or(stays_an_entity);
    targets_of(entities, directional, can_be_found, is_origin_material)
}

/// Where the lights that only the game calculates aim. It also has an entity
/// for each named overlay.
pub fn dynamic_targets<'a>(
    entities: &[&'a Entity],
    is_origin_material: impl FnMut(&str) -> bool,
) -> Targets<'a> {
    let aims = |entity: &Entity| entity.classname().is_some_and(is_dynamic);
    let can_be_found = |entity: &Entity| {
        entity.classname().is_none_or(stays_an_entity) || is_overlay_with_name(entity)
    };
    targets_of(entities, aims, can_be_found, is_origin_material)
}

fn targets_of<'a>(
    entities: &[&'a Entity],
    aims: impl Fn(&Entity) -> bool,
    can_be_found: impl Fn(&Entity) -> bool,
    mut is_origin_material: impl FnMut(&str) -> bool,
) -> Targets<'a> {
    let aimed_at = entities
        .iter()
        .filter(|entity| aims(entity))
        .filter_map(|light| light.properties.get("target"))
        .filter(|name| !name.is_empty())
        .collect::<BTreeSet<_>>();
    let mut targets = Targets::new();
    for entity in entities {
        let name = entity.properties.get("targetname");
        let name = name.filter(|name| aimed_at.contains(name) && can_be_found(entity));
        if let Some(name) = name
            && let Some(position) = aim_position(entity, &mut is_origin_material)
        {
            targets.entry(name).or_default().push(position);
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
