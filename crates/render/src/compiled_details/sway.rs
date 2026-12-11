use glam::{DVec3, Vec3};
use source_formats::bsp::{DetailProp, DetailProps, DetailSprite, MAX_DETAIL_PROPS};

use crate::SceneMesh;

use super::{Billboard, CARD_WIRE_EDGES, authored_card_rotation, rest_quads};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SwaySettings {
    pub time: f32,
    pub amplitude: f32,
    pub shape_direction_degrees: Option<f32>,
}

impl SwaySettings {
    pub const MAX_TIME: f32 = 60.0;
    pub const MAX_AMPLITUDE: f32 = 32.0;
    pub const MAX_SHAPE_DIRECTION_DEGREES: f32 = 180.0;

    pub fn validate(self, records: &DetailProps) -> Result<(), String> {
        self.validate_options(records)?;
        if self.amplitude > 0.0 {
            for (ordinal, prop) in records.props.iter().enumerate() {
                if swaying_sprite(prop) {
                    self.record_pose(records, prop, ordinal)?;
                }
            }
        }
        Ok(())
    }

    fn validate_options(self, records: &DetailProps) -> Result<(), String> {
        if !(0.0..=Self::MAX_TIME).contains(&self.time)
            || !(0.0..=Self::MAX_AMPLITUDE).contains(&self.amplitude)
        {
            return Err(format!(
                "Detail sway needs a time of 0–{} seconds and an amplitude of 0–{} units",
                Self::MAX_TIME,
                Self::MAX_AMPLITUDE
            ));
        }
        if self.shape_direction_degrees.is_some_and(|direction| {
            !(0.0..=Self::MAX_SHAPE_DIRECTION_DEGREES).contains(&direction)
        }) {
            return Err(format!(
                "Detail shape sway needs a direction of 0–{} degrees",
                Self::MAX_SHAPE_DIRECTION_DEGREES
            ));
        }
        if records.props.len() > MAX_DETAIL_PROPS {
            return Err("Detail sway exceeds the native detail record limit".into());
        }
        if self.amplitude > 0.0
            && self.shape_direction_degrees.is_none()
            && records
                .props
                .iter()
                .any(|prop| matches!(prop.kind, 2 | 3) && prop.sway != 0)
        {
            return Err(
                "Detail sway needs an explicit shape direction for a cross or tri with stored sway"
                    .into(),
            );
        }
        Ok(())
    }

    fn record_pose(
        self,
        records: &DetailProps,
        prop: &DetailProp,
        ordinal: usize,
    ) -> Result<CardPose, String> {
        let sprite = records
            .sprites
            .get(usize::from(prop.model))
            .ok_or("Detail sway sprite is unavailable")?;
        self.pose(*prop, *sprite)
            .map_err(|error| format!("Detail record {ordinal}: {error}"))
    }

    fn pose(self, mut prop: DetailProp, sprite: DetailSprite) -> Result<CardPose, String> {
        prop.scale = prop
            .native_sprite_scale()
            .map_err(|error| error.to_string())?;
        let strength = f32::from(prop.sway) * (1.0 / 255.0);
        let amplitude = strength * self.amplitude;
        let phase = self.time + prop.origin[0];
        let pose = if matches!(prop.kind, 2 | 3) {
            let mut quads = rest_quads(&prop, sprite)?
                .into_iter()
                .map(|quad| quad.map(|point| point.as_vec3()))
                .collect::<Vec<_>>();
            if amplitude > 0.0 {
                let direction = self.shape_direction_degrees.ok_or(
                    "Detail sway needs an explicit shape direction for a cross or tri with stored sway",
                )?;
                let (sin, cos) = direction.to_radians().sin_cos();
                let sway = Vec3::new(cos, sin, 0.0) * amplitude;
                for (branch, corners) in quads.iter_mut().enumerate() {
                    let phase = if prop.kind == 3 {
                        phase + branch as f32
                    } else {
                        phase
                    };
                    let shift = sway * phase.sin();
                    corners[0] += shift;
                    corners[3] += shift;
                }
            }
            CardPose::Shape(quads)
        } else if prop.orientation == 0 {
            let mut corners = rest_quads(&prop, sprite)?[0];
            let shift = amplitude * phase.sin();
            if shift != 0.0 {
                let displacement =
                    authored_card_rotation(prop.angles) * DVec3::NEG_Y * f64::from(shift);
                corners[0] += displacement;
                corners[3] += displacement;
            }
            CardPose::Fixed(corners.map(|point| point.as_vec3()))
        } else {
            let mut billboard = Billboard::new(&prop, sprite)?;
            let shift = amplitude * phase.sin();
            if shift != 0.0 {
                billboard.offsets[0][0] += shift;
                billboard.offsets[3][0] += shift;
            }
            CardPose::Billboard(billboard)
        };
        if self.amplitude > 0.0
            && pose.bounds().iter().any(|point| {
                !point.is_finite()
                    || point.abs().max_element() > map_core::checks::SOURCE_COORDINATE_LIMIT
            })
        {
            return Err("Detail sway leaves finite Source map coordinates".into());
        }
        Ok(pose)
    }
}

enum CardPose {
    Fixed([Vec3; 4]),
    Shape(Vec<[Vec3; 4]>),
    Billboard(Billboard),
}

impl CardPose {
    fn quads(&self) -> &[[Vec3; 4]] {
        match self {
            Self::Fixed(corners) => std::slice::from_ref(corners),
            Self::Shape(quads) => quads,
            Self::Billboard(_) => &[],
        }
    }

    fn bounds(&self) -> [DVec3; 2] {
        match self {
            Self::Billboard(billboard) => billboard.bounds(),
            _ => self.quads().iter().flatten().fold(
                [DVec3::MAX, DVec3::MIN],
                |[low, high], point| {
                    let point = point.as_dvec3();
                    [low.min(point), high.max(point)]
                },
            ),
        }
    }
}

fn swaying_sprite(prop: &DetailProp) -> bool {
    matches!(prop.kind, 1..=3) && prop.sway != 0
}

impl SceneMesh {
    pub fn set_compiled_detail_sway(
        &mut self,
        records: &DetailProps,
        settings: SwaySettings,
    ) -> Result<(), String> {
        settings.validate_options(records)?;
        if self.detail_parts.len() != records.props.len() {
            return Err("Detail sway requires complete native record ranges".into());
        }
        let mut poses = Vec::new();
        poses
            .try_reserve_exact(
                records
                    .props
                    .iter()
                    .filter(|prop| swaying_sprite(prop))
                    .count(),
            )
            .map_err(|_| "Detail sway pose allocation failed")?;
        let mut seen = [false; MAX_DETAIL_PROPS];
        for (index, part) in self.detail_parts.iter().enumerate() {
            let prop = records
                .props
                .get(part.ordinal)
                .ok_or("Detail sway record is unavailable")?;
            if std::mem::replace(&mut seen[part.ordinal], true) {
                return Err("Detail sway record ranges repeat an ordinal".into());
            }
            if !swaying_sprite(prop) {
                continue;
            }
            let pose = settings.record_pose(records, prop, part.ordinal)?;
            let [vertices, wires, billboards] = match &pose {
                CardPose::Billboard(_) => [4, 0, 1],
                _ => [pose.quads().len() * 4, pose.quads().len() * 8, 0],
            };
            if self.vertices.get(part.vertices.clone()).map(<[_]>::len) != Some(vertices)
                || self.wire_lines.get(part.wires.clone()).map(<[_]>::len) != Some(wires)
                || self
                    .detail_billboards
                    .get(part.billboards.clone())
                    .map(<[_]>::len)
                    != Some(billboards)
            {
                return Err(
                    "Detail sway ranges are inconsistent with the saved sprite geometry".into(),
                );
            }
            poses.push((index, pose));
        }

        if poses.is_empty() {
            return Ok(());
        }
        for (index, pose) in poses {
            let part = &mut self.detail_parts[index];
            part.bounds = pose.bounds();
            let vertices = &mut self.vertices[part.vertices.clone()];
            match pose {
                CardPose::Billboard(billboard) => {
                    for (vertex, offsets) in vertices.iter_mut().zip(billboard.offsets) {
                        vertex.lightmap[..2].copy_from_slice(&offsets);
                    }
                    self.detail_billboards[part.billboards.start] = billboard;
                }
                fixed => {
                    let (vertices, _) = vertices.as_chunks_mut::<4>();
                    let wires = &mut self.wire_lines[part.wires.clone()];
                    let (wires, _) = wires.as_chunks_mut::<8>();
                    for ((vertices, wires), corners) in
                        vertices.iter_mut().zip(wires).zip(fixed.quads())
                    {
                        let corners = corners.map(|point| point.to_array());
                        for (vertex, corner) in vertices.iter_mut().zip(corners) {
                            vertex.position = corner;
                        }
                        let (edges, _) = wires.as_chunks_mut::<2>();
                        for (edge, (a, b)) in edges.iter_mut().zip(CARD_WIRE_EDGES) {
                            edge[0].position = corners[a];
                            edge[1].position = corners[b];
                        }
                    }
                }
            }
        }
        [self.mins, self.maxs] =
            self.detail_parts
                .iter()
                .fold([Vec3::MAX, Vec3::MIN], |[low, high], part| {
                    [
                        low.min(part.bounds[0].as_vec3()),
                        high.max(part.bounds[1].as_vec3()),
                    ]
                });
        Ok(())
    }
}
