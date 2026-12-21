use std::io;

use glam::{DAffine3, DQuat, Vec4};

use super::{
    BoneTrack, LocalPose, MAX_MODEL_COORDINATE, Reader, RotationTrack, Table, bones, invalid,
    pose_grid::{self, FIXED_ALIGNMENT},
    transition::{self, Transition},
};

#[derive(Debug)]
pub struct AnimationSampler {
    joints: Box<[Joint]>,
    clips: Vec<LocalClip>,
    playback: Playback,
    pivot_radii: Box<[f64]>,
}

#[derive(Debug)]
pub(super) struct LocalClip {
    pub(super) tracks: Vec<BoneTrack>,
    pub(super) weights: Vec<f32>,
    pub(super) duration: f64,
    pub(super) looping: bool,
}

#[derive(Debug)]
pub(super) enum Playback {
    Grid { weight: f32, duration: f32 },
    Transition(Transition),
}

pub(super) struct Frame {
    pub(super) primary: usize,
    pub(super) cycle: f32,
    pub(super) secondary: usize,
    pub(super) other_cycle: f32,
    pub(super) weight: f32,
}

impl Playback {
    pub(super) fn duration(&self) -> f32 {
        match self {
            Self::Grid { duration, .. } => *duration,
            Self::Transition(change) => change.duration,
        }
    }
}

#[derive(Debug)]
struct Joint {
    parent: Option<usize>,
    inverse_reference: DAffine3,
    post: DAffine3,
    flags: i32,
    alignment: Option<Vec4>,
}

impl AnimationSampler {
    pub(super) fn new(
        reader: &Reader<'_>,
        bones: &Table,
        clips: Vec<LocalClip>,
        playback: Playback,
        parents: &[Option<usize>],
        reference: &[DAffine3],
        overlays: &[DAffine3],
    ) -> io::Result<Self> {
        let mut joints = Vec::with_capacity(bones.len);
        let mut pivot_radii = Vec::with_capacity(bones.len);
        for index in 0..bones.len {
            let base = bones.at(index)?;
            let flags = reader.int(base + 160)?;
            let tracks = clips.iter().map(|clip| &clip.tracks[index]);
            let alignment = if flags & FIXED_ALIGNMENT != 0
                && tracks
                    .clone()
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
                + tracks.map(BoneTrack::radius).fold(0.0, f64::max)
                + post.translation.length();
            if !radius.is_finite() || radius > f64::from(MAX_MODEL_COORDINATE) {
                return Err(invalid(
                    "Sampled animation exceeds the model bone pivot bound",
                ));
            }
            pivot_radii.push(radius);
            joints.push(Joint {
                parent,
                inverse_reference: reference[index].inverse(),
                post,
                flags,
                alignment,
            });
        }
        Ok(Self {
            joints: joints.into_boxed_slice(),
            clips,
            playback,
            pivot_radii: pivot_radii.into_boxed_slice(),
        })
    }

    pub(super) fn transition(&self) -> Option<&Transition> {
        match &self.playback {
            Playback::Transition(change) => Some(change),
            _ => None,
        }
    }

    pub(super) fn initial_tracks(&self) -> io::Result<Vec<BoneTrack>> {
        let frame = self.frame(0.0)?;
        (0..self.joints.len())
            .map(|index| Ok(BoneTrack::fixed(self.pose(&frame, index)?, 1)))
            .collect()
    }

    pub fn pivot_radii(&self) -> &[f64] {
        &self.pivot_radii
    }

    fn frame(&self, seconds: f32) -> io::Result<Frame> {
        if !(0.0..=self.playback.duration()).contains(&seconds) {
            return Err(invalid("Animation time must be finite and inside the clip"));
        }
        Ok(match &self.playback {
            Playback::Grid { weight, duration } => {
                let cycle = (seconds / *duration).fract();
                Frame {
                    primary: 0,
                    cycle,
                    secondary: 1,
                    other_cycle: cycle,
                    weight: *weight,
                }
            }
            Playback::Transition(change) => change.frame(&self.clips, seconds),
        })
    }

    pub fn deltas_at(&self, seconds: f32) -> io::Result<Box<[DAffine3]>> {
        let frame = self.frame(seconds)?;
        let mut poses = Vec::<DAffine3>::with_capacity(self.joints.len());
        for (index, joint) in self.joints.iter().enumerate() {
            let local = self.pose(&frame, index)?.with_post(joint.post);
            let pose = joint.parent.map_or(local, |parent| poses[parent] * local);
            if !pose.is_finite()
                || pose.translation.abs().max_element() > f64::from(MAX_MODEL_COORDINATE)
            {
                return Err(invalid("Sampled animation exceeds model coordinates"));
            }
            poses.push(pose);
        }
        for (pose, joint) in poses.iter_mut().zip(&self.joints) {
            *pose *= joint.inverse_reference;
        }
        Ok(poses.into_boxed_slice())
    }

    fn pose(&self, frame: &Frame, index: usize) -> io::Result<LocalPose> {
        let joint = &self.joints[index];
        let first = &self.clips[frame.primary].tracks[index];
        let secondary = &self.clips[frame.secondary];
        let second = &secondary.tracks[index];
        let weight = frame.weight * secondary.weights[index];
        if weight == 1.0 {
            return second.sample(frame.other_cycle, joint.alignment);
        }
        let mut pose = first.sample(frame.cycle, joint.alignment)?;
        if weight > 0.0 {
            let other = second.sample(frame.other_cycle, joint.alignment)?;
            match &self.playback {
                Playback::Grid { .. } => {
                    pose_grid::blend_bone(&mut pose, other, weight, joint.flags)?
                }
                Playback::Transition(_) => {
                    transition::fade_bone(&mut pose, other, weight, joint.flags)?
                }
            }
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
