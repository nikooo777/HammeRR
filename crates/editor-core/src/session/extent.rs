use glam::DVec3;
use map_core::ObjectId;
use map_core::edit::Transform;
use map_core::primitive::MAX_COORDINATE;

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
        let mut size = [None; 3];
        let mut corner = [None; 3];
        let target = match extent {
            Extent::Size => &mut size,
            Extent::Corner => &mut corner,
        };
        *target.get_mut(axis).ok_or("Choose the X, Y or Z axis")? = Some(value);
        self.set_brush_box(actor, ids, size, corner, texture_lock)
    }

    pub fn set_brush_box(
        &mut self,
        actor: Actor,
        ids: &[ObjectId],
        size: [Option<f64>; 3],
        lowest_corner: [Option<f64>; 3],
        texture_lock: bool,
    ) -> Result<(), String> {
        let needs_brushes = "Select brushes to set their size or position";
        let current_size = self.brush_extent(ids, Extent::Size).ok_or(needs_brushes)?;
        let current_corner = self
            .brush_extent(ids, Extent::Corner)
            .ok_or(needs_brushes)?;
        if size
            .iter()
            .chain(&lowest_corner)
            .flatten()
            .any(|value| !value.is_finite())
        {
            return Err("Enter a finite number".into());
        }
        if size.iter().flatten().any(|&value| value <= 0.0) {
            return Err("A size must be greater than 0".into());
        }
        let mut transform = Transform {
            texture_lock,
            texture_scale_lock: Some(false),
            ..Transform::default()
        };
        for axis in 0..3 {
            if let Some(value) = size[axis] {
                transform.scale[axis] = value / current_size[axis];
            }
            if let Some(value) = lowest_corner[axis] {
                transform.translation[axis] = value - current_corner[axis];
            }
            if size[axis].or(lowest_corner[axis]).is_some() {
                let low = lowest_corner[axis].unwrap_or(current_corner[axis]);
                let high = low + size[axis].unwrap_or(current_size[axis]);
                if low.abs().max(high.abs()) > MAX_COORDINATE {
                    return Err("Brushes must stay within ±65536 units".into());
                }
            }
        }
        self.transform_objects(actor, ids, transform, Some(current_corner))?;
        Ok(())
    }
}
