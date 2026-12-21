use std::io;

use glam::{DAffine3, DQuat, Vec4};

use super::{
    BoneTrack, LocalPose, MAX_MODEL_COORDINATE, Reader, RotationTrack, Table, bones, invalid,
    pose_grid::{self, FIXED_ALIGNMENT},
};

#[derive(Debug)]
pub struct TimedBlend {
    joints: Box<[Joint]>,
    weight: f32,
    pivot_radii: Box<[f64]>,
}

#[derive(Debug)]
struct Joint {
    tracks: [BoneTrack; 2],
    parent: Option<usize>,
    inverse_reference: DAffine3,
    post: DAffine3,
    flags: i32,
    alignment: Option<Vec4>,
}

impl TimedBlend {
    pub(super) fn new(
        reader: &Reader<'_>,
        bones: &Table,
        [first, second]: [Vec<BoneTrack>; 2],
        weight: f32,
        parents: &[Option<usize>],
        reference: &[DAffine3],
        overlays: &[DAffine3],
    ) -> io::Result<Self> {
        let mut joints = Vec::with_capacity(bones.len);
        let mut pivot_radii = Vec::with_capacity(bones.len);
        for (index, (a, b)) in first.into_iter().zip(second).enumerate() {
            let base = bones.at(index)?;
            let flags = reader.int(base + 160)?;
            let tracks = [a, b];
            let alignment = if flags & FIXED_ALIGNMENT != 0
                && tracks
                    .iter()
                    .any(|t| matches!(t.rotations, RotationTrack::Animated(_)))
            {
                Some(Vec4::from(
                    bones::unit_quaternion(reader, base + 144)?.as_quat(),
                ))
            } else {
                None
            };
            let parent = parents[index];
            let post = overlays[index];
            let radius = parent.map_or(0.0, |p| pivot_radii[p])
                + tracks[0].radius().max(tracks[1].radius())
                + post.translation.length();
            if !radius.is_finite() || radius > f64::from(MAX_MODEL_COORDINATE) {
                return Err(invalid(
                    "Timed pose blend exceeds the model bone pivot bound",
                ));
            }
            pivot_radii.push(radius);
            joints.push(Joint {
                tracks,
                parent,
                inverse_reference: reference[index].inverse(),
                post,
                flags,
                alignment,
            });
        }
        Ok(Self {
            joints: joints.into_boxed_slice(),
            weight: pose_grid::snap(weight),
            pivot_radii: pivot_radii.into_boxed_slice(),
        })
    }

    pub(super) fn initial_tracks(&self) -> io::Result<Vec<BoneTrack>> {
        self.joints
            .iter()
            .map(|joint| Ok(BoneTrack::fixed(joint.pose(0.0, self.weight)?, 1)))
            .collect()
    }

    pub fn pivot_radii(&self) -> &[f64] {
        &self.pivot_radii
    }

    pub fn deltas_at(&self, cycle: f32) -> io::Result<Box<[DAffine3]>> {
        if !(0.0..=1.0).contains(&cycle) {
            return Err(invalid("Timed pose blend needs a finite cycle in 0–1"));
        }
        let cycle = if cycle == 1.0 { 0.0 } else { cycle };
        let mut poses = Vec::<DAffine3>::with_capacity(self.joints.len());
        for joint in &self.joints {
            let local = joint.pose(cycle, self.weight)?.with_post(joint.post);
            let pose = joint.parent.map_or(local, |parent| poses[parent] * local);
            if !pose.is_finite()
                || pose.translation.abs().max_element() > f64::from(MAX_MODEL_COORDINATE)
            {
                return Err(invalid("Timed pose blend exceeds model coordinates"));
            }
            poses.push(pose);
        }
        for (pose, joint) in poses.iter_mut().zip(&self.joints) {
            *pose *= joint.inverse_reference;
        }
        Ok(poses.into_boxed_slice())
    }
}

impl Joint {
    fn pose(&self, cycle: f32, weight: f32) -> io::Result<LocalPose> {
        let [first, second] = &self.tracks;
        if weight == 1.0 {
            return second.sample(cycle, self.alignment);
        }
        let mut pose = first.sample(cycle, self.alignment)?;
        if weight > 0.0 {
            let other = second.sample(cycle, self.alignment)?;
            pose_grid::blend_bone(&mut pose, other, weight, self.flags)?;
        }
        Ok(pose)
    }
}

impl BoneTrack {
    fn radius(&self) -> f64 {
        let base = self.base.as_dvec3();
        self.offsets
            .iter()
            .map(|offset| {
                let offset = offset.as_dvec3();
                // Interpolating offsets before adding the base can magnify rounding under cancellation.
                (base + offset).length()
                    + (base.length() + offset.length()) * (8.0 * f64::from(f32::EPSILON))
            })
            .fold(0.0, f64::max)
    }

    fn sample(&self, cycle: f32, alignment: Option<Vec4>) -> io::Result<LocalPose> {
        let frame = cycle * (self.offsets.len() - 1) as f32;
        let index = frame as usize;
        let fraction = frame - index as f32;
        let mut offset = self.offsets[index];
        if fraction > 0.001 {
            offset = (offset.as_dvec3() * (1.0 - f64::from(fraction))
                + (self.offsets[index + 1] * fraction).as_dvec3())
            .as_vec3();
        }
        let rotation = match &self.rotations {
            RotationTrack::Fixed(rotation) => *rotation,
            RotationTrack::Animated(samples) => {
                let mut rotation = samples[index];
                if fraction > 0.001 && rotation != samples[index + 1] {
                    rotation =
                        pose_grid::blend_rotation(rotation, samples[index + 1], fraction, false)?;
                }
                if let Some(reference) = alignment {
                    let aligned =
                        bones::align_quaternion(reference, Vec4::from(rotation.as_quat()));
                    rotation = DQuat::from_vec4(aligned.as_dvec4()).normalize();
                }
                rotation
            }
        };
        Ok(LocalPose {
            rotation,
            translation: (self.base + offset).as_dvec3(),
        })
    }
}
