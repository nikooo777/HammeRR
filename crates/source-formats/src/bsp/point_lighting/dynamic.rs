use std::io;

use crate::keyvalues::FlatBlock;

use super::styles::{field, integer};
use super::{
    AmbientCube, MERGE_RANK_LIMIT, MIN_LIGHT, Point, PointLighting, RankedLight, Selection,
    WorldLight, cell_bounds, charge, dot, invalid, inverse_sqrt_refined, light_luminance,
    light_overlaps_cell, world_light_kind, world_point,
};

const MAX_LIGHTS: usize = 8;
const MAX_DETAIL_LIGHTS: usize = 4;
const NORMALIZE_EPSILON: f32 = 1e-10;
const NO_MODEL_ILLUMINATION: u8 = 2;
const CONE_BIN_MAX: f32 = 255.0;
const ROTATION_BIN_MAX: f32 = 8191.0;
const FULL_TURN: f32 = 360.0;
const ANGLE_MOD_STEPS: f32 = 65_536.0;
const COORDINATE_FRACTIONS: f32 = 32.0;
const MAX_COORDINATE: f32 = 16_384.0;
const SUPPORTED_KEYS: &[&str] = &[
    "classname",
    "hammerid",
    "origin",
    "angles",
    "pitch",
    "targetname",
    "parentname",
    "target",
    "spawnflags",
    "_light",
    "distance",
    "brightness",
    "style",
    "_cone",
    "_inner_cone",
    "spotlight_radius",
];

#[derive(Clone, Copy)]
pub(super) enum Receiver {
    PointOnly,
    Detail,
}

pub(super) fn read_entities(
    entities: &[FlatBlock],
    receiver: Receiver,
    checkpoint: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<Vec<WorldLight>> {
    let mut count = 0;
    let mut lights = Vec::new();
    for (index, entity) in entities.iter().enumerate() {
        checkpoint()?;
        if !field(entity, "classname")?
            .is_some_and(|name| name.eq_ignore_ascii_case("light_dynamic"))
        {
            continue;
        }
        count += 1;
        if count > MAX_LIGHTS {
            return Err(invalid(format!(
                "Settled dynamic lighting supports up to {MAX_LIGHTS} authored lights"
            )));
        }
        if let Some(light) = read(entity, receiver).map_err(|error| {
            invalid(format!(
                "Settled dynamic light, entity {}: {error}",
                index + 1
            ))
        })? {
            lights.push(light);
        }
    }
    Ok(lights)
}

fn read(entity: &FlatBlock, receiver: Receiver) -> io::Result<Option<WorldLight>> {
    if let Some((key, _)) = entity.iter().find(|(key, _)| {
        !SUPPORTED_KEYS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(key))
    }) {
        return Err(invalid(format!("Unsupported light_dynamic field {key}")));
    }
    for name in ["targetname", "parentname", "target"] {
        if field(entity, name)?.is_some_and(|value| !value.is_empty()) {
            return Err(invalid(
                "Settled dynamic lights must be unnamed and unbound",
            ));
        }
    }
    if integer::<i32>(entity, "style")? != 0 {
        return Err(invalid("Settled dynamic lights require style 0"));
    }
    let cone = dynamic_light_cone(entity)?;
    if matches!(receiver, Receiver::PointOnly) && cone.is_some() {
        return Err(invalid(
            "Settled dynamic lights require point lights with zero outer cone",
        ));
    }
    let flags = dynamic_light_flags(entity)?;
    if flags > 3 {
        return Err(invalid(
            "Settled dynamic lights support only No World and No Models flags",
        ));
    }
    let exponent: i32 = integer(entity, "brightness")?;
    if !(-16..=16).contains(&exponent) {
        return Err(invalid(
            "Settled dynamic light brightness must be from -16 to 16",
        ));
    }
    let radius = dynamic_light_distance(entity)?;
    if !(1.0..=512.0).contains(&radius) {
        return Err(invalid(
            "Settled dynamic light distance must be from 1 to 512",
        ));
    }
    let origin = dynamic_light_origin(entity)?;
    let rgb = dynamic_light_color(entity)?;
    let scale = 2.0_f32.powi(exponent) / 255.0;
    let mut light = WorldLight {
        origin,
        intensity: rgb.map(|byte| f32::from(byte) * scale),
        kind: world_light_kind::POINT,
        radius,
        quadratic_attenuation: 1.0 / (radius * radius),
        ..WorldLight::default()
    };
    if let Some(cone) = cone {
        apply_detail_spotlight(entity, &mut light, cone)?;
    }
    Ok(illuminates_models(flags).then_some(light))
}

fn dynamic_light_flags(entity: &FlatBlock) -> io::Result<u8> {
    integer(entity, "spawnflags")
}

fn illuminates_models(flags: u8) -> bool {
    flags & NO_MODEL_ILLUMINATION == 0
}

fn dynamic_light_distance(entity: &FlatBlock) -> io::Result<f32> {
    field(entity, "distance")?
        .and_then(|value| native_float(value).ok())
        .filter(|radius| radius.is_finite() && *radius >= 0.0)
        .ok_or_else(|| invalid("Dynamic light distance must be finite and nonnegative"))
}

fn dynamic_light_origin(entity: &FlatBlock) -> io::Result<Point> {
    read_vector(
        field(entity, "origin")?.unwrap_or_default(),
        "Dynamic light origin needs three finite world coordinates",
    )
}

pub fn dynamic_model_range(entity: &FlatBlock) -> io::Result<Option<([f32; 3], f32)>> {
    if !illuminates_models(dynamic_light_flags(entity)?) {
        return Ok(None);
    }
    if field(entity, "parentname")?.is_some_and(|name| !name.is_empty()) {
        return Err(invalid(
            "Cannot bound a parented dynamic light against prop lightmaps",
        ));
    }
    let radius = dynamic_light_distance(entity)?;
    if radius == 0.0 {
        return Ok(None);
    }
    Ok(Some((dynamic_light_origin(entity)?, radius)))
}

pub fn dynamic_light_cone(entity: &FlatBlock) -> io::Result<Option<[f32; 2]>> {
    let outer_cone = native_float(field(entity, "_cone")?.unwrap_or("0"))
        .map_err(|_| invalid("Dynamic light outer cone must be a number"))?;
    if outer_cone == 0.0 {
        return Ok(None);
    }
    let inner_cone = native_float(field(entity, "_inner_cone")?.unwrap_or("0"))
        .map_err(|_| invalid("Dynamic light inner cone must be a number"))?;
    if !(0.0..=180.0).contains(&outer_cone) || !(0.0..=outer_cone).contains(&inner_cone) {
        return Err(invalid(
            "Dynamic spotlights require 0 ≤ inner cone ≤ outer cone ≤ 180 degrees",
        ));
    }
    Ok(Some([inner_cone, outer_cone]))
}

pub fn dynamic_light_angles(entity: &FlatBlock) -> io::Result<[f32; 3]> {
    let authored = field(entity, "angles")?;
    let mut angles = read_vector(
        authored.unwrap_or("0 0 0"),
        "Dynamic light angles need three finite numbers",
    )?;
    let pitch = native_float(field(entity, "pitch")?.unwrap_or("0"))
        .ok()
        .filter(|angle| angle.is_finite())
        .ok_or_else(|| invalid("Dynamic light pitch must be a finite number"))?;
    if pitch != 0.0 {
        if authored.is_some() && angles[0] != -pitch {
            return Err(invalid(
                "Dynamic light has conflicting angles and legacy pitch",
            ));
        }
        angles[0] = -pitch;
    }
    Ok(angles)
}

fn apply_detail_spotlight(
    entity: &FlatBlock,
    light: &mut WorldLight,
    [inner_cone, outer_cone]: [f32; 2],
) -> io::Result<()> {
    let inner_cone = network_angle(inner_cone, CONE_BIN_MAX);
    let outer_cone = network_angle(outer_cone, CONE_BIN_MAX);
    if outer_cone == 0.0 {
        return Err(invalid(
            "Settled detail spotlight cone must remain positive at native network precision",
        ));
    }
    if light.origin.iter().any(|coordinate| {
        coordinate.abs() > MAX_COORDINATE || (coordinate * COORDINATE_FRACTIONS).fract() != 0.0
    }) {
        return Err(invalid(
            "Settled detail spotlight origins must fit ±16384 units on the 1/32-unit grid",
        ));
    }
    let [pitch, yaw, roll] = dynamic_light_angles(entity)?;
    if [pitch, yaw, roll]
        .into_iter()
        .any(|angle| !(-FULL_TURN..=FULL_TURN).contains(&angle))
    {
        return Err(invalid(
            "Settled detail spotlight angles must fit ±360 degrees",
        ));
    }
    let (sin_pitch, cos_pitch) = entity_network_angle(pitch).to_radians().sin_cos();
    let yaw = entity_network_angle(yaw);
    let (sin, cos) = yaw.to_radians().sin_cos();

    light.kind = world_light_kind::SPOT;
    light.normal = [cos_pitch * cos, cos_pitch * sin, -sin_pitch];
    light.stop_dot = f64::from(inner_cone).to_radians().cos() as f32;
    light.stop_dot2 = f64::from(outer_cone).to_radians().cos() as f32;
    Ok(())
}

fn network_angle(degrees: f32, max_bin: f32) -> f32 {
    let bin = (degrees * (max_bin / FULL_TURN)).round_ties_even();
    (bin / max_bin) * FULL_TURN
}

fn entity_network_angle(degrees: f32) -> f32 {
    let wrapped = (degrees * (ANGLE_MOD_STEPS / FULL_TURN)) as i32 as u16;
    let angle = network_angle(
        f32::from(wrapped) * (FULL_TURN / ANGLE_MOD_STEPS),
        ROTATION_BIN_MAX,
    );
    if angle > 180.0 {
        angle - FULL_TURN
    } else {
        angle
    }
}

#[derive(Debug, PartialEq)]
pub struct SettledDetailLights {
    lights: Vec<WorldLight>,
}

impl SettledDetailLights {
    pub(super) fn new(lights: Vec<WorldLight>) -> io::Result<Self> {
        if !cfg!(target_arch = "x86_64") {
            return Err(invalid("Settled detail lighting requires x86-64"));
        }
        if lights.len() > MAX_DETAIL_LIGHTS {
            return Err(invalid(format!(
                "Settled detail lighting supports up to {MAX_DETAIL_LIGHTS} active lights"
            )));
        }
        Ok(Self { lights })
    }

    pub fn source_count(&self) -> usize {
        self.lights.len()
    }

    pub fn has_spot_transition(&self) -> bool {
        self.lights
            .iter()
            .any(|light| light.stop_dot > light.stop_dot2)
    }

    pub fn validate_preview(
        &self,
        spot_falloff: Option<f32>,
        light_order: Option<&[u8]>,
    ) -> io::Result<()> {
        if let Some(exponent) = spot_falloff {
            if !exponent.is_finite() || exponent <= 0.0 {
                return Err(invalid("Spot falloff must be a finite, positive exponent"));
            }
            if !self.has_spot_transition() {
                return Err(invalid(
                    "Spot falloff needs an active spotlight with distinct inner and outer cones",
                ));
            }
        }
        if let Some(order) = light_order {
            let count = self.source_count();
            if count < 3 {
                return Err(invalid(
                    "Light order needs at least three active lights. With fewer lights all orders give the same result",
                ));
            }
            if order.len() != count || !(1..=count as u8).all(|index| order.contains(&index)) {
                return Err(invalid(format!(
                    "Light order must include each active light from 1 to {count} exactly once"
                )));
            }
        }
        Ok(())
    }

    pub fn sample(&self, origin: Point, spot_falloff: Option<f32>) -> io::Result<Point> {
        Ok(
            self.sample_terms(origin, spot_falloff, None)?[..self.source_count()]
                .iter()
                .copied()
                .fold([0.0; 3], Self::add_term),
        )
    }

    pub fn sample_order_bounds(
        &self,
        origin: Point,
        spot_falloff: Option<f32>,
        light_order: Option<&[u8]>,
    ) -> io::Result<(Point, [Point; 2])> {
        let mut terms = self.sample_terms(origin, spot_falloff, light_order)?;
        let terms = &mut terms[..self.source_count()];
        if let Some(order) = light_order {
            let sum = order.iter().copied().fold([0.0; 3], |sum, index| {
                Self::add_term(sum, terms[usize::from(index) - 1])
            });
            return Ok((sum, [sum; 2]));
        }
        let compiled = terms.iter().copied().fold([0.0; 3], Self::add_term);
        let mut bounds = [compiled; 2];
        if terms.len() > 2 {
            Self::include_order_bounds(terms, [0.0; 3], &mut bounds);
        }
        Ok((compiled, bounds))
    }

    fn include_order_bounds(terms: &mut [Point], sum: Point, bounds: &mut [Point; 2]) {
        if let [last] = terms {
            let sum = Self::add_term(sum, *last);
            let [minimum, maximum] = bounds;
            for (axis, value) in sum.into_iter().enumerate() {
                minimum[axis] = minimum[axis].min(value);
                maximum[axis] = maximum[axis].max(value);
            }
            return;
        }
        for index in 0..terms.len() {
            terms.swap(0, index);
            let sum = Self::add_term(sum, terms[0]);
            Self::include_order_bounds(&mut terms[1..], sum, bounds);
            terms.swap(0, index);
        }
    }

    fn add_term(sum: Point, term: Point) -> Point {
        std::array::from_fn(|axis| sum[axis] + term[axis])
    }

    fn sample_terms(
        &self,
        origin: Point,
        spot_falloff: Option<f32>,
        light_order: Option<&[u8]>,
    ) -> io::Result<[Point; MAX_DETAIL_LIGHTS]> {
        self.validate_preview(spot_falloff, light_order)?;
        if !world_point(origin) {
            return Err(invalid(
                "Settled detail lighting needs a finite, in-range native origin",
            ));
        }
        let mut terms = [[0.0; 3]; MAX_DETAIL_LIGHTS];
        for (index, light) in self.lights.iter().enumerate() {
            terms[index] = Self::sample_term(light, origin, spot_falloff)?;
        }
        Ok(terms)
    }

    fn sample_term(
        light: &WorldLight,
        origin: Point,
        spot_falloff: Option<f32>,
    ) -> io::Result<Point> {
        let [x, y, z] = std::array::from_fn(|axis| light.origin[axis] - origin[axis]);
        let xy = x * x + y * y;
        let squared = xy + z * z;
        if squared > light.radius * light.radius {
            return Ok([0.0; 3]);
        }
        let inverse_length = inverse_sqrt_refined((z * z + NORMALIZE_EPSILON) + xy);
        let mut direction_x = x * inverse_length;
        if direction_x <= 0.0 {
            return Ok([0.0; 3]);
        }
        if light.kind == world_light_kind::SPOT {
            let cosine = -dot(
                [direction_x, y * inverse_length, z * inverse_length],
                light.normal,
            );
            if cosine <= light.stop_dot2 {
                return Ok([0.0; 3]);
            }
            if cosine < light.stop_dot {
                let fraction = (cosine - light.stop_dot2) / (light.stop_dot - light.stop_dot2);
                if fraction != 1.0 {
                    let exponent = spot_falloff.ok_or_else(|| invalid(format!(
                        "Spotlight at {:?} has no defined falloff between its cones. Set Spot falloff for this preview or use equal cones",
                        light.origin
                    )))?;
                    direction_x *= if exponent == 1.0 {
                        fraction
                    } else {
                        fraction.powf(exponent)
                    };
                }
            }
        }
        let falloff = 1.0 / (squared * light.quadratic_attenuation + f32::EPSILON);
        let ratio = direction_x * falloff;
        Ok(light.intensity.map(|intensity| intensity * ratio))
    }
}

fn read_vector(value: &str, diagnostic: &'static str) -> io::Result<Point> {
    let error = || invalid(diagnostic);
    if value.len() > 127 {
        return Err(error());
    }
    let mut values = value.split_ascii_whitespace();
    let mut origin = [0.0; 3];
    for coordinate in &mut origin {
        *coordinate = values
            .next()
            .and_then(|value| native_float(value).ok())
            .ok_or_else(error)?;
    }
    if values.next().is_some() || !world_point(origin) {
        return Err(error());
    }
    Ok(origin)
}

fn native_float(value: &str) -> Result<f32, std::num::ParseFloatError> {
    value
        .trim_ascii()
        .parse::<f64>()
        .map(|number| number as f32)
}

pub fn dynamic_light_color(entity: &FlatBlock) -> io::Result<[u8; 3]> {
    let error = || invalid("Dynamic light _light needs three byte channels and optional alpha");
    let value = field(entity, "_light")?.ok_or_else(error)?;
    let mut values = value.split_ascii_whitespace();
    let mut rgb = [0; 3];
    for channel in &mut rgb {
        *channel = values
            .next()
            .and_then(|value| value.parse().ok())
            .ok_or_else(error)?;
    }
    if values
        .next()
        .is_some_and(|alpha| alpha.parse::<i32>().is_err())
        || values.next().is_some()
    {
        return Err(error());
    }
    Ok(rgb)
}

impl PointLighting {
    pub(super) fn merge_dynamic_lights<'a>(
        &self,
        lights: &'a [WorldLight],
        visible: &[u8],
        representative: Point,
        normal: &mut Selection<'a>,
        cube: &mut AmbientCube,
        remaining: &mut usize,
    ) -> io::Result<()> {
        let mut selected = Selection::default();
        let mut dynamic_cube = [[0.0; 3]; 6];
        let (mins, maxs) = cell_bounds(representative);
        for light in lights {
            charge(remaining, 1)?;
            let leaf = self.world.leaf_at(light.origin, remaining)?;
            let Ok(cluster) = usize::try_from(self.world.leaf(leaf)?.cluster) else {
                continue;
            };
            let row = visible
                .get(cluster / 8)
                .ok_or_else(|| invalid("Settled dynamic light cluster is outside the PVS"))?;
            if row & (1 << (cluster % 8)) == 0
                || !light_overlaps_cell(light, representative, [mins, maxs], 0.0)
            {
                continue;
            }
            let Some(sample) = self.local_sample(light, representative, 1.0, remaining)? else {
                continue;
            };
            let luminance = light_luminance(light) * sample.attenuation;
            if luminance >= MIN_LIGHT {
                selected.insert(
                    RankedLight {
                        light,
                        luminance,
                        sample,
                        dynamic: true,
                    },
                    MERGE_RANK_LIMIT,
                    &mut dynamic_cube,
                    representative,
                );
            } else {
                sample.fold(&mut dynamic_cube, light);
            }
        }
        for light in selected.lights.into_iter().flatten() {
            normal.insert(light, MERGE_RANK_LIMIT, cube, representative);
        }
        for (destination, dynamic) in cube
            .iter_mut()
            .flatten()
            .zip(dynamic_cube.into_iter().flatten())
        {
            *destination += dynamic;
        }
        Ok(())
    }
}
