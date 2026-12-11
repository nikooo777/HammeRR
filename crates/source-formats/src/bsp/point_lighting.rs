use std::io;

use super::{
    Bsp, LUMP_COUNT, Leaf, LeafAmbient, LeafAmbientIndex, LeafAmbientSample, LightingKind,
    MAX_VISIBILITY_BYTES, Record, Visibility, VisibilityKind, WorldLight, invalid, leaf_flags,
    lump, world_light_kind,
    world_trace::{MASK_OPAQUE, WorldOpaqueTrace},
};

mod dynamic;
mod styles;
pub use dynamic::SettledDetailLights;
pub use styles::AuthoredLightStyles;
use styles::{MAX_STYLE_UNITS, NORMAL_STYLE_UNITS, STYLE_UNIT_SCALE};

const MAX_SELECTED_LIGHTS: usize = 4;
const MERGE_RANK_LIMIT: f32 = 100_000.0;
const CELL_AXES: [i32; 3] = [32, 32, 128];
const LEAF_MARGIN: f32 = 0.5;
const SHADOW_TOLERANCE: f32 = 8.0;
const MIN_LIGHT: f32 = 0.0002;
const SURFACE_FACING_MIN: f32 = 0.01;
const LDR_RADIUS_LIGHT_LEVEL: f32 = 0.03;
const HDR_RADIUS_LIGHT_LEVEL: f32 = 0.015;
const DEFAULT_LIGHT_RADIUS: f32 = 2000.0;
const STYLE_ZERO_SCALE: f32 = NORMAL_STYLE_UNITS as f32 * STYLE_UNIT_SCALE;
const DIRECTION_EPSILON: f32 = 1e-10;
const BYTE_MAX: f32 = u8::MAX as f32;

type Point = [f32; 3];
type AmbientCube = [[f32; 3]; 6];

struct LightingPoint<'a> {
    leaf: &'a Leaf,
    actual: Point,
    representative: Point,
}

enum StyleValues<'a> {
    Frozen(&'a [f32; 64]),
    Authored(&'a [u16; 64]),
}

pub struct PointLighting {
    world: WorldOpaqueTrace,
    pvs: Option<VisibilityRows>,
    dynamic_lights: Vec<WorldLight>,
    ldr: ChannelLighting,
    hdr: Option<ChannelLighting>,
}

struct ChannelLighting {
    indices: Vec<LeafAmbientIndex>,
    probes: Vec<LeafAmbientSample>,
    lights: Vec<WorldLight>,
    has_local_lights: bool,
    has_direct_sky: bool,
    style_ids: u64,
}

#[derive(Debug)]
struct VisibilityRows {
    bytes: Vec<u8>,
    clusters: usize,
}

impl PointLighting {
    pub fn from_bsp_controlled(
        bsp: &Bsp,
        authored_styles: Option<&mut AuthoredLightStyles>,
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        checkpoint()?;
        if !cfg!(target_arch = "x86_64") {
            return Err(invalid("Compiled particle lighting requires x86-64"));
        }
        if bsp.lumps.len() != LUMP_COUNT {
            return Err(invalid(
                "Compiled lighting requires a complete BSP lump table",
            ));
        }
        if bsp.lump(lump::LEAFS).version != Leaf::VERSION {
            return Err(invalid("Compiled lighting requires version-1 leaves"));
        }

        let mut ldr = ChannelLighting::read(bsp, LightingKind::Ldr, checkpoint)
            .map_err(|error| channel_error(LightingKind::Ldr, error))?;
        let has_hdr = !bsp.lump(lump::FACES_HDR).data.is_empty()
            || !bsp.lump(lump::LIGHTING_HDR).data.is_empty();
        let mut hdr = has_hdr
            .then(|| {
                ChannelLighting::read(bsp, LightingKind::Hdr, checkpoint)
                    .map_err(|error| channel_error(LightingKind::Hdr, error))
            })
            .transpose()?;

        let dynamic_lights =
            authored_styles.map_or_else(Vec::new, AuthoredLightStyles::take_dynamic_lights);
        let pvs = if ldr.has_local_lights
            || hdr.as_ref().is_some_and(|hdr| hdr.has_local_lights)
            || !dynamic_lights.is_empty()
        {
            let kind = if ldr.has_local_lights || !dynamic_lights.is_empty() {
                LightingKind::Ldr
            } else {
                LightingKind::Hdr
            };
            Some(VisibilityRows::read(bsp).map_err(|error| channel_error(kind, error))?)
        } else {
            None
        };
        let clusters = pvs.as_ref().map_or(0, |rows| rows.clusters);
        ldr.prepare_lights(LDR_RADIUS_LIGHT_LEVEL, clusters, checkpoint)
            .map_err(|error| channel_error(LightingKind::Ldr, error))?;
        if let Some(hdr) = &mut hdr {
            hdr.prepare_lights(HDR_RADIUS_LIGHT_LEVEL, clusters, checkpoint)
                .map_err(|error| channel_error(LightingKind::Hdr, error))?;
        }
        let has_direct_sky =
            ldr.has_direct_sky || hdr.as_ref().is_some_and(|hdr| hdr.has_direct_sky);
        checkpoint()?;
        Ok(Self {
            world: bsp.world_opaque_trace_controlled(has_direct_sky, checkpoint)?,
            pvs,
            dynamic_lights,
            ldr,
            hdr,
        })
    }

    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>() - size_of::<WorldOpaqueTrace>()
            + self.world.retained_bytes()
            + self.pvs.as_ref().map_or(0, |rows| rows.bytes.capacity())
            + self.dynamic_lights.capacity() * size_of::<WorldLight>()
            + self.ldr.retained_bytes()
            + self.hdr.as_ref().map_or(0, ChannelLighting::retained_bytes)
    }

    pub fn available_styles(&self, kind: LightingKind) -> Option<Vec<u8>> {
        let ids = self.channel(kind)?.style_ids;
        Some((0..64).filter(|&style| ids & (1 << style) != 0).collect())
    }

    fn channel(&self, kind: LightingKind) -> Option<&ChannelLighting> {
        match kind {
            LightingKind::Ldr => Some(&self.ldr),
            LightingKind::Hdr => self.hdr.as_ref(),
        }
    }

    pub fn sample(
        &self,
        kind: LightingKind,
        point: Point,
        gains: &[f32; 64],
        remaining: &mut usize,
    ) -> io::Result<[u8; 3]> {
        self.sample_with_styles(kind, point, StyleValues::Frozen(gains), remaining)
    }

    pub fn sample_authored(
        &self,
        kind: LightingKind,
        point: Point,
        values: &[u16; 64],
        remaining: &mut usize,
    ) -> io::Result<[u8; 3]> {
        self.sample_with_styles(kind, point, StyleValues::Authored(values), remaining)
    }

    fn sample_with_styles(
        &self,
        kind: LightingKind,
        point: Point,
        values: StyleValues<'_>,
        remaining: &mut usize,
    ) -> io::Result<[u8; 3]> {
        let channel = self.channel(kind).ok_or_else(|| {
            channel_error(
                kind,
                invalid("The BSP has no prepared lighting for this channel"),
            )
        })?;
        if !world_point(point) {
            return Err(invalid(
                "Compiled lighting needs a finite, in-range world position",
            ));
        }
        let authored_gains;
        let (gains, dynamic_lights) = match values {
            StyleValues::Frozen(gains) => {
                if gains[0] != 1.0 || gains[1..].iter().any(|gain| !(0.0..=2.0).contains(gain)) {
                    return Err(invalid(
                        "Compiled lighting uses Normal gain 1 and finite style gains from 0 to 2",
                    ));
                }
                (gains, &[][..])
            }
            StyleValues::Authored(values) => {
                if values[0] != NORMAL_STYLE_UNITS
                    || values[1..].iter().any(|&units| units > MAX_STYLE_UNITS)
                {
                    return Err(invalid(
                        "Authored light styles require 264 Normal units and 0–550 units per style",
                    ));
                }
                authored_gains = values.map(|units| f32::from(units) * STYLE_UNIT_SCALE);
                (&authored_gains, self.dynamic_lights.as_slice())
            }
        };
        let world = &self.world;
        let leaf_index = world.leaf_at(point, remaining)?;
        let leaf = world.leaf(leaf_index)?;
        if leaf.contents & MASK_OPAQUE != 0 {
            return Err(invalid(
                "Compiled lighting point is inside opaque world geometry",
            ));
        }
        let representative = self.representative(point, leaf_index, world, remaining)?;
        let mut cube = self.ambient(channel, leaf_index, representative, remaining)?;
        self.fold_lights(
            channel,
            &mut cube,
            LightingPoint {
                leaf,
                actual: point,
                representative,
            },
            gains,
            dynamic_lights,
            remaining,
        )?;
        quantize(cube)
    }

    fn representative(
        &self,
        point: Point,
        leaf_index: usize,
        world: &WorldOpaqueTrace,
        remaining: &mut usize,
    ) -> io::Result<Point> {
        let (mins, maxs) = cell_bounds(point);
        let center = std::array::from_fn(|axis| (mins[axis] + maxs[axis]) * 0.5);
        let center_leaf = world.leaf_at(center, remaining)?;
        if center_leaf == leaf_index || world.leaf(center_leaf)?.contents & MASK_OPAQUE == 0 {
            let candidate = if center_leaf == leaf_index {
                center
            } else {
                constrain_to_leaf(point, center, world, remaining)?
            };
            let hit = world.trace_segment(point, candidate, remaining)?;
            if hit.start_solid {
                return Ok(point);
            }
            if hit.fraction == 1.0 {
                return Ok(candidate);
            }
        }
        let horizontal = [center[0], center[1], point[2]];
        let candidate = constrain_to_leaf(point, horizontal, world, remaining)?;
        if world.trace_segment(point, candidate, remaining)?.fraction == 1.0 {
            return Ok(candidate);
        }
        Ok(point)
    }

    fn ambient(
        &self,
        channel: &ChannelLighting,
        mut leaf_index: usize,
        point: Point,
        remaining: &mut usize,
    ) -> io::Result<AmbientCube> {
        let mut index = *channel.indices.get(leaf_index).ok_or_else(|| {
            invalid("Compiled lighting references a leaf outside its ambient table")
        })?;
        if index.sample_count == 0 && index.first_sample != 0 {
            leaf_index = usize::from(index.first_sample);
            index = channel.indices[leaf_index];
        }
        let mut cube = [[0.0; 3]; 6];
        if index.sample_count == 0 {
            return Ok(cube);
        }
        let leaf = self.world.leaf(leaf_index)?;
        if leaf.mins.iter().zip(leaf.maxs).any(|(&min, max)| max < min) {
            return Err(invalid("Compiled ambient probe leaf has reversed bounds"));
        }
        let first = usize::from(index.first_sample);
        let count = usize::from(index.sample_count);
        charge(remaining, count)?;
        let center_from_point: Point = std::array::from_fn(|axis| {
            (f32::from(leaf.maxs[axis]) + f32::from(leaf.mins[axis])) * 0.5 - point[axis]
        });
        let half_extent: Point = std::array::from_fn(|axis| {
            (f32::from(leaf.maxs[axis]) - f32::from(leaf.mins[axis])) * 0.5
        });
        let mut total_weight = 0.0;
        for probe in &channel.probes[first..first + count] {
            let [x, y, z]: Point = std::array::from_fn(|axis| {
                let extent = half_extent[axis];
                let offset = f32::from(probe.position[axis]) * extent * (2.0 / BYTE_MAX) - extent;
                offset + center_from_point[axis]
            });
            let weight = 1.0 / (((z * z + 1.0) + y * y) + x * x);
            total_weight += weight;
            for (destination, color) in cube.iter_mut().zip(probe.cube) {
                let scale = (2.0_f64.powi(i32::from(color.exponent)) / f64::from(u8::MAX)) as f32;
                for (channel, byte) in destination.iter_mut().zip(color.rgb) {
                    let linear = (f32::from(byte) * BYTE_MAX) * scale;
                    *channel += linear * weight;
                }
            }
        }
        let inverse_weight = 1.0 / total_weight;
        for channel in cube.iter_mut().flatten() {
            *channel *= inverse_weight;
        }
        Ok(cube)
    }

    fn fold_lights(
        &self,
        channel: &ChannelLighting,
        cube: &mut AmbientCube,
        point: LightingPoint<'_>,
        gains: &[f32; 64],
        dynamic_lights: &[WorldLight],
        remaining: &mut usize,
    ) -> io::Result<()> {
        let LightingPoint {
            leaf,
            actual,
            representative,
        } = point;
        let world = &self.world;
        let visible = if channel.has_local_lights || !dynamic_lights.is_empty() {
            let pvs = self
                .pvs
                .as_ref()
                .ok_or_else(|| invalid("Compiled lighting requires a PVS for local lights"))?;
            Some(pvs.visible(leaf, remaining)?)
        } else {
            None
        };
        let mut admit_sun = channel.has_direct_sky
            && world
                .leaf(world.leaf_at(representative, remaining)?)?
                .flags()
                & (leaf_flags::SKY | leaf_flags::SKY2D)
                != 0;
        let (mins, maxs) = cell_bounds(representative);
        let upper_from_point = std::array::from_fn(|axis| maxs[axis] - representative[axis]);
        let cell_radius = squared_length(upper_from_point).sqrt();
        let styles =
            channel.marked_styles(representative, [mins, maxs], cell_radius, gains, remaining)?;
        let mut normal = Selection::default();
        let mut styled = Selection::default();
        let mut styled_cube = [[0.0; 3]; 6];
        for light in &channel.lights {
            charge(remaining, 1)?;
            let gain = gains[light.style as usize];
            if styles & (1 << light.style) == 0 {
                continue;
            }
            let sample = if light.kind == world_light_kind::SKY {
                if !admit_sun {
                    continue;
                }
                let Some(sample) = PointSample::sun(light, representative, world, remaining)?
                else {
                    continue;
                };
                admit_sun = false;
                sample
            } else {
                let visible = visible
                    .as_ref()
                    .ok_or_else(|| invalid("Compiled local lighting has no PVS row"))?;
                let cluster = light.cluster as usize;
                if visible[cluster / 8] & (1 << (cluster % 8)) == 0 {
                    continue;
                }
                if !light_overlaps_cell(light, representative, [mins, maxs], cell_radius) {
                    continue;
                }
                let Some(sample) = self.local_sample(light, representative, gain, remaining)?
                else {
                    continue;
                };
                sample
            };
            let luminance = light_luminance(light) * sample.attenuation;
            if !luminance.is_finite() {
                return Err(invalid("Compiled world light rank is nonfinite"));
            }
            let (layers, ambient) = if light.style == 0 {
                (&mut normal, &mut *cube)
            } else {
                (&mut styled, &mut styled_cube)
            };
            if light.kind == world_light_kind::SURFACE || luminance >= MIN_LIGHT {
                layers.insert(
                    RankedLight {
                        light,
                        luminance,
                        sample,
                        dynamic: false,
                    },
                    luminance,
                    ambient,
                    representative,
                );
            } else {
                sample.fold(ambient, light);
            }
        }
        for light in styled.lights.into_iter().flatten() {
            normal.insert(light, MERGE_RANK_LIMIT, cube, representative);
        }
        if styles != 1 {
            for (destination, styled) in cube
                .iter_mut()
                .flatten()
                .zip(styled_cube.into_iter().flatten())
            {
                *destination += styled;
            }
        }
        if !dynamic_lights.is_empty() {
            let visible = visible
                .as_deref()
                .ok_or_else(|| invalid("Settled dynamic lighting has no PVS row"))?;
            self.merge_dynamic_lights(
                dynamic_lights,
                visible,
                representative,
                &mut normal,
                cube,
                remaining,
            )?;
        }
        for RankedLight { light, dynamic, .. } in normal.lights.into_iter().flatten() {
            // GetLightForPoint uses the cache cubes for converted dynamic lights.
            if dynamic {
                continue;
            }
            let sample = if light.kind == world_light_kind::SKY {
                PointSample::sun(light, actual, world, remaining)?
            } else {
                PointSample::at(light, actual, false, gains[light.style as usize])?
            };
            if let Some(sample) = sample {
                sample.fold(cube, light);
            }
        }
        Ok(())
    }

    fn local_sample(
        &self,
        light: &WorldLight,
        representative: Point,
        gain: f32,
        remaining: &mut usize,
    ) -> io::Result<Option<PointSample>> {
        let Some(sample) = PointSample::at(light, representative, true, gain)? else {
            return Ok(None);
        };
        let hit = self
            .world
            .trace_segment(representative, light.origin, remaining)?;
        let remaining_distance =
            (sample.shadow_length_squared * (1.0 - hit.fraction)) * sample.inverse_length;
        Ok((remaining_distance <= SHADOW_TOLERANCE).then_some(sample))
    }
}

impl ChannelLighting {
    fn marked_styles(
        &self,
        point: Point,
        bounds: [Point; 2],
        radius: f32,
        gains: &[f32; 64],
        remaining: &mut usize,
    ) -> io::Result<u64> {
        let enabled = gains
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, gain)| **gain > 0.0)
            .fold(0, |mask, (style, _)| mask | (1 << style));
        let mut pending = self.style_ids & enabled;
        for light in &self.lights {
            if pending == 0 {
                break;
            }
            charge(remaining, 1)?;
            let bit = 1 << light.style;
            if pending & bit != 0
                && light_overlaps_cell(light, point, bounds, radius)
                && PointSample::at(light, point, true, 1.0)?.is_some()
            {
                pending &= !bit;
            }
        }
        Ok(1 | (self.style_ids & enabled & !pending))
    }

    fn read(
        bsp: &Bsp,
        kind: LightingKind,
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        if kind == LightingKind::Hdr {
            if bsp.version != 20 {
                return Err(invalid("HDR compiled lighting requires BSP version 20"));
            }
            if bsp.lump(lump::FACES_HDR).data.is_empty() || bsp.lighting(kind)?.is_none() {
                return Err(invalid("HDR requires both FACE and lightmap data"));
            }
        }
        let Some(LeafAmbient::Indexed { indices, samples }) = bsp.leaf_ambient(kind)? else {
            return Err(invalid("Compiled lighting requires indexed ambient probes"));
        };
        checkpoint()?;
        let lights = bsp.world_lights(kind)?;
        if kind == LightingKind::Hdr && (samples.is_empty() || lights.is_empty()) {
            return Err(invalid(
                "HDR requires nonempty ambient samples and world lights",
            ));
        }
        Ok(Self {
            has_local_lights: lights.iter().any(is_local_light),
            has_direct_sky: lights
                .iter()
                .any(|light| light.kind == world_light_kind::SKY),
            indices,
            probes: samples,
            lights,
            style_ids: 1,
        })
    }

    fn prepare_lights(
        &mut self,
        radius_light_level: f32,
        clusters: usize,
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        for (ordinal, light) in self.lights.iter_mut().enumerate() {
            checkpoint()?;
            prepare_light(light, radius_light_level, clusters)
                .map_err(|error| invalid(format!("World light {ordinal}: {error}")))?;
            self.style_ids |= 1 << light.style;
        }
        self.lights
            .retain(|light| light.kind != world_light_kind::SKY_AMBIENT);
        Ok(())
    }

    fn retained_bytes(&self) -> usize {
        self.indices.capacity() * size_of::<LeafAmbientIndex>()
            + self.probes.capacity() * size_of::<LeafAmbientSample>()
            + self.lights.capacity() * size_of::<WorldLight>()
    }
}

impl VisibilityRows {
    fn read(bsp: &Bsp) -> io::Result<Self> {
        let bytes = &bsp.lump(lump::VISIBILITY).data;
        if bytes.len() > MAX_VISIBILITY_BYTES || bsp.is_compressed(lump::VISIBILITY) {
            return Err(invalid(
                "Compiled lighting requires uncompressed, bounded PVS data",
            ));
        }
        let visibility = bsp
            .visibility()?
            .ok_or_else(|| invalid("Compiled lighting requires a PVS for local world lights"))?;
        Ok(Self {
            bytes: bytes.clone(),
            clusters: visibility.clusters(),
        })
    }

    fn visible(&self, leaf: &Leaf, remaining: &mut usize) -> io::Result<Vec<u8>> {
        let cluster = usize::try_from(leaf.cluster)
            .map_err(|_| invalid("Compiled lighting needs a world leaf with a PVS cluster"))?;
        charge(remaining, self.clusters * 2 + self.clusters.div_ceil(8) * 2)?;
        Visibility::parse(&self.bytes)?.row(cluster, VisibilityKind::Visible)
    }
}

fn channel_error(kind: LightingKind, error: io::Error) -> io::Error {
    let name = match kind {
        LightingKind::Ldr => "LDR",
        LightingKind::Hdr => "HDR",
    };
    io::Error::new(error.kind(), format!("{name} channel: {error}"))
}

#[derive(Clone, Copy)]
struct RankedLight<'a> {
    light: &'a WorldLight,
    luminance: f32,
    sample: PointSample,
    dynamic: bool,
}

#[derive(Default)]
struct Selection<'a> {
    lights: [Option<RankedLight<'a>>; MAX_SELECTED_LIGHTS],
    count: usize,
}

impl<'a> Selection<'a> {
    fn insert(
        &mut self,
        candidate: RankedLight<'a>,
        rank_limit: f32,
        cube: &mut AmbientCube,
        representative: Point,
    ) {
        if self.count < MAX_SELECTED_LIGHTS {
            self.lights[self.count] = Some(candidate);
            self.count += 1;
        } else if let Some(slot) = weakest_below(&self.lights, rank_limit) {
            let evicted = self.lights[slot].replace(candidate).unwrap();
            if evicted.light.kind != world_light_kind::SKY {
                let attenuation = evicted.luminance / light_luminance(evicted.light);
                let delta = light_delta(evicted.light, representative);
                PointSample::from_delta(delta, attenuation).fold(cube, evicted.light);
            }
        } else {
            candidate.sample.fold(cube, candidate.light);
        }
    }
}

fn weakest_below(selected: &[Option<RankedLight<'_>>], mut limit: f32) -> Option<usize> {
    let mut slot = None;
    for (index, selected) in selected.iter().enumerate() {
        if let Some(selected) = selected
            && selected.luminance < limit
        {
            slot = Some(index);
            limit = selected.luminance;
        }
    }
    slot
}

fn light_luminance(light: &WorldLight) -> f32 {
    let [red, green, blue] = light.intensity;
    (0.587 * green + 0.299 * red) + 0.114 * blue
}

fn light_delta(light: &WorldLight, point: Point) -> Point {
    std::array::from_fn(|axis| light.origin[axis] - point[axis])
}

#[derive(Clone, Copy)]
struct PointSample {
    direction: Point,
    attenuation: f32,
    shadow_length_squared: f32,
    inverse_length: f32,
}

impl PointSample {
    fn at(
        light: &WorldLight,
        point: Point,
        ignore_radius: bool,
        gain: f32,
    ) -> io::Result<Option<Self>> {
        let delta = light_delta(light, point);
        if light.kind == world_light_kind::SURFACE {
            let [x, y, z] = delta;
            let xy = y * y + x * x;
            if z * z + xy > light.radius * light.radius {
                return Ok(None);
            }
            let attenuation = surface_reciprocal(((xy + DIRECTION_EPSILON) + z * z).max(1.0));
            return Ok(Some(Self::from_delta(delta, attenuation)));
        }
        let distance_squared = squared_length(delta);
        let distance = distance_squared.sqrt();
        if !ignore_radius && light.radius != 0.0 && distance > light.radius {
            return Ok(None);
        }
        let divisor = (distance_squared * light.quadratic_attenuation + light.constant_attenuation)
            + distance * light.linear_attenuation;
        if !divisor.is_finite() || divisor <= 0.0 {
            return Err(invalid(
                "Compiled local-light attenuation cannot be computed",
            ));
        }
        let attenuation = (STYLE_ZERO_SCALE / divisor) * gain;
        let peak = light.intensity[0]
            .max(light.intensity[1])
            .max(light.intensity[2]);
        let brightest = peak * attenuation;
        if !brightest.is_finite() {
            return Err(invalid("Compiled local-light attenuation is nonfinite"));
        }
        if brightest < MIN_LIGHT {
            return Ok(None);
        }
        Ok(Some(Self::from_delta(delta, attenuation)))
    }

    fn from_delta(delta: Point, attenuation: f32) -> Self {
        let [x, y, z] = delta;
        let shadow_length_squared = (z * z + DIRECTION_EPSILON) + (x * x + y * y);
        let inverse_length = inverse_sqrt_refined(shadow_length_squared);
        Self {
            direction: delta.map(|component| component * inverse_length),
            attenuation,
            shadow_length_squared,
            inverse_length,
        }
    }

    fn sun(
        light: &WorldLight,
        point: Point,
        world: &WorldOpaqueTrace,
        remaining: &mut usize,
    ) -> io::Result<Option<Self>> {
        let direction = light.normal.map(|component| -component);
        if !world.trace_reaches_sky(point, direction, remaining)? {
            return Ok(None);
        }
        Ok(Some(Self {
            direction,
            attenuation: 1.0,
            shadow_length_squared: 0.0,
            inverse_length: 0.0,
        }))
    }

    fn fold(&self, cube: &mut AmbientCube, light: &WorldLight) {
        let mut angular = if light.kind == world_light_kind::SKY {
            let [x, y, z] = self.direction;
            let [nx, ny, nz] = light.normal;
            (-((z * nz + y * ny) + x * nx)).max(0.0)
        } else {
            squared_length(self.direction)
        };
        if light.kind == world_light_kind::SURFACE {
            let [x, y, z] = self.direction;
            let [nx, ny, nz] = light.normal;
            let facing = -((ny * y + nx * x) + nz * z);
            if facing <= SURFACE_FACING_MIN {
                return;
            }
            angular *= facing;
        } else if light.kind == world_light_kind::SPOT {
            let cosine = -dot(self.direction, light.normal);
            if cosine <= light.stop_dot2 {
                return;
            }
            if cosine < light.stop_dot {
                let fringe = (cosine - light.stop_dot2) / (light.stop_dot - light.stop_dot2);
                angular *= if light.exponent == 1.0 {
                    fringe
                } else {
                    fringe.powf(light.exponent)
                };
            }
        }
        let angular = angular * self.attenuation;
        for (axis, component) in self.direction.into_iter().enumerate() {
            let side = axis * 2 + usize::from(component < 0.0);
            let weight = component.abs() * angular;
            for (channel, intensity) in cube[side].iter_mut().zip(light.intensity) {
                *channel += intensity * weight;
            }
        }
    }
}

fn light_overlaps_cell(
    light: &WorldLight,
    center: Point,
    [mins, maxs]: [Point; 2],
    cell_radius: f32,
) -> bool {
    if light.kind == world_light_kind::SURFACE {
        return cone_overlaps_cell(light, center, cell_radius, 0.0);
    }
    let gap = std::array::from_fn(|axis| {
        let source = light.origin[axis];
        source - source.clamp(mins[axis], maxs[axis])
    });
    squared_length(gap) <= light.radius * light.radius
        && (light.kind != world_light_kind::SPOT
            || cone_overlaps_cell(light, center, cell_radius, light.stop_dot2))
}

fn cone_overlaps_cell(light: &WorldLight, center: Point, cell_radius: f32, cosine: f32) -> bool {
    let from_source = std::array::from_fn(|axis| center[axis] - light.origin[axis]);
    let distance = squared_length(from_source).sqrt();
    if distance > light.radius + cell_radius {
        return false;
    }
    let sine = cosine.acos().sin();
    let offset = cell_radius / sine;
    let widened = std::array::from_fn(|axis| offset * light.normal[axis] + from_source[axis]);
    if dot(widened, light.normal) < squared_length(widened).sqrt() * cosine {
        return false;
    }
    distance * sine > -dot(from_source, light.normal) || distance <= cell_radius
}

fn quantize(cube: AmbientCube) -> io::Result<[u8; 3]> {
    let [c0, c1, c2, c3, c4, c5] = cube;
    let average = [
        ((c5[0] + c4[0]) + (c1[0] + c0[0])) + (c3[0] + c2[0]),
        (c3[1] + c0[1]) + ((c4[1] + c5[1]) + (c2[1] + c1[1])),
        ((c4[2] + c5[2]) + (c1[2] + c0[2])) + (c2[2] + c3[2]),
    ]
    .map(|sum| sum * (1.0 / 6.0));
    if average.iter().any(|value| !value.is_finite()) {
        return Err(invalid("Compiled lighting produced a nonfinite result"));
    }
    Ok(average.map(|value| (value.min(1.0) * BYTE_MAX) as u8))
}

fn constrain_to_leaf(
    point: Point,
    mut candidate: Point,
    world: &WorldOpaqueTrace,
    remaining: &mut usize,
) -> io::Result<Point> {
    let (mut reference, nodes, planes) = world.world_tree();
    for _ in 0..=nodes.len() {
        if reference < 0 {
            return Ok(candidate);
        }
        charge(remaining, 1)?;
        let node = nodes
            .get(reference as usize)
            .ok_or_else(|| invalid("Compiled lighting references an unknown world node"))?;
        let plane = planes
            .get(node.plane as usize)
            .ok_or_else(|| invalid("Compiled lighting references an unknown world plane"))?;
        let [nx, ny, nz] = plane.normal;
        let (point_distance, candidate_distance) = if (0..3).contains(&plane.kind) {
            let axis = plane.kind as usize;
            (point[axis] - plane.dist, candidate[axis] - plane.dist)
        } else {
            (
                ((point[2] * nz - plane.dist) + point[1] * ny) + point[0] * nx,
                ((candidate[2] * nz - plane.dist) + candidate[0] * nx) + candidate[1] * ny,
            )
        };
        let back = point_distance < 0.0;
        reference = node.children[usize::from(back)];
        let correction = if back && candidate_distance > 0.0 {
            -(candidate_distance + LEAF_MARGIN)
        } else if !back && candidate_distance < 0.0 {
            LEAF_MARGIN - candidate_distance
        } else {
            continue;
        };
        for (value, normal) in candidate.iter_mut().zip(plane.normal) {
            *value += correction * normal;
        }
        if !world_point(candidate) {
            return Err(invalid(
                "Compiled lighting could not constrain the cache-cell point",
            ));
        }
    }
    Err(invalid("Compiled lighting world tree contains a cycle"))
}

fn is_local_light(light: &WorldLight) -> bool {
    matches!(
        light.kind,
        world_light_kind::POINT | world_light_kind::SPOT | world_light_kind::SURFACE
    )
}

fn prepare_light(
    light: &mut WorldLight,
    radius_light_level: f32,
    clusters: usize,
) -> io::Result<()> {
    if !(0..64).contains(&light.style) || light.flags != 0 {
        return Err(invalid(
            "Compiled lighting requires unflagged world lights with style IDs 0–63",
        ));
    }
    if light.style != 0 && !matches!(light.kind, world_light_kind::POINT | world_light_kind::SPOT) {
        return Err(invalid(
            "Compiled lighting only supports non-Normal styles on point lights and spotlights",
        ));
    }
    match light.kind {
        world_light_kind::POINT => prepare_local_light(light, radius_light_level, clusters),
        world_light_kind::SPOT => {
            prepare_spot_cone(light)?;
            prepare_local_light(light, radius_light_level, clusters)
        }
        world_light_kind::SURFACE => {
            validate_local_light(light, clusters)?;
            if !normalized(light.normal) || light.radius <= 0.0 || light.intensity == [0.0; 3] {
                return Err(invalid(
                    "Surface world light needs a unit direction, positive radius and nonzero intensity",
                ));
            }
            Ok(())
        }
        world_light_kind::SKY | world_light_kind::SKY_AMBIENT => {
            if light.cluster != -1
                || !world_point(light.origin)
                || light
                    .intensity
                    .into_iter()
                    .any(|value| !value.is_finite() || value < 0.0)
                || (light.kind == world_light_kind::SKY && !normalized(light.normal))
            {
                return Err(invalid("Compiled sky world light has invalid fields"));
            }
            Ok(())
        }
        _ => Err(invalid(
            "Compiled lighting supports point lights, spotlights, surface lights and sky",
        )),
    }
}

fn normalized(vector: Point) -> bool {
    (squared_length(vector) - 1.0).abs() <= 0.001
}

fn prepare_spot_cone(light: &mut WorldLight) -> io::Result<()> {
    if !normalized(light.normal)
        || !(0.0..1.0).contains(&light.stop_dot2)
        || !(light.stop_dot2..=1.0).contains(&light.stop_dot)
        || !light.exponent.is_finite()
        || light.exponent < 0.0
    {
        return Err(invalid(
            "Spotlight needs a unit direction, a nondegenerate cone and a nonnegative exponent",
        ));
    }
    if light.exponent == 0.0 {
        light.exponent = 1.0;
    }
    Ok(())
}

fn prepare_local_light(
    light: &mut WorldLight,
    radius_light_level: f32,
    clusters: usize,
) -> io::Result<()> {
    validate_local_light(light, clusters)?;
    let factors = [
        light.constant_attenuation,
        light.linear_attenuation,
        light.quadratic_attenuation,
    ];
    if factors == [0.0; 3] {
        light.quadratic_attenuation = 1.0;
    }
    if light.radius == 0.0 {
        let radius = inferred_radius(light, radius_light_level)?;
        if !(radius * radius).is_finite() {
            return Err(invalid(
                "Local light radius exceeds finite Source arithmetic",
            ));
        }
        light.radius = radius;
    }
    Ok(())
}

fn validate_local_light(light: &WorldLight, clusters: usize) -> io::Result<()> {
    if !world_point(light.origin) || !(0..clusters as i32).contains(&light.cluster) {
        return Err(invalid(
            "Local light needs an in-range origin and PVS cluster",
        ));
    }
    if [
        light.radius,
        light.constant_attenuation,
        light.linear_attenuation,
        light.quadratic_attenuation,
    ]
    .into_iter()
    .chain(light.intensity)
    .any(|value| !value.is_finite() || value < 0.0)
    {
        return Err(invalid(
            "Local light needs finite nonnegative intensity, attenuation and radius",
        ));
    }
    if !(light.radius * light.radius).is_finite() {
        return Err(invalid(
            "Local light radius exceeds finite Source arithmetic",
        ));
    }
    Ok(())
}

fn inferred_radius(light: &WorldLight, radius_light_level: f32) -> io::Result<f32> {
    let magnitude = squared_length(light.intensity).sqrt() / radius_light_level;
    if !magnitude.is_finite() {
        return Err(invalid(
            "Local light intensity exceeds finite Source radius arithmetic",
        ));
    }
    let constant = light.constant_attenuation;
    let linear = light.linear_attenuation;
    let quadratic = light.quadratic_attenuation;
    if quadratic == 0.0 {
        if linear == 0.0 {
            return Ok(DEFAULT_LIGHT_RADIUS);
        }
        return Ok((magnitude - constant) / linear);
    }
    let discriminant = linear * linear - (4.0 * quadratic) * (constant - magnitude);
    if !discriminant.is_finite() {
        return Err(invalid(
            "Local light attenuation exceeds finite Source radius arithmetic",
        ));
    }
    if discriminant < 0.0 {
        return Ok(DEFAULT_LIGHT_RADIUS);
    }
    Ok((((discriminant.sqrt() - linear) * 0.5) / quadratic).max(0.0))
}

fn squared_length(point: Point) -> f32 {
    dot(point, point)
}

fn dot(a: Point, b: Point) -> f32 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cell_bounds(point: Point) -> (Point, Point) {
    let min = std::array::from_fn(|axis| {
        let coordinate = point[axis];
        let truncated = coordinate.abs() as i32;
        let signed = if coordinate < 0.0 {
            !truncated
        } else {
            truncated
        };
        (signed & !(CELL_AXES[axis] - 1)) as f32
    });
    let max = std::array::from_fn(|axis| min[axis] + CELL_AXES[axis] as f32);
    (min, max)
}

fn world_point(point: Point) -> bool {
    point
        .iter()
        .all(|value| (f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(value))
}

fn charge(remaining: &mut usize, work: usize) -> io::Result<()> {
    *remaining = remaining
        .checked_sub(work)
        .ok_or_else(|| invalid("Compiled point lighting exhausted its work budget"))?;
    Ok(())
}

#[cfg(target_arch = "x86_64")]
pub(super) fn inverse_sqrt_refined(value: f32) -> f32 {
    use core::arch::x86_64::{_mm_cvtss_f32, _mm_rsqrt_ss, _mm_set_ss};

    // SSE is guaranteed by x86-64.
    let estimate = unsafe { _mm_cvtss_f32(_mm_rsqrt_ss(_mm_set_ss(value))) };
    let correction = (3.0 - (estimate * estimate) * value) * 0.5;
    estimate * correction
}

#[cfg(not(target_arch = "x86_64"))]
pub(super) fn inverse_sqrt_refined(_: f32) -> f32 {
    unreachable!("PointLighting rejects targets without x86-64")
}

#[cfg(target_arch = "x86_64")]
fn surface_reciprocal(value: f32) -> f32 {
    use core::arch::x86_64::{_mm_cvtss_f32, _mm_rcp_ss, _mm_set_ss};

    unsafe { _mm_cvtss_f32(_mm_rcp_ss(_mm_set_ss(value))) }
}

#[cfg(not(target_arch = "x86_64"))]
fn surface_reciprocal(_: f32) -> f32 {
    unreachable!("PointLighting rejects targets without x86-64")
}
