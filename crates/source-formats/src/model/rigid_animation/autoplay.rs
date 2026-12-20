use std::io;

use glam::{DAffine3, DMat3, DQuat};

use super::{
    AUTOPLAY, LocalPose, MDL_HEADER_BYTES, RAW_POSITION, RAW_ROTATION, RAW_ROTATION_64, Reader,
    Table, animation_info, invalid, packed_pose, track_ranges, validate_sequence,
};

const DELTA: i32 = 0x04;
const POST: i32 = 0x10;
const HIDDEN: i32 = 0x400;
const TRACK_DELTA: u8 = 0x10;
const MAX_PARAMETERS: usize = 24;
const PARAMETER_BYTES: usize = 20;
const MAX_GRID_SAMPLES: usize = 256;
const FIXED_ALIGNMENT: i32 = 0x100000;

pub(super) fn starting_pose(
    reader: &Reader<'_>,
    bones: &Table,
    animations: &Table,
    layers: &[usize],
) -> io::Result<Vec<DAffine3>> {
    let parameters = reader.table(0, 300, 304, PARAMETER_BYTES, MAX_PARAMETERS)?;
    if parameters.len != 0 && parameters.start < MDL_HEADER_BYTES {
        return Err(invalid("Pose parameter table overlaps the MDL header"));
    }
    let mut combined = vec![DAffine3::IDENTITY; bones.len];
    for &layer in layers {
        if reader.int(layer + 12)? & !HIDDEN != (DELTA | AUTOPLAY | POST)
            || reader.int(layer + 112)? != 0
            || reader.int(layer + 116)? != 0
        {
            return Err(invalid("Model preview needs additive POST autoplay layers"));
        }
        validate_sequence(reader, layer)?;
        let grid = reader.table(layer, 56, 60, 2, MAX_GRID_SAMPLES)?;
        let width = reader.count(layer + 68, MAX_GRID_SAMPLES)?;
        let height = reader.count(layer + 72, MAX_GRID_SAMPLES)?;
        if width == 0 || height == 0 || width * height != grid.len {
            return Err(invalid("Autoplay blend grid has inconsistent dimensions"));
        }
        let x = axis(reader, layer, &parameters, 0, width)?;
        let y = axis(reader, layer, &parameters, 1, height)?;
        let index = y.index * width + x.index;
        let sample = |index| {
            let clip = usize::from(reader.short(grid.at(index)?)?);
            delta_pose(reader, bones.len, animations.at(clip)?)
        };
        let mut pose = sample(index)?;
        let (step, weight) = match (x.fraction, y.fraction) {
            (0.0, vertical) => (width, vertical),
            (horizontal, 0.0) => (1, horizontal),
            _ => return Err(invalid("Autoplay needs a three-way interior blend")),
        };
        if weight > 0.0 {
            let next = sample(index + step)?;
            for (index, (a, b)) in pose.iter_mut().zip(next).enumerate() {
                if reader.int(bones.at(index)? + 160)? & FIXED_ALIGNMENT != 0 {
                    return Err(invalid("Autoplay cannot blend fixed-alignment bones"));
                }
                a.rotation = a.rotation.lerp(b.rotation, weight);
                a.translation = a.translation.lerp(b.translation, weight);
            }
        }
        let weights = reader.relative(layer, 156)?;
        for (index, (bone, delta)) in combined.iter_mut().zip(pose).enumerate() {
            let weight = reader.float(weights + 4 * index)?;
            if !(0.0..=1.0).contains(&weight) {
                return Err(invalid("Autoplay bone weights must be in 0–1"));
            }
            if weight > 0.0 {
                bone.matrix3 *= post_rotation(delta.rotation, weight);
                bone.translation += delta.translation * f64::from(weight);
            }
        }
    }
    Ok(combined)
}

fn post_rotation(rotation: DQuat, weight: f32) -> DMat3 {
    let q = rotation.as_quat();
    let sine = q.xyz().length().min(1.0);
    let scaled = (sine.asin() * weight).sin();
    let xyz = q.xyz() * (scaled / (sine + f32::EPSILON));
    let w = (1.0 - scaled * scaled).sqrt();
    let w = if q.w < 0.0 { -w } else { w };
    DMat3::from_quat(glam::Quat::from_vec4(xyz.extend(w)).as_dquat().normalize())
}

struct Axis {
    index: usize,
    fraction: f64,
}

fn axis(
    reader: &Reader<'_>,
    layer: usize,
    parameters: &Table,
    axis: usize,
    count: usize,
) -> io::Result<Axis> {
    let id = reader.int(layer + 76 + 4 * axis)?;
    if count == 1 && id == -1 {
        return Ok(Axis {
            index: 0,
            fraction: 0.0,
        });
    }
    if count < 2 || id < 0 || reader.int(layer + 160)? < super::SEQUENCE_BYTES as i32 {
        return Err(invalid(
            "Autoplay requires explicit pose keys for each blend axis",
        ));
    }
    let pose = parameters.at(id as usize)?;
    let low = reader.float(pose + 8)?;
    let high = reader.float(pose + 12)?;
    let period = reader.float(pose + 16)?;
    let flags = reader.int(pose + 4)?;
    if high <= low || !(high - low).is_finite() || !matches!((flags, period), (0, 0.0) | (1, 360.0))
    {
        return Err(invalid(
            "Autoplay needs an increasing pose range with no wrap or a full turn",
        ));
    }
    let wrap = |value: f32| {
        if period == 0.0 {
            value
        } else {
            let shift = period - ((low + high) * 0.5 + period * 0.5);
            value - period * ((value + shift) / period).floor()
        }
    };
    let normalized = ((wrap(0.0) - low) / (high - low)).clamp(0.0, 1.0);
    let value = wrap(normalized) * (high - low) + low;
    if !value.is_finite() {
        return Err(invalid("Autoplay starting parameter is not finite"));
    }
    let width = reader.count(layer + 68, MAX_GRID_SAMPLES)?;
    let keys = reader.relative(layer, 160)? + 4 * axis * width;
    let mut previous = reader.float(keys)?;
    let increasing = reader.float(keys + 4)? > previous;
    let mut selected = None;
    for index in 1..count {
        let next = reader.float(keys + 4 * index)?;
        let step = next - previous;
        if !step.is_finite() || step == 0.0 || (step > 0.0) != increasing {
            return Err(invalid("Autoplay pose keys must be strictly monotonic"));
        }
        let fraction = (value - previous) / step;
        if selected.is_none() && (fraction <= 1.0 || index == count - 1) {
            let fraction = fraction.clamp(0.0, 1.0);
            let (index, fraction) = if fraction > 0.999 {
                (index, 0.0)
            } else if fraction < 0.001 {
                (index - 1, 0.0)
            } else {
                (index - 1, f64::from(fraction))
            };
            selected = Some(Axis { index, fraction });
        }
        previous = next;
    }
    selected.ok_or_else(|| invalid("Autoplay blend axis has no interval"))
}

fn delta_pose(reader: &Reader<'_>, count: usize, animation: usize) -> io::Result<Vec<LocalPose>> {
    let (_, frames, start) = animation_info(reader, animation, DELTA)?;
    if frames != 1 {
        return Err(invalid("Autoplay requires single-frame delta samples"));
    }
    let mut result = vec![LocalPose::IDENTITY; count];
    if reader.bytes(start, 4)? == [255, 0, 0, 0] {
        return Ok(result);
    }
    for (target, range) in result.iter_mut().zip(track_ranges(reader, start, count)?) {
        let Some(track) = range else { continue };
        let flags = reader.byte(track.start + 1)?;
        if flags & TRACK_DELTA == 0
            || flags & !(TRACK_DELTA | RAW_POSITION | RAW_ROTATION | RAW_ROTATION_64) != 0
        {
            return Err(invalid("Autoplay needs packed delta tracks"));
        }
        *target = packed_pose(
            reader,
            track.start + 4,
            track.end,
            flags,
            LocalPose::IDENTITY,
        )?;
    }
    Ok(result)
}
