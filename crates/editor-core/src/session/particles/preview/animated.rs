use std::{collections::HashMap, sync::Arc};

use glam::{DAffine3, DQuat, Vec3};
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use render::{models::Instance, particle_preview::ModelMotion};
use source_formats::{gamefs::GameFs, model::RigidAnimation, vmf::Entity};

use crate::session::model_attachments::parent_frame;

use super::{checked_parent_offset, unique_property};

const MAX_CACHED_CLIPS: usize = 16;
const MAX_SEQUENCE_BYTES: usize = 63;

type ClipKey = ([u8; 32], String);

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
        sequence: &str,
        epoch: u64,
    ) -> Result<Arc<RigidAnimation>, String> {
        if epoch != self.epoch {
            self.epoch = epoch;
            self.clips.clear();
        }
        if sequence.len() > MAX_SEQUENCE_BYTES || sequence.chars().any(char::is_control) {
            return Err(format!(
                "Animated model needs a literal Default Animation within {MAX_SEQUENCE_BYTES} bytes"
            ));
        }
        let identity = instance
            .asset
            .source_identity()
            .ok_or("Animated model needs its original mounted model sources")?;
        let key = (identity, sequence.to_ascii_lowercase());
        if let Some(clip) = self.clips.get(&key) {
            return clip.clone();
        }
        if self.clips.len() == MAX_CACHED_CLIPS {
            return Err(
                "Particle preview model animation cache is full. Reload models to clear it".into(),
            );
        }
        let clip = instance.asset.rigid_animation(game, sequence).map(Arc::new);
        self.clips.insert(key, clip.clone());
        clip
    }
}

pub(super) struct Parent {
    initial: Instance,
    motion: ModelMotion,
}

impl Parent {
    pub(super) fn resolve(
        cache: &mut Cache,
        game: &GameFs,
        epoch: u64,
        entity: &Entity,
        instance: &Instance,
        sequence: &str,
    ) -> Result<Self, String> {
        if unique_property(entity, "StartDisabled")?.is_some_and(|value| !matches!(value, "" | "0"))
        {
            return Err("Enable the parent model at map start to preview its animation".into());
        }
        if !instance.has_geometry() || instance.appearance.opacity() <= 0.0 {
            return Err("Animated particle attachments need a visible parent model mesh".into());
        }
        instance.asset.materials()?;
        let clip = cache.clip(game, instance, sequence, epoch)?;
        let frame = DAffine3::from_rotation_translation(instance.rotation, instance.origin)
            * clip.root_start()
            * clip.root_reference().inverse();
        let mut initial = instance.clone();
        initial.origin = frame.translation;
        initial.rotation = DQuat::from_mat3(&frame.matrix3).normalize();
        let (low, high) = initial.bounds();
        let offsets = clip
            .translations()
            .iter()
            .map(|&offset| (instance.rotation * offset).as_vec3())
            .collect::<Vec<_>>();
        for offset in &offsets {
            let offset = offset.as_dvec3();
            if [low + offset, high + offset].iter().any(|point| {
                !point.is_finite() || point.abs().max_element() > SOURCE_COORDINATE_LIMIT
            }) {
                return Err("Animated parent mesh leaves Source map coordinates".into());
            }
        }
        let motion = ModelMotion::new(clip.duration() as f32, offsets)?;
        Ok(Self { initial, motion })
    }

    pub(super) fn attached_motion(
        &self,
        child: &Entity,
        attachment: &str,
    ) -> Result<ModelMotion, String> {
        let frame = parent_frame(&self.initial, Some(attachment), SOURCE_COORDINATE_LIMIT)?;
        checked_parent_offset(frame, child)?;
        Ok(self.motion.clone())
    }

    pub(super) fn at(&self, seconds: f32) -> Result<Instance, String> {
        let offset: Vec3 = self.motion.displacement(seconds)?;
        let mut posed = self.initial.clone();
        posed.origin += offset.as_dvec3();
        Ok(posed)
    }
}
