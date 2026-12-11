use std::io;

use crate::keyvalues::FlatBlock;

use super::styles::{field, integer};
use super::{
    AmbientCube, MERGE_RANK_LIMIT, MIN_LIGHT, Point, PointLighting, RankedLight, Selection,
    WorldLight, cell_bounds, charge, invalid, inverse_sqrt_refined, light_luminance,
    light_overlaps_cell, world_light_kind, world_point,
};

const MAX_LIGHTS: usize = 8;
const MAX_DETAIL_LIGHTS: usize = 4;
const NORMALIZE_EPSILON: f32 = 1e-10;
const NO_MODEL_ILLUMINATION: u8 = 2;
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

pub(super) fn read_entities(
    entities: &[FlatBlock],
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
        if let Some(light) = read(entity).map_err(|error| {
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

fn read(entity: &FlatBlock) -> io::Result<Option<WorldLight>> {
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
    let cone = field(entity, "_cone")?
        .unwrap_or("0")
        .trim_ascii()
        .parse::<f32>();
    if !matches!(cone, Ok(0.0)) {
        return Err(invalid(
            "Settled dynamic lights require point lights with zero outer cone",
        ));
    }
    let flags: u8 = integer(entity, "spawnflags")?;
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
    let radius = field(entity, "distance")?
        .unwrap_or_default()
        .trim_ascii()
        .parse::<f32>();
    let radius = radius
        .ok()
        .filter(|radius| (1.0..=512.0).contains(radius))
        .ok_or_else(|| invalid("Settled dynamic light distance must be from 1 to 512"))?;
    let origin = read_origin(field(entity, "origin")?.unwrap_or_default())?;
    let rgb = read_color(field(entity, "_light")?.unwrap_or_default())?;
    let scale = 2.0_f32.powi(exponent) / 255.0;
    Ok((flags & NO_MODEL_ILLUMINATION == 0).then(|| WorldLight {
        origin,
        intensity: rgb.map(|byte| f32::from(byte) * scale),
        kind: world_light_kind::POINT,
        radius,
        quadratic_attenuation: 1.0 / (radius * radius),
        ..WorldLight::default()
    }))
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

    pub fn sample(&self, origin: Point) -> io::Result<[f32; 3]> {
        if !world_point(origin) {
            return Err(invalid(
                "Settled detail lighting needs a finite, in-range native origin",
            ));
        }
        let mut sum = [0.0; 3];
        for light in &self.lights {
            let [x, y, z] = std::array::from_fn(|axis| light.origin[axis] - origin[axis]);
            let xy = x * x + y * y;
            let squared = xy + z * z;
            if squared > light.radius * light.radius {
                continue;
            }
            let direction_x = x * inverse_sqrt_refined((z * z + NORMALIZE_EPSILON) + xy);
            let falloff = 1.0 / (squared * light.quadratic_attenuation + f32::EPSILON);
            let ratio = direction_x.max(0.0) * falloff;
            if ratio > 0.0 {
                for (total, intensity) in sum.iter_mut().zip(light.intensity) {
                    *total += intensity * ratio;
                }
            }
        }
        Ok(sum)
    }
}

fn read_origin(value: &str) -> io::Result<Point> {
    let error = || invalid("Settled dynamic light origin needs three finite world coordinates");
    let mut values = value.split_ascii_whitespace();
    let mut origin = [0.0; 3];
    for coordinate in &mut origin {
        *coordinate = values
            .next()
            .and_then(|value| value.parse().ok())
            .ok_or_else(error)?;
    }
    if values.next().is_some() || !world_point(origin) {
        return Err(error());
    }
    Ok(origin)
}

fn read_color(value: &str) -> io::Result<[u8; 3]> {
    let error =
        || invalid("Settled dynamic light _light needs three byte channels and optional alpha");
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
