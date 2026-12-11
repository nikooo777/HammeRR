use std::io;

use super::{
    Bsp, LUMP_COUNT, Leaf, LeafAmbient, LeafAmbientIndex, LeafAmbientSample, LightingKind,
    MAX_VISIBILITY_BYTES, Record, Visibility, VisibilityKind, WorldLight, invalid, leaf_flags,
    lump, world_light_kind,
    world_trace::{MASK_OPAQUE, WorldOpaqueTrace},
};

const MAX_SELECTED_LIGHTS: usize = 4;
const CELL_AXES: [i32; 3] = [32, 32, 128];
const LEAF_MARGIN: f32 = 0.5;
const SHADOW_TOLERANCE: f32 = 8.0;
const MIN_LIGHT: f32 = 0.0002;
const LDR_RADIUS_LIGHT_LEVEL: f32 = 0.03;
const DEFAULT_LIGHT_RADIUS: f32 = 2000.0;
const STYLE_ZERO_SCALE: f32 = 264.0 * (1.0 / 264.0);
const DIRECTION_EPSILON: f32 = 1e-10;
const BYTE_MAX: f32 = u8::MAX as f32;

type Point = [f32; 3];
type AmbientCube = [[f32; 3]; 6];

pub struct PointLighting {
    world: WorldOpaqueTrace,
    indices: Vec<LeafAmbientIndex>,
    probes: Vec<LeafAmbientSample>,
    lights: Vec<WorldLight>,
    pvs: Option<VisibilityRows>,
    has_direct_sky: bool,
}

#[derive(Debug)]
struct VisibilityRows {
    bytes: Vec<u8>,
    clusters: usize,
}

impl PointLighting {
    pub fn from_bsp_controlled(
        bsp: &Bsp,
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
        let Some(LeafAmbient::Indexed { indices, samples }) =
            bsp.leaf_ambient(LightingKind::Ldr)?
        else {
            return Err(invalid(
                "Compiled lighting requires indexed LDR ambient probes",
            ));
        };
        checkpoint()?;
        if bsp.lump(lump::LEAFS).version != Leaf::VERSION {
            return Err(invalid("Compiled lighting requires version-1 leaves"));
        }

        let mut lights = bsp.world_lights(LightingKind::Ldr)?;
        let pvs = if lights
            .iter()
            .any(|light| light.kind == world_light_kind::POINT)
        {
            let bytes = &bsp.lumps[lump::VISIBILITY].data;
            if bytes.len() > MAX_VISIBILITY_BYTES || bsp.is_compressed(lump::VISIBILITY) {
                return Err(invalid(
                    "Compiled lighting requires uncompressed, bounded PVS data",
                ));
            }
            let visibility = bsp.visibility()?.ok_or_else(|| {
                invalid("Compiled lighting requires a PVS for static point lights")
            })?;
            Some(VisibilityRows {
                bytes: bytes.clone(),
                clusters: visibility.clusters(),
            })
        } else {
            None
        };
        let mut has_direct_sky = false;
        let clusters = pvs.as_ref().map_or(0, |rows| rows.clusters);
        for (ordinal, light) in lights.iter_mut().enumerate() {
            checkpoint()?;
            prepare_light(light, clusters)
                .map_err(|error| invalid(format!("World light {ordinal}: {error}")))?;
            has_direct_sky |= light.kind == world_light_kind::SKY;
        }
        lights.retain(|light| light.kind == world_light_kind::POINT);
        checkpoint()?;
        Ok(Self {
            world: bsp.world_opaque_trace_controlled(checkpoint)?,
            indices,
            probes: samples,
            lights,
            pvs,
            has_direct_sky,
        })
    }

    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>() - size_of::<WorldOpaqueTrace>()
            + self.world.retained_bytes()
            + self.indices.capacity() * size_of::<LeafAmbientIndex>()
            + self.probes.capacity() * size_of::<LeafAmbientSample>()
            + self.lights.capacity() * size_of::<WorldLight>()
            + self.pvs.as_ref().map_or(0, |rows| rows.bytes.capacity())
    }

    pub fn sample(&self, point: Point, remaining: &mut usize) -> io::Result<[u8; 3]> {
        if !world_point(point) {
            return Err(invalid(
                "Compiled lighting needs a finite, in-range world position",
            ));
        }
        let world = &self.world;
        let leaf_index = world.leaf_at(point, remaining)?;
        let leaf = world.leaf(leaf_index)?;
        if leaf.contents & MASK_OPAQUE != 0 {
            return Err(invalid(
                "Compiled lighting point is inside opaque world geometry",
            ));
        }
        let representative = self.representative(point, leaf_index, world, remaining)?;
        if self.has_direct_sky {
            let representative_leaf = world.leaf(world.leaf_at(representative, remaining)?)?;
            if representative_leaf.flags() & (leaf_flags::SKY | leaf_flags::SKY2D) != 0 {
                return Err(invalid(
                    "Compiled lighting does not support direct sky in this leaf",
                ));
            }
        }
        let mut cube = self.ambient(leaf_index, representative, remaining)?;
        self.fold_point_lights(&mut cube, leaf, point, representative, world, remaining)?;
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
        mut leaf_index: usize,
        point: Point,
        remaining: &mut usize,
    ) -> io::Result<AmbientCube> {
        let mut index = *self.indices.get(leaf_index).ok_or_else(|| {
            invalid("Compiled lighting references a leaf outside its ambient table")
        })?;
        if index.sample_count == 0 && index.first_sample != 0 {
            leaf_index = usize::from(index.first_sample);
            index = self.indices[leaf_index];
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
        for probe in &self.probes[first..first + count] {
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

    fn fold_point_lights(
        &self,
        cube: &mut AmbientCube,
        leaf: &Leaf,
        point: Point,
        representative: Point,
        world: &WorldOpaqueTrace,
        remaining: &mut usize,
    ) -> io::Result<()> {
        let Some(pvs) = &self.pvs else {
            return Ok(());
        };
        let cluster = usize::try_from(leaf.cluster)
            .map_err(|_| invalid("Compiled lighting needs a world leaf with a PVS cluster"))?;
        charge(remaining, pvs.clusters * 2 + pvs.clusters.div_ceil(8) * 2)?;
        let visible = Visibility::parse(&pvs.bytes)?.row(cluster, VisibilityKind::Visible)?;
        let (mins, maxs) = cell_bounds(representative);
        let mut selected: [Option<RankedLight<'_>>; MAX_SELECTED_LIGHTS] =
            [None; MAX_SELECTED_LIGHTS];
        let mut selected_count = 0;
        for light in &self.lights {
            charge(remaining, 1)?;
            let cluster = light.cluster as usize;
            if visible[cluster / 8] & (1 << (cluster % 8)) == 0 {
                continue;
            }
            let gap: Point = std::array::from_fn(|axis| {
                let source = light.origin[axis];
                source - source.clamp(mins[axis], maxs[axis])
            });
            if squared_length(gap) > light.radius * light.radius {
                continue;
            }
            let Some(sample) = PointSample::at(light, representative, true)? else {
                continue;
            };
            let hit = world.trace_segment(representative, light.origin, remaining)?;
            if (sample.shadow_length_squared * (1.0 - hit.fraction)) * sample.inverse_length
                > SHADOW_TOLERANCE
            {
                continue;
            }
            let luminance = light_luminance(light) * sample.attenuation;
            if !luminance.is_finite() {
                return Err(invalid("Compiled point-light rank is nonfinite"));
            }
            if luminance >= MIN_LIGHT {
                let candidate = RankedLight { light, luminance };
                if selected_count < MAX_SELECTED_LIGHTS {
                    selected[selected_count] = Some(candidate);
                    selected_count += 1;
                    continue;
                }
                if let Some(slot) = weakest_below(&selected, luminance) {
                    let evicted = selected[slot].replace(candidate).unwrap();
                    let attenuation = evicted.luminance / light_luminance(evicted.light);
                    let delta = light_delta(evicted.light, representative);
                    PointSample::from_delta(delta, attenuation).fold(cube, evicted.light);
                    continue;
                }
            }
            sample.fold(cube, light);
        }
        for RankedLight { light, .. } in selected.into_iter().flatten() {
            if let Some(sample) = PointSample::at(light, point, false)? {
                sample.fold(cube, light);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct RankedLight<'a> {
    light: &'a WorldLight,
    luminance: f32,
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

struct PointSample {
    direction: Point,
    attenuation: f32,
    shadow_length_squared: f32,
    inverse_length: f32,
}

impl PointSample {
    fn at(light: &WorldLight, point: Point, ignore_radius: bool) -> io::Result<Option<Self>> {
        let delta = light_delta(light, point);
        let distance_squared = squared_length(delta);
        let distance = distance_squared.sqrt();
        if !ignore_radius && light.radius != 0.0 && distance > light.radius {
            return Ok(None);
        }
        let divisor = (distance_squared * light.quadratic_attenuation + light.constant_attenuation)
            + distance * light.linear_attenuation;
        if !divisor.is_finite() || divisor <= 0.0 {
            return Err(invalid(
                "Compiled point-light attenuation cannot be computed",
            ));
        }
        let attenuation = STYLE_ZERO_SCALE / divisor;
        let peak = light.intensity[0]
            .max(light.intensity[1])
            .max(light.intensity[2]);
        let brightest = peak * attenuation;
        if !brightest.is_finite() {
            return Err(invalid("Compiled point-light attenuation is nonfinite"));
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

    fn fold(&self, cube: &mut AmbientCube, light: &WorldLight) {
        let angular = squared_length(self.direction) * self.attenuation;
        for (axis, component) in self.direction.into_iter().enumerate() {
            let side = axis * 2 + usize::from(component < 0.0);
            let weight = component.abs() * angular;
            for (channel, intensity) in cube[side].iter_mut().zip(light.intensity) {
                *channel += intensity * weight;
            }
        }
    }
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

fn prepare_light(light: &mut WorldLight, clusters: usize) -> io::Result<()> {
    if light.style != 0 || light.flags != 0 {
        return Err(invalid(
            "Compiled lighting requires unflagged style-zero world lights",
        ));
    }
    match light.kind {
        world_light_kind::POINT => prepare_point_light(light, clusters),
        world_light_kind::SKY | world_light_kind::SKY_AMBIENT => {
            if light.cluster != -1
                || !world_point(light.origin)
                || light
                    .intensity
                    .into_iter()
                    .any(|value| !value.is_finite() || value < 0.0)
                || (light.kind == world_light_kind::SKY
                    && (!light.normal.into_iter().all(f32::is_finite)
                        || (squared_length(light.normal) - 1.0).abs() > 0.001))
            {
                return Err(invalid("Compiled sky world light has invalid fields"));
            }
            Ok(())
        }
        _ => Err(invalid(
            "Compiled lighting supports point lights and sky in leaves without direct sky",
        )),
    }
}

fn prepare_point_light(light: &mut WorldLight, clusters: usize) -> io::Result<()> {
    if !world_point(light.origin) || !(0..clusters as i32).contains(&light.cluster) {
        return Err(invalid(
            "Point light needs an in-range origin and PVS cluster",
        ));
    }
    let factors = [
        light.constant_attenuation,
        light.linear_attenuation,
        light.quadratic_attenuation,
    ];
    if [light.radius]
        .into_iter()
        .chain(light.intensity)
        .chain(factors)
        .any(|value| !value.is_finite() || value < 0.0)
    {
        return Err(invalid(
            "Point light needs finite nonnegative intensity, attenuation and radius",
        ));
    }
    if factors == [0.0; 3] {
        light.quadratic_attenuation = 1.0;
    }
    if light.radius == 0.0 {
        light.radius = inferred_ldr_radius(light)?;
    }
    if !(light.radius * light.radius).is_finite() {
        return Err(invalid(
            "Point light radius exceeds finite Source arithmetic",
        ));
    }
    Ok(())
}

fn inferred_ldr_radius(light: &WorldLight) -> io::Result<f32> {
    let magnitude = squared_length(light.intensity).sqrt() / LDR_RADIUS_LIGHT_LEVEL;
    if !magnitude.is_finite() {
        return Err(invalid(
            "Point light intensity exceeds finite Source radius arithmetic",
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
            "Point light attenuation exceeds finite Source radius arithmetic",
        ));
    }
    if discriminant < 0.0 {
        return Ok(DEFAULT_LIGHT_RADIUS);
    }
    Ok((((discriminant.sqrt() - linear) * 0.5) / quadratic).max(0.0))
}

fn squared_length([x, y, z]: Point) -> f32 {
    (x * x + y * y) + z * z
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
fn inverse_sqrt_refined(value: f32) -> f32 {
    use core::arch::x86_64::{_mm_cvtss_f32, _mm_rsqrt_ss, _mm_set_ss};

    // SSE is guaranteed by x86-64.
    let estimate = unsafe { _mm_cvtss_f32(_mm_rsqrt_ss(_mm_set_ss(value))) };
    let correction = (3.0 - (estimate * estimate) * value) * 0.5;
    estimate * correction
}

#[cfg(not(target_arch = "x86_64"))]
fn inverse_sqrt_refined(_: f32) -> f32 {
    unreachable!("PointLighting rejects targets without x86-64")
}
