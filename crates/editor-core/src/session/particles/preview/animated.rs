use std::{collections::HashMap, sync::Arc};

use glam::DAffine3;
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use render::{models::Instance, particle_preview::ModelMotion};
use source_formats::{gamefs::GameFs, model::RigidAnimation, vmf::Entity};

use crate::session::model_attachments::parent_attachment_frame;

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
    clip: Arc<RigidAnimation>,
    bone_deltas: Box<[DAffine3]>,
    motions: Box<[ModelMotion]>,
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
        let bone_deltas = clip
            .bones()
            .iter()
            .map(|bone| bone.initial_delta())
            .collect::<Box<_>>();
        let bounds = instance.rigid_preview_bone_bounds(clip.vertex_bones(), &bone_deltas)?;
        let mut motions = Vec::with_capacity(bounds.len());
        for (bone, bounds) in clip.bones().iter().zip(bounds) {
            let offsets = bone
                .translations()
                .iter()
                .map(|&offset| (instance.rotation * offset).as_vec3())
                .collect::<Vec<_>>();
            if let Some((low, high)) = bounds {
                for offset in &offsets {
                    let offset = offset.as_dvec3();
                    if [low + offset, high + offset].iter().any(|point| {
                        !point.is_finite() || point.abs().max_element() > SOURCE_COORDINATE_LIMIT
                    }) {
                        return Err("Animated parent mesh leaves Source map coordinates".into());
                    }
                }
            }
            motions.push(ModelMotion::new(
                clip.duration() as f32,
                offsets,
                clip.looping(),
            )?);
        }
        let initial = instance.with_rigid_preview_pose(clip.vertex_bones(), bone_deltas.clone())?;
        Ok(Self {
            initial,
            clip,
            bone_deltas,
            motions: motions.into_boxed_slice(),
        })
    }

    pub(super) fn attached_motion(
        &self,
        child: &Entity,
        attachment: &str,
    ) -> Result<ModelMotion, String> {
        let (frame, bone) =
            parent_attachment_frame(&self.initial, attachment, SOURCE_COORDINATE_LIMIT)?;
        checked_parent_offset(frame, child)?;
        self.motions
            .get(bone)
            .cloned()
            .ok_or_else(|| "Animated parent attachment bone is unavailable".into())
    }

    pub(super) fn at(&self, seconds: f32) -> Result<Instance, String> {
        if seconds == 0.0 {
            return Ok(self.initial.clone());
        }
        let to_local = self.initial.rotation.conjugate();
        let mut bone_deltas = self.bone_deltas.clone();
        for (delta, motion) in bone_deltas.iter_mut().zip(self.motions.iter()) {
            delta.translation += to_local * motion.displacement(seconds)?.as_dvec3();
        }
        self.initial
            .with_rigid_preview_pose(self.clip.vertex_bones(), bone_deltas)
    }
}
