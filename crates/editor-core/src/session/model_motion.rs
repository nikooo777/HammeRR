use std::sync::Arc;

use glam::{DAffine3, DQuat, DVec3, Vec3};
use map_core::{ObjectId, checks::SOURCE_COORDINATE_LIMIT};
use render::{models::Instance, particle_preview::ModelMotion};
use source_formats::{gamefs::GameFs, model::RigidAnimation, vmf::Entity};

use super::model_attachments::unique_property;

pub(super) struct Motion {
    initial: Instance,
    clip: Arc<RigidAnimation>,
    bone_deltas: Box<[DAffine3]>,
    motions: Box<[ModelMotion]>,
}

pub(super) fn sequences(game: &GameFs, instance: &Instance) -> Result<Vec<String>, String> {
    instance.asset.rigid_animation_sequences(game)
}

pub(super) fn dynamic_class(class: &str) -> bool {
    class.eq_ignore_ascii_case("prop_dynamic")
        || class.eq_ignore_ascii_case("prop_dynamic_override")
}

pub(super) fn validate_target(entity: &Entity) -> Result<(), String> {
    if entity.hidden
        || !entity.solids.is_empty()
        || !unique_property(entity, "classname")?.is_some_and(dynamic_class)
        || unique_property(entity, "parentname")?.is_some_and(|value| !value.trim().is_empty())
    {
        return Err("Select a visible, unparented prop_dynamic or prop_dynamic_override".into());
    }
    Ok(())
}

impl Motion {
    pub(super) fn prepare(
        game: &GameFs,
        entity: &Entity,
        instance: &Instance,
        sequence: &str,
    ) -> Result<Self, String> {
        let model = unique_property(entity, "model")?.ok_or("Dynamic prop needs a model")?;
        if instance.id != ObjectId::Entity(entity.id)
            || source_formats::mdl::model_path(model)? != instance.asset.path
        {
            return Err("Animation preview needs the current model for this dynamic prop".into());
        }
        RigidAnimation::validate_sequence_name(sequence).map_err(|error| error.to_string())?;
        Self::load(entity, instance, || {
            instance.asset.rigid_animation(game, sequence).map(Arc::new)
        })
    }

    pub(super) fn load(
        entity: &Entity,
        instance: &Instance,
        load_clip: impl FnOnce() -> Result<Arc<RigidAnimation>, String>,
    ) -> Result<Self, String> {
        if unique_property(entity, "StartDisabled")?.is_some_and(|value| !matches!(value, "" | "0"))
        {
            return Err("Enable the model at map start to preview its animation".into());
        }
        if !instance.has_geometry() || instance.appearance.opacity() <= 0.0 {
            return Err("Animation preview needs a visible model mesh".into());
        }
        instance.asset.materials()?;
        let clip = load_clip()?;
        let bone_deltas = clip
            .bones()
            .iter()
            .map(|bone| bone.initial_delta())
            .collect::<Box<_>>();
        let bounds = instance.rigid_preview_bone_bounds(clip.vertex_bones(), &bone_deltas)?;
        let mut motions = Vec::with_capacity(bounds.len());
        for (bone, bounds) in clip.bones().iter().zip(bounds) {
            let pivot = instance.origin + instance.rotation * bone.initial_position();
            let rotations = bone.rotation_deltas();
            let offsets = bone
                .translations()
                .iter()
                .map(|&offset| (instance.rotation * offset).as_vec3())
                .collect::<Vec<_>>();
            if let Some((low, high)) = bounds {
                let (low, high) = if rotations.is_some() {
                    let radius = (low - pivot).abs().max((high - pivot).abs()).length();
                    let extent = DVec3::splat(radius);
                    (pivot - extent, pivot + extent)
                } else {
                    (low, high)
                };
                for offset in &offsets {
                    let offset = offset.as_dvec3();
                    if [low + offset, high + offset].iter().any(|point| {
                        !point.is_finite() || point.abs().max_element() > SOURCE_COORDINATE_LIMIT
                    }) {
                        return Err("Animated model mesh leaves Source map coordinates".into());
                    }
                }
            }
            let mut motion = ModelMotion::new(clip.duration() as f32, offsets, clip.looping())?;
            if let Some(rotations) = rotations {
                let basis = instance.rotation;
                let inverse = basis.conjugate();
                let samples = std::iter::once(DQuat::IDENTITY)
                    .chain(
                        rotations[1..]
                            .iter()
                            .map(|&sample| (basis * sample * inverse).normalize()),
                    )
                    .collect();
                motion = motion.with_rotation(pivot, samples)?;
            }
            motions.push(motion);
        }
        let initial = instance.with_rigid_preview_pose(clip.vertex_bones(), bone_deltas.clone())?;
        Ok(Self {
            initial,
            clip,
            bone_deltas,
            motions: motions.into_boxed_slice(),
        })
    }

    pub(super) fn duration(&self) -> f64 {
        f64::from(self.clip.duration() as f32)
    }

    pub(super) fn looping(&self) -> bool {
        self.clip.looping()
    }

    pub(super) fn initial(&self) -> &Instance {
        &self.initial
    }

    pub(super) fn bone_motion(&self, bone: usize) -> Option<&ModelMotion> {
        self.motions.get(bone)
    }

    pub(super) fn at(&self, seconds: f64) -> Result<Instance, String> {
        let duration = self.duration();
        if !(0.0..=duration).contains(&seconds) {
            return Err(format!(
                "Animation time must be finite and within 0–{duration} seconds"
            ));
        }
        let seconds = seconds as f32;
        if self.looping() && f64::from(seconds) == duration {
            return Ok(self.initial.clone());
        }
        self.sample(seconds, ModelMotion::displacement_and_rotation_in_clip)
    }

    pub(super) fn at_particle_time(&self, seconds: f32) -> Result<Instance, String> {
        self.sample(seconds, ModelMotion::displacement_and_rotation)
    }

    fn sample(
        &self,
        seconds: f32,
        sample_bone: impl Fn(&ModelMotion, f32) -> Result<(Vec3, DQuat), String>,
    ) -> Result<Instance, String> {
        if seconds == 0.0 {
            return Ok(self.initial.clone());
        }
        let to_local = self.initial.rotation.conjugate();
        let mut bone_deltas = self.bone_deltas.clone();
        for ((delta, motion), bone) in bone_deltas
            .iter_mut()
            .zip(self.motions.iter())
            .zip(self.clip.bones())
        {
            let (offset, rotation) = sample_bone(motion, seconds)?;
            let offset = to_local * offset.as_dvec3();
            if rotation == DQuat::IDENTITY {
                delta.translation += offset;
            } else {
                let rotation = (to_local * rotation * self.initial.rotation).normalize();
                let pivot = bone.initial_position();
                let transform = DAffine3::from_rotation_translation(
                    rotation,
                    pivot + offset - rotation * pivot,
                );
                *delta = transform * *delta;
            }
        }
        self.initial
            .with_rigid_preview_pose(self.clip.vertex_bones(), bone_deltas)
    }
}
