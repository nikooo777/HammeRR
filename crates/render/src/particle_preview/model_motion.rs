use std::sync::Arc;

use glam::{DAffine3, DQuat, DVec3, Vec3};
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use source_formats::model::{RigidAnimation, RigidBone};

use super::checked_time;

const STUDIO_INTERPOLATION_THRESHOLD: f32 = 0.001;

#[derive(Debug)]
pub struct ModelMotions {
    duration: f32,
    frames: usize,
    looping: bool,
    origin: DVec3,
    basis: DQuat,
    tracks: Vec<Track>,
    bones: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct ModelMotion {
    motions: Arc<ModelMotions>,
    track: usize,
}

#[derive(Debug)]
struct Track {
    parent: Option<usize>,
    pivot: DVec3,
    translations: Vec<DVec3>,
    translation_bounds: (DVec3, DVec3),
    rotations: Option<Vec<DQuat>>,
}

#[derive(Clone, Copy)]
struct Sample {
    index: usize,
    fraction: f64,
}

#[derive(Clone, Copy)]
struct Transform {
    rotation: DQuat,
    translation: DVec3,
}

impl Transform {
    fn with_child(self, child: Self) -> Self {
        Self {
            rotation: if self.rotation == DQuat::IDENTITY {
                child.rotation
            } else if child.rotation == DQuat::IDENTITY {
                self.rotation
            } else {
                (self.rotation * child.rotation).normalize()
            },
            translation: self.translation + self.rotation * child.translation,
        }
    }
}

impl Track {
    fn has_rotation(&self) -> bool {
        self.rotations.is_some() || self.parent.is_some()
    }

    fn at(&self, sample: Sample) -> Transform {
        let Sample { index, fraction } = sample;
        let offset = self.translations[index];
        let mut rotation = self
            .rotations
            .as_ref()
            .map_or(DQuat::IDENTITY, |samples| samples[index]);
        let mut translation = offset;
        if fraction != 0.0 {
            translation = offset.lerp(self.translations[index + 1], fraction);
            if let Some(samples) = &self.rotations {
                let mut next = samples[index + 1];
                if rotation.dot(next) < 0.0 {
                    next = -next;
                }
                rotation = (rotation * (1.0 - fraction) + next * fraction).normalize();
            }
        }
        if rotation != DQuat::IDENTITY {
            translation += self.pivot - rotation * self.pivot;
        }
        Transform {
            rotation,
            translation,
        }
    }
}

impl ModelMotions {
    pub fn new(clip: &RigidAnimation, origin: DVec3, basis: DQuat) -> Result<Arc<Self>, String> {
        if !origin.is_finite() || !basis.is_finite() || !basis.is_normalized() {
            return Err("Model motion needs a finite rigid entity transform".into());
        }
        let bones = clip.bones();
        let mut motions = Self {
            duration: clip.duration() as f32,
            frames: bones[0].translations().len(),
            looping: clip.looping(),
            origin,
            basis,
            tracks: Vec::with_capacity(bones.len()),
            bones: Vec::with_capacity(bones.len()),
        };
        for bone in bones {
            motions.push(bone)?;
        }
        Ok(Arc::new(motions))
    }

    fn push(&mut self, bone: &RigidBone) -> Result<(), String> {
        let mut parent = bone.parent().map(|index| self.bones[index]);
        let pivot = self.origin + self.basis * bone.initial_position();
        if bone.rotation_deltas().is_some()
            && (!pivot.is_finite() || pivot.abs().max_element() > SOURCE_COORDINATE_LIMIT)
        {
            return Err("Animated bone pivot exceeds Source coordinates".into());
        }
        let rotations = bone.rotation_deltas().map(|samples| {
            let inverse = self.basis.conjugate();
            let mut samples = samples.to_vec();
            for sample in &mut samples[1..] {
                *sample = (self.basis * *sample * inverse).normalize();
            }
            samples
        });
        let translations = bone.translations();
        if let Some(parent) = parent
            && rotations.is_none()
            && translations.iter().all(|&offset| offset == DVec3::ZERO)
        {
            self.bones.push(parent);
            return Ok(());
        }

        let mut translations: Vec<_> = translations
            .iter()
            .map(|&offset| self.basis * offset)
            .collect();
        if let Some(index) = parent {
            let track = &self.tracks[index];
            if track.rotations.is_none() {
                for (offset, &parent_offset) in translations.iter_mut().zip(&track.translations) {
                    *offset += parent_offset;
                }
                parent = track.parent;
            }
        }
        let mut low = DVec3::ZERO;
        let mut high = DVec3::ZERO;
        for &offset in &translations {
            if !offset.is_finite() || offset.abs().max_element() > 2.0 * SOURCE_COORDINATE_LIMIT {
                return Err(
                    "Model motion requires finite offsets within Source coordinates".into(),
                );
            }
            low = low.min(offset);
            high = high.max(offset);
        }
        self.bones.push(self.tracks.len());
        self.tracks.push(Track {
            parent,
            pivot,
            translations,
            translation_bounds: (low, high),
            rotations,
        });
        Ok(())
    }

    pub fn bone(self: &Arc<Self>, bone: usize) -> Option<ModelMotion> {
        Some(ModelMotion {
            motions: self.clone(),
            track: *self.bones.get(bone)?,
        })
    }

    pub fn deltas_in_clip(&self, seconds: f32) -> Result<Vec<DAffine3>, String> {
        self.validate_first_playback(seconds)?;
        Ok(self.model_deltas(seconds))
    }

    pub fn deltas_at_particle_time(&self, seconds: f32) -> Result<Vec<DAffine3>, String> {
        self.validate_time(seconds)?;
        Ok(self.model_deltas(seconds))
    }

    fn validate_time(&self, seconds: f32) -> Result<(), String> {
        checked_time(f64::from(seconds))?;
        if self.looping || self.frames == 1 {
            Ok(())
        } else {
            self.validate_first_playback(seconds)
        }
    }

    fn validate_first_playback(&self, seconds: f32) -> Result<(), String> {
        if !(0.0..=self.duration).contains(&seconds) {
            return Err(format!(
                "Particle model motion requires time within its first playback (0–{} seconds)",
                self.duration
            ));
        }
        Ok(())
    }

    fn sample(&self, seconds: f32) -> Sample {
        let last = self.frames - 1;
        if last == 0 {
            return Sample {
                index: 0,
                fraction: 0.0,
            };
        }
        let seconds = if self.looping {
            seconds.rem_euclid(self.duration)
        } else {
            seconds
        };
        let frame = (seconds / self.duration) * last as f32;
        let index = (frame as usize).min(last);
        let fraction = frame.fract();
        Sample {
            index,
            fraction: if index == last || fraction <= STUDIO_INTERPOLATION_THRESHOLD {
                0.0
            } else {
                f64::from(fraction)
            },
        }
    }

    fn model_deltas(&self, seconds: f32) -> Vec<DAffine3> {
        let sample = self.sample(seconds);
        let mut poses = Vec::<Transform>::with_capacity(self.tracks.len());
        for track in &self.tracks {
            let local = track.at(sample);
            poses.push(
                track
                    .parent
                    .map_or(local, |index| poses[index].with_child(local)),
            );
        }
        let inverse = self.basis.conjugate();
        self.bones
            .iter()
            .map(|&index| {
                let pose = poses[index];
                if pose.rotation == DQuat::IDENTITY {
                    return DAffine3::from_translation(inverse * pose.translation);
                }
                let rotation = (inverse * pose.rotation * self.basis).normalize();
                let translation =
                    inverse * (pose.translation + (pose.rotation * self.origin - self.origin));
                DAffine3::from_rotation_translation(rotation, translation)
            })
            .collect()
    }

    fn transform(&self, track: usize, sample: Sample) -> Transform {
        let track = &self.tracks[track];
        let local = track.at(sample);
        track.parent.map_or(local, |parent| {
            self.transform(parent, sample).with_child(local)
        })
    }
}

impl ModelMotion {
    pub fn has_rotation(&self) -> bool {
        self.motions.tracks[self.track].has_rotation()
    }

    pub fn is_stationary(&self) -> bool {
        self.motions.frames == 1
    }

    pub fn validate_bounds(&self, mut low: DVec3, mut high: DVec3) -> Result<(), String> {
        if !low.is_finite() || !high.is_finite() || low.cmpgt(high).any() {
            return Err("Model motion needs finite initial bounds".into());
        }
        // A translated box expanded by a sphere encloses the continuous path.
        let mut radius = 0.0;
        let mut index = Some(self.track);
        while let Some(current) = index {
            let track = &self.motions.tracks[current];
            if track.rotations.is_some() {
                radius += (low - track.pivot)
                    .abs()
                    .max((high - track.pivot).abs())
                    .length();
                low = track.pivot;
                high = track.pivot;
            }
            low += track.translation_bounds.0;
            high += track.translation_bounds.1;
            index = track.parent;
        }
        if low.abs().max(high.abs()).max_element() + radius > SOURCE_COORDINATE_LIMIT {
            return Err("Model motion cannot be bounded within Source map coordinates".into());
        }
        Ok(())
    }

    pub(super) fn validate_path(&self, position: Vec3) -> Result<(), String> {
        let position = position.as_dvec3();
        self.validate_bounds(position, position)
    }

    pub(super) fn validate_time(&self, seconds: f32) -> Result<(), String> {
        self.motions.validate_time(seconds)
    }

    pub(super) fn transform_point_and_up(
        &self,
        seconds: f32,
        position: Vec3,
        up: Vec3,
    ) -> (Vec3, Vec3) {
        let pose = self
            .motions
            .transform(self.track, self.motions.sample(seconds));
        (
            (pose.rotation * position.as_dvec3() + pose.translation).as_vec3(),
            (pose.rotation * up.as_dvec3()).as_vec3(),
        )
    }
}
