use glam::{DVec3, Vec2, Vec3};
use source_formats::bsp::{DetailProp, DetailProps, DetailSprite, MAX_DETAIL_PROPS};
#[cfg(target_arch = "x86_64")]
use source_formats::native_math::inverse_sqrt_refined;

use crate::SceneMesh;

use super::{Billboard, CARD_WIRE_EDGES, authored_card_rotation, rest_quads};

#[derive(
    Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct ShapeAvoidance {
    pub start_xy: [f32; 2],
    pub end_xy: [f32; 2],
    #[schemars(range(min = 1, max = 64))]
    pub updates: u8,
    #[schemars(range(min = 1, max = 1024))]
    pub radius: f32,
    #[schemars(range(min = 0, max = 32))]
    pub force: f32,
    #[schemars(range(min = 0, max = 32))]
    pub recovery_per_update: f32,
}

impl ShapeAvoidance {
    const MAX_UPDATES: u8 = 64;
    const MAX_RADIUS: f32 = 1024.0;
    const MAX_FORCE: f32 = 32.0;
    const MAX_RECOVERY: f32 = 32.0;
    const MIN_ACTIVE_FORCE: f32 = 0.1;

    fn validate(self) -> Result<(), String> {
        let limit = map_core::checks::SOURCE_COORDINATE_LIMIT as f32;
        if self
            .start_xy
            .into_iter()
            .chain(self.end_xy)
            .any(|value| !(-limit..=limit).contains(&value))
        {
            return Err(format!(
                "Shape avoidance player coordinates must fit ±{limit} Source units"
            ));
        }
        if !(1..=Self::MAX_UPDATES).contains(&self.updates) {
            return Err("Shape avoidance needs 1–64 draw updates".into());
        }
        if self.updates == 1 && self.start_xy != self.end_xy {
            return Err(
                "Shape avoidance needs at least two updates for different endpoints".into(),
            );
        }
        if !(1.0..=Self::MAX_RADIUS).contains(&self.radius)
            || !(0.0..=Self::MAX_FORCE).contains(&self.force)
            || !(0.0..=Self::MAX_RECOVERY).contains(&self.recovery_per_update)
        {
            return Err(
                "Shape avoidance needs a radius of 1–1024 units and force and recovery of 0–32"
                    .into(),
            );
        }
        if !cfg!(target_arch = "x86_64") && self.force >= Self::MIN_ACTIVE_FORCE {
            return Err("Native shape avoidance requires x86-64".into());
        }
        Ok(())
    }

    fn sample(self, origin: [f32; 3]) -> Vec3 {
        if self.force < Self::MIN_ACTIVE_FORCE {
            return Vec3::ZERO;
        }
        let origin = Vec2::new(origin[0], origin[1]);
        let start = Vec2::from_array(self.start_xy);
        let end = Vec2::from_array(self.end_xy);
        let travel = end - start;
        let last = self.updates - 1;
        let inverse_radius = self.radius.recip();
        let mut current = Vec2::ZERO;
        for update in 0..=last {
            let player = if update == last {
                end
            } else {
                start + travel * (f32::from(update) / f32::from(last))
            };
            let direction = origin - player;
            let squared_distance = direction.length_squared();
            let distance = squared_distance.sqrt();
            let strength = if distance <= self.radius {
                (1.0 - (distance * inverse_radius).clamp(0.0, 1.0)) * self.force
            } else {
                0.0
            };
            let target = if strength > 0.0 {
                direction * strength * inverse_sqrt_refined(squared_distance + 1.0e-10)
            } else {
                Vec2::ZERO
            };
            let speed = if target.length_squared() > current.length_squared() {
                10.0
            } else {
                self.recovery_per_update
            };
            current = Vec2::new(
                approach(target.x, current.x, speed),
                approach(target.y, current.y, speed),
            );
        }
        current.extend(0.0)
    }
}

fn approach(target: f32, current: f32, speed: f32) -> f32 {
    let delta = target - current;
    if delta > speed {
        current + speed
    } else if delta < -speed {
        current - speed
    } else {
        target
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn inverse_sqrt_refined(_: f32) -> f32 {
    unreachable!("Shape avoidance checks the architecture before sampling")
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SwaySettings {
    pub time: f32,
    pub amplitude: f32,
    pub shape_direction_degrees: Option<f32>,
    pub shape_direction_seed: Option<u32>,
    pub shape_avoidance: Option<ShapeAvoidance>,
}

impl SwaySettings {
    pub const MAX_TIME: f32 = 60.0;
    pub const MAX_AMPLITUDE: f32 = 32.0;
    pub const MAX_SHAPE_DIRECTION_DEGREES: f32 = 180.0;

    pub fn active(self) -> bool {
        self.amplitude > 0.0 || self.shape_avoidance.is_some()
    }

    pub fn validate(self, records: &DetailProps) -> Result<(), String> {
        self.validate_options(records)?;
        if self.active() {
            for (ordinal, prop) in records.props.iter().enumerate() {
                if supports_motion(prop) {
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
        if let Some(avoidance) = self.shape_avoidance {
            avoidance.validate()?;
            if !records.props.iter().any(|prop| matches!(prop.kind, 2 | 3)) {
                return Err("Shape avoidance requires at least one compiled cross or tri".into());
            }
        }
        let swaying_shapes = records
            .props
            .iter()
            .any(|prop| matches!(prop.kind, 2 | 3) && prop.sway != 0);
        match (self.shape_direction_degrees, self.shape_direction_seed) {
            (Some(_), Some(_)) => {
                return Err("Choose either a fixed shape direction or a per-shape seed".into());
            }
            (_, Some(_)) if !swaying_shapes => {
                return Err("Per-shape sway needs a compiled cross or tri with stored sway".into());
            }
            (None, None) if self.amplitude > 0.0 && swaying_shapes => {
                return Err(
                    "Enter a fixed angle or a per-shape seed for swaying crosses and tris".into(),
                );
            }
            _ => {}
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
        self.pose(*prop, *sprite, ordinal)
            .map_err(|error| format!("Detail record {ordinal}: {error}"))
    }

    fn pose(
        self,
        mut prop: DetailProp,
        sprite: DetailSprite,
        ordinal: usize,
    ) -> Result<CardPose, String> {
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
            let avoidance = self.shape_avoidance.map_or(Vec3::ZERO, |settings| {
                let offset = settings.sample(prop.origin);
                if prop.kind == 2 {
                    let half_width =
                        ((sprite.lower_right[0] - sprite.upper_left[0]) * 0.5) * prop.scale;
                    (offset * 2.0) * half_width
                } else {
                    let scaled_width =
                        sprite.lower_right[0] * prop.scale - sprite.upper_left[0] * prop.scale;
                    offset * scaled_width
                }
            });
            let sway = if amplitude > 0.0 {
                let direction = match self.shape_direction_seed {
                    Some(seed) => map_core::sampling::SplitMix64::at(u64::from(seed), ordinal)
                        .range([0.0, f64::from(Self::MAX_SHAPE_DIRECTION_DEGREES)])
                        as f32,
                    None => self
                        .shape_direction_degrees
                        .ok_or("Missing shape sway direction")?,
                };
                let (sin, cos) = direction.to_radians().sin_cos();
                Some(Vec3::new(cos, sin, 0.0) * amplitude)
            } else {
                None
            };
            for (branch, corners) in quads.iter_mut().enumerate() {
                let mut shift = avoidance;
                if let Some(sway) = sway {
                    let phase = if prop.kind == 3 {
                        phase + branch as f32
                    } else {
                        phase
                    };
                    shift += sway * phase.sin();
                }
                if shift != Vec3::ZERO {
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
        if self.active()
            && pose.bounds().iter().any(|point| {
                !point.is_finite()
                    || point.abs().max_element() > map_core::checks::SOURCE_COORDINATE_LIMIT
            })
        {
            return Err("Detail sprite motion leaves finite Source map coordinates".into());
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

fn supports_motion(prop: &DetailProp) -> bool {
    matches!(prop.kind, 2 | 3) || prop.kind == 1 && prop.sway != 0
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
                    .filter(|prop| supports_motion(prop))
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
            if !supports_motion(prop) {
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
