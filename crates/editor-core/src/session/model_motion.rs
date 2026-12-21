use std::sync::Arc;

use glam::DAffine3;
use map_core::ObjectId;
use render::{
    models::Instance,
    particle_preview::{ModelMotion, ModelMotions, checked_time},
};
use source_formats::{gamefs::GameFs, model::RigidAnimation, vmf::Entity};

use super::model_attachments::unique_property;

pub(super) struct Motion {
    initial: Instance,
    clip: Arc<RigidAnimation>,
    bone_deltas: Box<[DAffine3]>,
    motions: Arc<ModelMotions>,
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
        if !instance.has_geometry() || !instance.appearance.can_be_visible() {
            return Err("Animation preview needs a visible model mesh".into());
        }
        instance.asset.materials()?;
        let clip = load_clip()?;
        let bone_deltas = clip
            .bones()
            .iter()
            .map(|bone| bone.initial_delta())
            .collect::<Box<_>>();
        let bounds = instance.rigid_preview_bone_bounds(clip.mesh(), &bone_deltas)?;
        let motions = ModelMotions::new(&clip, instance.origin, instance.rotation)?;
        for (index, bounds) in bounds.into_iter().enumerate() {
            let motion = motions
                .bone(index)
                .ok_or("Animated model bone is unavailable")?;
            if let Some((low, high)) = bounds {
                motion.validate_bounds(low, high)?;
            }
        }
        let initial = instance.with_rigid_preview_pose(clip.mesh(), bone_deltas.clone())?;
        Ok(Self {
            initial,
            clip,
            bone_deltas,
            motions,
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

    pub(super) fn bone_motion(&self, bone: usize) -> Option<ModelMotion> {
        self.motions.bone(bone)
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
        self.sample(seconds, ModelMotions::deltas_in_clip)
    }

    pub(super) fn at_particle_time(&self, seconds: f32) -> Result<Instance, String> {
        if self.duration() == 0.0 {
            checked_time(f64::from(seconds))?;
            return Ok(self.initial.clone());
        }
        self.sample(seconds, ModelMotions::deltas_at_particle_time)
    }

    fn sample(
        &self,
        seconds: f32,
        sample_bones: impl FnOnce(&ModelMotions, f32) -> Result<Vec<DAffine3>, String>,
    ) -> Result<Instance, String> {
        if seconds == 0.0 {
            return Ok(self.initial.clone());
        }
        let mut deltas = sample_bones(&self.motions, seconds)?;
        for (delta, &initial) in deltas.iter_mut().zip(self.bone_deltas.iter()) {
            *delta *= initial;
        }
        self.initial
            .with_rigid_preview_pose(self.clip.mesh(), deltas.into_boxed_slice())
    }
}
