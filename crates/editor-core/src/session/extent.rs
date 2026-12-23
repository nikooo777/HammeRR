use glam::DVec3;
use map_core::ObjectId;
use map_core::edit::Transform;

use super::{Actor, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    Size,
    Corner,
}

impl Session {
    pub fn brush_extent(&self, ids: &[ObjectId], extent: Extent) -> Option<DVec3> {
        let brushes_only = !ids.is_empty()
            && ids.iter().all(|id| match id {
                ObjectId::Solid(_) => true,
                ObjectId::Entity(id) => self
                    .document
                    .entity(*id)
                    .is_some_and(|entity| !entity.solids.is_empty()),
            });
        if !brushes_only {
            return None;
        }
        let (mins, maxs) = self.object_bounds_in(&self.document, ids)?;
        Some(match extent {
            Extent::Size => maxs - mins,
            Extent::Corner => mins,
        })
    }

    pub fn set_brush_extent(
        &mut self,
        actor: Actor,
        ids: &[ObjectId],
        extent: Extent,
        axis: usize,
        value: f64,
        texture_lock: bool,
    ) -> Result<(), String> {
        let current = self
            .brush_extent(ids, extent)
            .ok_or("Select brushes to set their size or position")?;
        let corner = self
            .brush_extent(ids, Extent::Corner)
            .ok_or("Select brushes to set their size or position")?;
        if !value.is_finite() {
            return Err("Enter a finite number".into());
        }
        let mut transform = Transform {
            texture_lock,
            texture_scale_lock: Some(false),
            ..Transform::default()
        };
        match extent {
            Extent::Size if value <= 0.0 => return Err("A size must be greater than 0".into()),
            Extent::Size => transform.scale[axis] = value / current[axis],
            Extent::Corner => transform.translation[axis] = value - current[axis],
        }
        self.transform_objects(actor, ids, transform, Some(corner))?;
        Ok(())
    }
}
