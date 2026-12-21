use glam::{DAffine3, DVec3};
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use source_formats::render_color::RenderFx;

use super::Instance;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum FxWarp {
    #[default]
    None,
    StretchX,
    StretchZ,
    ShiftX,
    ShiftY,
    ShiftZ,
}

impl FxWarp {
    pub const ALL: [(Self, &'static str); 6] = [
        (Self::None, "None"),
        (Self::StretchX, "Stretch X"),
        (Self::StretchZ, "Stretch Z"),
        (Self::ShiftX, "Shift X"),
        (Self::ShiftY, "Shift Y"),
        (Self::ShiftZ, "Shift Z"),
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::StretchX => "stretch_x",
            Self::StretchZ => "stretch_z",
            Self::ShiftX => "shift_x",
            Self::ShiftY => "shift_y",
            Self::ShiftZ => "shift_z",
        }
    }

    pub fn range(self) -> std::ops::RangeInclusive<f64> {
        match self {
            Self::None => 0.0..=0.0,
            Self::StretchX | Self::StretchZ => 1.0..=1.484,
            Self::ShiftX | Self::ShiftY | Self::ShiftZ => -10.0..=10.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FxShape {
    pub warp: FxWarp,
    pub value: f64,
    pub age_ms: u8,
}

impl FxShape {
    pub fn key(self) -> (u8, u32, u8) {
        (self.warp as u8, (self.value as f32).to_bits(), self.age_ms)
    }

    pub fn validate(self) -> Result<(), String> {
        if self.age_ms > 100 {
            return Err("Explode age must be in 0–100 ms".into());
        }
        let range = self.warp.range();
        if !range.contains(&self.value) {
            return Err(format!(
                "FX warp {} requires a value from {} to {}",
                self.warp.name(),
                range.start(),
                range.end()
            ));
        }
        let sample = f64::from(self.value as f32);
        if sample != self.value && (sample == 0.0 || sample == 1.0 && *range.start() == 1.0) {
            return Err("FX warp is too small for the model transform".into());
        }
        Ok(())
    }

    pub fn active(self, instance: &Instance) -> bool {
        if !instance.appearance.can_be_visible() || instance.asset.model.header.is_static_prop() {
            return false;
        }
        match instance.appearance.fx {
            RenderFx::Explode => self.age_ms > 0,
            RenderFx::Distort | RenderFx::Hologram => match self.warp {
                FxWarp::None => false,
                FxWarp::StretchX | FxWarp::StretchZ => self.value != 1.0,
                FxWarp::ShiftX | FxWarp::ShiftY | FxWarp::ShiftZ => self.value != 0.0,
            },
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum SurfaceFx {
    Shift(DVec3),
    Stretch { axis: DVec3, pivot: f64, extra: f64 },
}

impl SurfaceFx {
    fn stretch(root: DAffine3, axis: DVec3, factor: f32) -> Self {
        Self::Stretch {
            axis,
            pivot: root.translation.dot(axis),
            extra: f64::from(factor) - 1.0,
        }
    }

    fn point(self, instance: &Instance, position: [f32; 3]) -> DVec3 {
        let point = instance.scaled_point(position, instance.fx_scale());
        match self {
            Self::Shift(offset) => point + offset,
            Self::Stretch { axis, pivot, extra } => {
                point + axis * ((point.dot(axis) - pivot) * extra)
            }
        }
    }
}

impl Instance {
    fn fx_scale(&self) -> f64 {
        if (self.scale - 1.0).abs() <= f32::EPSILON {
            1.0
        } else {
            f64::from(self.scale)
        }
    }

    pub fn apply_fx_shape(&mut self, shape: FxShape) -> Result<(), String> {
        shape.validate()?;
        if !shape.active(self) {
            self.surface_fx = None;
            return Ok(());
        }
        if self.scale != 1.0
            && (self.asset.model.reference_bones <= 1 || self.preview_pose.is_some())
        {
            return Err("Scaled model FX requires a multi-bone model in its reference pose".into());
        }
        let (index, mut root) = self
            .asset
            .model
            .reference_root
            .ok_or("Model FX deformation requires one rigid root bone")?;
        if let Some(pose) = &self.preview_pose {
            root = *pose
                .bones
                .get(index)
                .ok_or("The posed model is missing its root bone")?
                * root;
        }
        let scale = self.fx_scale();
        root.translation *= scale;
        let root = DAffine3::from_rotation_translation(self.rotation, self.origin) * root;
        if !root.is_finite() {
            return Err("Model FX needs a finite root transform".into());
        }
        let fx = if self.appearance.fx == RenderFx::Explode {
            let axis = root
                .matrix3
                .y_axis
                .try_normalize()
                .ok_or("Model FX needs a nonzero root Y axis")?;
            let age = f32::from(shape.age_ms) / 1000.0;
            let factor = ((1.0 + 10.0 * f64::from(age)) as f32).min(2.0);
            SurfaceFx::stretch(root, axis, factor)
        } else {
            let factor = shape.value as f32;
            let amount = f64::from(factor) * scale;
            match shape.warp {
                FxWarp::StretchX => SurfaceFx::stretch(root, DVec3::X, factor),
                FxWarp::StretchZ => SurfaceFx::stretch(root, DVec3::Z, factor),
                FxWarp::ShiftX => SurfaceFx::Shift(DVec3::X * amount),
                FxWarp::ShiftY => SurfaceFx::Shift(DVec3::Y * amount),
                FxWarp::ShiftZ => SurfaceFx::Shift(DVec3::Z * amount),
                FxWarp::None => unreachable!(),
            }
        };
        if self.vertices().iter().any(|vertex| {
            let point = fx.point(self, vertex.position);
            !point.is_finite() || point.abs().max_element() > SOURCE_COORDINATE_LIMIT
        }) {
            return Err("Model FX deformation exceeds Source map coordinates".into());
        }
        self.surface_fx = Some(fx);
        Ok(())
    }

    pub(crate) fn surface_point(&self, position: [f32; 3]) -> DVec3 {
        match self.surface_fx {
            Some(fx) => fx.point(self, position),
            None => self.point(position),
        }
    }

    pub(crate) fn surface_direction(&self, local: DVec3) -> DVec3 {
        let direction = self.rotation * local;
        // Studio skinning uses the same linear basis for positions, normals and tangents.
        if let Some(SurfaceFx::Stretch { axis, extra, .. }) = self.surface_fx {
            direction + axis * (direction.dot(axis) * extra)
        } else {
            direction
        }
    }
}
