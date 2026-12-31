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
    pub fn brush_bounds(&self, ids: &[ObjectId]) -> Result<(DVec3, DVec3), String> {
        let mut min = DVec3::splat(f64::INFINITY);
        let mut max = DVec3::splat(f64::NEG_INFINITY);
        if ids.is_empty() {
            return Err("Select one or more brushes".into());
        }
        for &id in ids {
            let brushes = match id {
                ObjectId::Solid(id) => {
                    let (_, solid) = map_core::subobject::solid(&self.document, id)
                        .map_err(|error| error.to_string())?;
                    std::slice::from_ref(solid)
                }
                ObjectId::Entity(id) => {
                    let entity = self
                        .document
                        .entity(id)
                        .ok_or_else(|| format!("Entity {id} is missing"))?;
                    if entity.solids.is_empty() {
                        return Err(format!("Select only brushes. Entity {id} has no brushes."));
                    }
                    &entity.solids[..]
                }
            };
            for brush in brushes {
                let [lo, hi] = super::working_region::display_solid_bounds(brush)
                    .ok_or_else(|| format!("Cannot measure brush {}", brush.id))?;
                min = min.min(lo);
                max = max.max(hi);
            }
        }
        Ok((min, max))
    }

    pub fn match_brush_range(
        &mut self,
        actor: Actor,
        mut update: crate::spatial::Update,
    ) -> Result<(), String> {
        if update.elevation.is_some() || update.depth.is_some() {
            return Err("Choose either Match selection or an explicit start and depth".into());
        }
        let (_, _, normal) = self
            .camera()
            .projection
            .axes()
            .ok_or("Choose Top, Front or Side to match the selected brushes")?;
        let (mins, maxs) = self.brush_bounds(&self.selected_ids())?;
        update.elevation = Some(mins[normal]);
        update.depth = Some(maxs[normal] - mins[normal]);
        self.set_spatial(actor, update)
    }

    pub fn brush_extent(&self, ids: &[ObjectId], extent: Extent) -> Option<DVec3> {
        let (mins, maxs) = self.brush_bounds(ids).ok()?;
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
        let (current_corner, maxs) = self.brush_bounds(ids)?;
        let current_size = maxs - current_corner;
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
                if current_size[axis] <= 0.0 {
                    return Err("Cannot resize a flat selection along this axis".into());
                }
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
