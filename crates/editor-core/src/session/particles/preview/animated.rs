use std::{collections::HashMap, sync::Arc};

use map_core::checks::SOURCE_COORDINATE_LIMIT;
use render::{models::Instance, particle_preview::ModelMotion};
use source_formats::{gamefs::GameFs, model::RigidAnimation, vmf::Entity};

use crate::session::{model_attachments::named_attachment_frame, model_motion::Motion};

use super::checked_parent_offset;

const MAX_CACHED_CLIPS: usize = 16;

type ClipKey = ([u8; 32], String, String, bool);

#[derive(Default)]
pub(super) struct Cache {
    epoch: u64,
    clips: HashMap<ClipKey, Result<Arc<RigidAnimation>, String>>,
}

impl Cache {
    fn clip(
        &mut self,
        game: &GameFs,
        instance: &Instance,
        entity: &Entity,
        sequence: &str,
        epoch: u64,
    ) -> Result<Arc<RigidAnimation>, String> {
        if epoch != self.epoch {
            self.epoch = epoch;
            self.clips.clear();
        }
        RigidAnimation::validate_sequence_name(sequence).map_err(|error| error.to_string())?;
        let identity = instance
            .asset
            .source_identity()
            .ok_or("Animated model needs its original mounted model sources")?;
        let validate_prop = entity
            .classname()
            .is_some_and(|name| name.eq_ignore_ascii_case("prop_dynamic"));
        let key = (
            identity,
            instance.asset.path.clone(),
            sequence.to_ascii_lowercase(),
            validate_prop,
        );
        if let Some(clip) = self.clips.get(&key) {
            return clip.clone();
        }
        if self.clips.len() == MAX_CACHED_CLIPS {
            return Err(
                "Particle preview model animation cache is full. Reload models to clear it".into(),
            );
        }
        let clip = crate::session::checks::verify_dynamic_prop_data(game, entity)
            .and_then(|()| {
                instance.asset.rigid_animation(
                    game,
                    sequence,
                    &render::models::AnimationStart::Initial(Default::default()),
                )
            })
            .and_then(|clip| {
                clip.validate_particle_motion().map_err(|e| e.to_string())?;
                Ok(Arc::new(clip))
            });
        self.clips.insert(key, clip.clone());
        clip
    }
}

pub(super) struct Parent(Motion);

impl Parent {
    pub(super) fn resolve(
        cache: &mut Cache,
        game: &GameFs,
        epoch: u64,
        entity: &Entity,
        instance: &Instance,
        sequence: &str,
    ) -> Result<Self, String> {
        Motion::load(entity, instance, || {
            cache.clip(game, instance, entity, sequence, epoch)
        })
        .map(Self)
    }

    pub(super) fn attached_motion(
        &self,
        child: &Entity,
        attachment: &str,
    ) -> Result<ModelMotion, String> {
        let initial = self.0.initial();
        let (frame, point) =
            named_attachment_frame(initial, attachment, SOURCE_COORDINATE_LIMIT, true)?;
        checked_parent_offset(frame, child)?;
        let motion = self
            .0
            .bone_motion(point.bone)
            .ok_or("Animated parent attachment bone is unavailable")?;
        if motion.has_rotation() && point.world_aligned() {
            return Err("Rotating particle bindings need a bone-aligned model attachment".into());
        }
        Ok(motion)
    }

    pub(super) fn at(&self, seconds: f32) -> Result<Instance, String> {
        self.0.at_particle_time(seconds)
    }
}
