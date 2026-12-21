use std::io;

use glam::{DQuat, Vec4};

use super::{
    Animation, DELTA, LOOPING, LocalPose, MDL_HEADER_BYTES, RAW_POSITION, RAW_ROTATION,
    RAW_ROTATION_64, Reader, Table, animation_info, bones, invalid, packed_pose, track_ranges,
    validate_events,
};

const TRACK_DELTA: u8 = 0x10;
const MAX_PARAMETERS: usize = 24;
const PARAMETER_BYTES: usize = 20;
const MAX_GRID_SAMPLES: usize = 256;
const FIXED_ALIGNMENT: i32 = 0x100000;

pub(super) fn parameters(reader: &Reader<'_>) -> io::Result<Table> {
    let parameters = reader.table(0, 300, 304, PARAMETER_BYTES, MAX_PARAMETERS)?;
    if parameters.len != 0 && parameters.start < MDL_HEADER_BYTES {
        return Err(invalid("Pose parameter table overlaps the MDL header"));
    }
    Ok(parameters)
}

pub(super) struct PoseGrid {
    pub(super) samples: Vec<Animation>,
    pub(super) primary: usize,
    pub(super) weights: Vec<f32>,
    width: usize,
    x: Axis,
    y: Axis,
    delta: bool,
}

impl PoseGrid {
    pub(super) fn read(
        reader: &Reader<'_>,
        bones: &Table,
        animations: &Table,
        parameters: &Table,
        sequence: usize,
        flags: i32,
    ) -> io::Result<Self> {
        let grid = reader.table(sequence, 56, 60, 2, MAX_GRID_SAMPLES)?;
        let width = reader.count(sequence + 68, MAX_GRID_SAMPLES)?;
        let height = reader.count(sequence + 72, MAX_GRID_SAMPLES)?;
        if width == 0 || height == 0 || width * height != grid.len {
            return Err(invalid("Animation blend grid has inconsistent dimensions"));
        }
        if grid.len == 1 && reader.int(sequence + 160)? != 0 {
            return Err(invalid("An unblended animation cannot have pose keys"));
        }
        let x = axis(reader, sequence, parameters, 0, width)?;
        let y = axis(reader, sequence, parameters, 1, height)?;
        let delta = flags == DELTA;
        let mut samples = Vec::with_capacity(grid.len);
        for index in 0..grid.len {
            let clip = usize::from(reader.short(grid.at(index)?)?);
            let animation = animation_info(reader, animations.at(clip)?, flags, grid.len)?;
            if delta && animation.frames != 1 {
                return Err(invalid("Autoplay requires single-frame samples"));
            }
            samples.push(animation);
        }
        let timed_grid = grid.len > 1 && samples.iter().any(|sample| sample.frames > 1);
        let primary = if timed_grid {
            if flags != LOOPING || samples.iter().any(|sample| sample.frames == 1) {
                return Err(invalid(
                    "Timed pose grids require looping multi-frame samples",
                ));
            }
            // Duration uses unsnapped weights, even when the pose snaps to a corner.
            y.exact_index()? * width + x.exact_index()?
        } else {
            0
        };
        validate_events(reader, sequence, timed_grid)?;
        let start = reader.relative(sequence, 156)?;
        let mut weights = Vec::with_capacity(bones.len);
        for index in 0..bones.len {
            let weight = reader.float(start + 4 * index)?;
            if delta {
                if !(0.0..=1.0).contains(&weight) {
                    return Err(invalid("Autoplay bone weights must be in 0–1"));
                }
            } else if !matches!(weight, 0.0 | 1.0) {
                return Err(invalid("Primary animation needs zero or unit bone weights"));
            }
            weights.push(weight);
        }
        Ok(Self {
            samples,
            primary,
            weights,
            width,
            x: x.snapped(),
            y: y.snapped(),
            delta,
        })
    }

    pub(super) fn fixed_pose(
        &self,
        reader: &Reader<'_>,
        bones: &Table,
        defaults: &[LocalPose],
    ) -> io::Result<Vec<LocalPose>> {
        let sample = |index: usize| self.sample(reader, &self.samples[index], defaults);
        let blend = |pose: &mut [LocalPose], index, weight: f32| -> io::Result<()> {
            let next = sample(index)?;
            for (index, (a, b)) in pose.iter_mut().zip(next).enumerate() {
                if self.weights[index] == 0.0 {
                    continue;
                }
                let flags = reader.int(bones.at(index)? + 160)?;
                blend_bone(a, b, weight, flags)?;
            }
            Ok(())
        };
        let origin = self.y.index * self.width + self.x.index;
        let (x, y) = (self.x.fraction, self.y.fraction);
        if x == 0.0 || y == 0.0 {
            let mut pose = sample(origin)?;
            if x > 0.0 {
                blend(&mut pose, origin + 1, x)?;
            } else if y > 0.0 {
                blend(&mut pose, origin + self.width, y)?;
            }
            return Ok(pose);
        }

        let right = origin + 1;
        let below = origin + self.width;
        let diagonal = below + 1;
        let (first, middle, last, a, b) = if (self.x.index + self.y.index).is_multiple_of(2) {
            if x > y {
                (origin, right, diagonal, 1.0 - x, x - y)
            } else {
                (diagonal, below, origin, x, y - x)
            }
        } else if x + y > 1.0 {
            (right, diagonal, below, 1.0 - y, x - 1.0 + y)
        } else {
            (below, origin, right, y, 1.0 - x - y)
        };
        let mut pose = sample(first)?;
        if b < 0.001 {
            blend(&mut pose, last, 1.0 - a)?;
        } else {
            blend(&mut pose, middle, b / (a + b))?;
            blend(&mut pose, last, 1.0 - a - b)?;
        }
        Ok(pose)
    }

    fn sample(
        &self,
        reader: &Reader<'_>,
        animation: &Animation,
        defaults: &[LocalPose],
    ) -> io::Result<Vec<LocalPose>> {
        let mut pose = defaults.to_vec();
        if reader.bytes(animation.stream.start, 4)? == [255, 0, 0, 0] {
            return Ok(pose);
        }
        let required = if self.delta { TRACK_DELTA } else { 0 };
        let tracks = track_ranges(reader, animation, pose.len())?;
        for (index, track) in tracks.into_iter().enumerate() {
            let Some(track) = track else { continue };
            if self.weights[index] == 0.0 {
                continue;
            }
            let flags = reader.byte(track.start + 1)?;
            if flags & !(RAW_POSITION | RAW_ROTATION | RAW_ROTATION_64) != required {
                return Err(invalid(
                    "Pose blends require packed tracks matching the sequence type",
                ));
            }
            pose[index] = packed_pose(reader, track.start + 4, track.end, flags, pose[index])?;
        }
        Ok(pose)
    }
}

fn blend_bone(a: &mut LocalPose, b: LocalPose, weight: f32, flags: i32) -> io::Result<()> {
    let incoming = Vec4::from(b.rotation.as_quat());
    let mut current = Vec4::from(a.rotation.as_quat());
    if flags & FIXED_ALIGNMENT == 0 {
        current = bones::align_quaternion(incoming, current);
    }
    let previous = 1.0 - weight;
    let rotation = (incoming * (1.0 - previous) + current * previous)
        .as_dvec4()
        .try_normalize()
        .ok_or_else(|| invalid("Pose blend produces a degenerate bone rotation"))?;
    a.rotation = DQuat::from_vec4(rotation);
    a.translation =
        (a.translation.as_vec3() * previous + b.translation.as_vec3() * weight).as_dvec3();
    Ok(())
}

struct Axis {
    index: usize,
    fraction: f32,
}

impl Axis {
    fn exact_index(&self) -> io::Result<usize> {
        match self.fraction {
            0.0 => Ok(self.index),
            1.0 => Ok(self.index + 1),
            _ => Err(invalid(
                "Timed pose grids require an exact corner at the starting pose",
            )),
        }
    }

    fn snapped(mut self) -> Self {
        if f64::from(self.fraction) > 0.999 {
            self.index += 1;
            self.fraction = 0.0;
        } else if f64::from(self.fraction) < 0.001 {
            self.fraction = 0.0;
        }
        self
    }
}

fn axis(
    reader: &Reader<'_>,
    sequence: usize,
    parameters: &Table,
    axis: usize,
    count: usize,
) -> io::Result<Axis> {
    let id = reader.int(sequence + 76 + 4 * axis)?;
    if count == 1 && id == -1 {
        return Ok(Axis {
            index: 0,
            fraction: 0.0,
        });
    }
    if count < 2 || id < 0 || reader.int(sequence + 160)? < super::SEQUENCE_BYTES as i32 {
        return Err(invalid(
            "Animation requires explicit pose keys for each blend axis",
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
            "Animation needs an increasing pose range with no wrap or a full turn",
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
        return Err(invalid("Animation starting parameter is not finite"));
    }
    let width = reader.count(sequence + 68, MAX_GRID_SAMPLES)?;
    let keys = reader.relative(sequence, 160)? + 4 * axis * width;
    let mut previous = reader.float(keys)?;
    let increasing = reader.float(keys + 4)? > previous;
    let mut selected = None;
    for index in 1..count {
        let next = reader.float(keys + 4 * index)?;
        let step = next - previous;
        if !step.is_finite() || step == 0.0 || (step > 0.0) != increasing {
            return Err(invalid("Animation pose keys must be strictly monotonic"));
        }
        let fraction = (value - previous) / step;
        if selected.is_none() && (fraction <= 1.0 || index == count - 1) {
            selected = Some(Axis {
                index: index - 1,
                fraction: fraction.clamp(0.0, 1.0),
            });
        }
        previous = next;
    }
    selected.ok_or_else(|| invalid("Animation blend axis has no interval"))
}
