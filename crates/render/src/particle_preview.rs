use std::sync::{
    Arc, Weak,
    atomic::{AtomicU64, Ordering},
};

use glam::{DQuat, DVec3, Quat, Vec3};
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use source_formats::bsp::{AuthoredLightStyles, LightingKind, PointLighting};
use source_formats::gamefs::GameFs;
use source_formats::model::MAX_RIGID_ANIMATION_FRAMES;
use source_formats::particle::{MAX_PREVIEW_COLLECTIONS, Program};
use source_formats::vtf::{PARTICLE_SHEET_SAMPLE_COUNT, SheetFramePair};

mod appearance;
mod simulation;
pub(crate) use appearance::Appearance;
use appearance::{CardKind, CardTexture};
pub use simulation::MAX_NAMED_CONTROL_POINTS;
use simulation::{Sample, Simulation, TimelineStart};

pub const MAX_TIME: f64 = simulation::MAX_SECONDS as f64;
pub const MAX_ENTITIES: usize = 16;
pub(crate) const MAX_QUADS: usize = MAX_ENTITIES * simulation::MAX_PARTICLES;
const CHILD_SEED_OFFSET: u64 = 129;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Off,
    Selected,
    All,
}

impl Scope {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "off" => Ok(Self::Off),
            "selected" => Ok(Self::Selected),
            "all" => Ok(Self::All),
            _ => Err("Particle preview must be off, selected or all".into()),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Selected => "selected",
            Self::All => "all",
        }
    }
}

pub fn checked_time(seconds: f64) -> Result<f32, String> {
    if !(0.0..=MAX_TIME).contains(&seconds) {
        return Err(format!(
            "Particle time must be finite and between 0 and {MAX_TIME} seconds"
        ));
    }
    Ok(seconds as f32)
}

#[derive(Debug)]
pub struct Asset {
    collections: Vec<CollectionAsset>,
    appearances: Vec<Appearance>,
    bytes: usize,
    pub(crate) id: u64,
}

#[derive(Debug)]
struct CollectionAsset {
    simulation: Simulation,
    appearance: usize,
    seed_offset: u64,
    parent: Option<usize>,
    start: TimelineStart,
}

struct AppearanceRequest<'a> {
    material: &'a str,
    card: Option<CardKind>,
    bubble: bool,
    sequences: Vec<u8>,
}

impl Asset {
    pub fn load(fs: &GameFs, program: &Program) -> Result<Arc<Self>, String> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let mut collections = Vec::new();
        compile_collections(program, 0, None, TimelineStart::default(), &mut collections)?;
        let peak: usize = collections
            .iter()
            .map(|collection| collection.simulation.maximum_live_particles_for(0))
            .sum();
        if peak > simulation::MAX_PARTICLES {
            return Err("Particle hierarchy exceeds the per-source particle budget".into());
        }

        let mut requests: Vec<AppearanceRequest<'_>> = Vec::new();
        let mut assignments = Vec::with_capacity(collections.len());
        for collection in &collections {
            let simulation = &collection.simulation;
            let material = simulation.material();
            let card = simulation.sprite_card_kind();
            let bubble = simulation.is_ambient_bubble();
            let index = match requests.iter().position(|request| {
                request.material == material && request.card == card && request.bubble == bubble
            }) {
                Some(index) => index,
                None => {
                    let index = requests.len();
                    requests.push(AppearanceRequest {
                        material,
                        card,
                        bubble,
                        sequences: Vec::new(),
                    });
                    index
                }
            };
            for sequence in simulation.sprite_card_sequences().into_iter().flatten() {
                if !requests[index].sequences.contains(&sequence) {
                    requests[index].sequences.push(sequence);
                }
            }
            assignments.push(index);
        }
        let appearances = requests
            .into_iter()
            .map(|request| {
                let card = request.card.map(|kind| CardTexture {
                    kind,
                    sequences: &request.sequences,
                });
                Appearance::load(fs, request.material, card, request.bubble)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if assignments[1..]
            .iter()
            .any(|&index| appearances[index].refractive)
        {
            return Err("Particle refraction requires the root collection".into());
        }
        for (collection, appearance) in collections.iter_mut().zip(assignments) {
            let atlas = appearances[appearance]
                .sprite_card
                .as_ref()
                .and_then(|card| card.animated_atlas.as_ref());
            collection.simulation.bind_sequence_lifetimes(atlas)?;
            collection.appearance = appearance;
        }
        let mut bytes = size_of::<Self>()
            + collections.capacity() * size_of::<CollectionAsset>()
            + appearances.capacity() * size_of::<Appearance>();
        bytes += collections
            .iter()
            .map(|collection| {
                collection.simulation.material().len()
                    + collection.simulation.retained_sequence_bytes()
            })
            .sum::<usize>();
        for appearance in &appearances {
            bytes += texture_bytes(appearance)?;
        }
        Ok(Arc::new(Self {
            collections,
            appearances,
            bytes,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        }))
    }

    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }

    pub fn uses_launch_orientation(&self) -> bool {
        self.collections
            .iter()
            .any(|collection| collection.simulation.uses_launch_orientation())
    }

    pub fn requires_fixed_launch_basis(&self) -> bool {
        self.collections
            .iter()
            .any(|collection| collection.simulation.requires_fixed_launch_basis())
    }

    pub fn uses_lighting_tint(&self) -> bool {
        self.collections
            .iter()
            .any(|collection| collection.simulation.uses_lighting_tint())
    }

    fn supports_timeline_tint(&self, authored_tree: bool) -> bool {
        match self.collections.as_slice() {
            [collection] => self.supports_continuous_water_tint(collection, false),
            [root, children @ ..] if authored_tree => {
                self.appearances[root.appearance].refractive
                    && !root.simulation.uses_lighting_tint()
                    && children
                        .iter()
                        .all(|child| self.supports_continuous_water_tint(child, true))
            }
            _ => false,
        }
    }

    fn supports_continuous_water_tint(&self, collection: &CollectionAsset, vertical: bool) -> bool {
        let appearance = &self.appearances[collection.appearance];
        let compatible = match appearance.sprite_card.as_ref().map(|card| card.kind) {
            None => collection.simulation.supports_timeline_tint(),
            Some(CardKind::Droplet) => collection.simulation.has_continuous_color_tint(),
            Some(CardKind::VerticalSplash) if vertical => {
                collection.simulation.has_continuous_color_tint()
            }
            _ => false,
        };
        compatible && !appearance.refractive && appearance.blend == crate::icons::Blend::Alpha
    }

    fn validate_control_points(&self, points: &[ControlPoint]) -> Result<(), String> {
        let mut peak = 0;
        let mut admitted = 0;
        for collection in &self.collections {
            let simulation = &collection.simulation;
            if simulation.is_ambient_bubble() && points.is_empty() {
                return Err(
                    "Ambient bubbles require named control point 1 for the waterline".into(),
                );
            }
            let used = simulation.named_points(points.len());
            admitted = admitted.max(used);
            peak += simulation.maximum_live_particles_for(used);
        }
        if admitted < points.len() {
            return Err(format!(
                "Particle graph supports {admitted} named control points"
            ));
        }
        if peak > simulation::MAX_PARTICLES {
            return Err("Particle hierarchy exceeds the per-source particle budget".into());
        }
        let uses_parents = self
            .collections
            .iter()
            .any(|collection| collection.simulation.supports_control_point_hierarchy());
        for point in points {
            if usize::from(point.parent) > points.len() {
                return Err(
                    "Particle graph requires each control point parent to be supplied".into(),
                );
            }
            if point.parent != 0 && !uses_parents {
                return Err(
                    "This particle graph requires zero control point parent indices".into(),
                );
            }
            point.validate()?;
        }
        Ok(())
    }

    pub(crate) fn appearances(&self) -> &[Appearance] {
        &self.appearances
    }
}

fn compile_collections(
    program: &Program,
    seed_offset: u64,
    parent: Option<usize>,
    start: TimelineStart,
    collections: &mut Vec<CollectionAsset>,
) -> Result<(), String> {
    let index = collections.len();
    if index == MAX_PREVIEW_COLLECTIONS {
        return Err(format!(
            "Particle preview permits up to {MAX_PREVIEW_COLLECTIONS} collections"
        ));
    }
    let simulation =
        Simulation::compile(program).map_err(|error| format!("{}: {error}", program.name))?;
    collections.push(CollectionAsset {
        simulation,
        appearance: 0,
        seed_offset,
        parent,
        start,
    });
    for (sibling, child) in program.children.iter().enumerate() {
        compile_collections(
            &child.program,
            seed_offset + (sibling as u64 + 1) * CHILD_SEED_OFFSET,
            Some(index),
            start.child(child.delay),
            collections,
        )?;
    }
    Ok(())
}

fn texture_bytes(appearance: &Appearance) -> Result<usize, String> {
    let texture = appearance
        .material
        .base
        .as_ref()
        .ok_or("Particle preview has no base texture")?;
    let decoded: usize = (0..texture.mip_count)
        .map(|mip| {
            let (width, height) = texture.mip_size(mip);
            width as usize * height as usize * 4
        })
        .sum();
    let atlas = appearance.sprite_card.as_ref().map_or(0, |card| {
        card.static_atlas
            .as_ref()
            .map_or(0, source_formats::vtf::ParticleStaticAtlas::retained_bytes)
            + card.animated_atlas.as_ref().map_or(
                0,
                source_formats::vtf::ParticleAnimatedAtlas::retained_bytes,
            )
    });
    Ok(texture.encoded_size() + decoded + atlas)
}

#[derive(Debug, Clone)]
pub struct ControlPoint {
    pub position: Vec3,
    pub up: Vec3,
    pub parent: u8,
    pub motion: Option<Motion>,
}

#[derive(Debug, Clone)]
pub enum Motion {
    Rotation(Rotation),
    Track(TrackMotion),
    Model(ModelMotion),
}

#[derive(Debug, Clone)]
pub struct Rotation {
    pivot: Vec3,
    axis: Vec3,
    degrees_per_second: f32,
    spin_up: Option<Arc<[AngularStep]>>,
}

#[derive(Debug)]
struct AngularStep {
    angle: f32,
    speed: f32,
}

#[derive(Debug, Clone)]
pub struct TrackMotion {
    pivot: Vec3,
    route: TrainRoute,
}

#[derive(Debug, Clone)]
enum TrainRoute {
    Straight { displacement: Vec3, duration: f32 },
    Corners(Arc<[TrainCorner]>),
}

#[derive(Debug)]
struct TrainCorner {
    displacement: Vec3,
    time: f32,
}

#[derive(Debug, Clone)]
pub struct ModelMotion {
    duration: f32,
    offsets: Arc<[Vec3]>,
    looping: bool,
    rotation: Option<ModelRotation>,
}

#[derive(Debug, Clone)]
struct ModelRotation {
    pivot: DVec3,
    samples: Arc<[DQuat]>,
}

impl Motion {
    pub fn validate(&self, position: Vec3) -> Result<(), String> {
        match self {
            Self::Rotation(rotation) => {
                let (position, pivot) = motion_frame(position, rotation.pivot)?;
                rotation.validate_orbit(position, position - pivot)
            }
            Self::Track(track) => track.validate_path(position),
            Self::Model(model) => model.validate_path(position),
        }
    }
}

fn motion_frame(position: Vec3, pivot: Vec3) -> Result<(DVec3, DVec3), String> {
    let position = position.as_dvec3();
    let pivot = pivot.as_dvec3();
    if [position, pivot]
        .iter()
        .any(|point| !point.is_finite() || point.abs().max_element() > SOURCE_COORDINATE_LIMIT)
    {
        return Err("Particle motion needs a position and pivot within Source coordinates".into());
    }
    if (position - pivot).abs().max_element() > SOURCE_COORDINATE_LIMIT {
        return Err("Particle parent-local offset exceeds Source coordinates".into());
    }
    Ok((position, pivot))
}

impl TrackMotion {
    pub fn straight(pivot: Vec3, displacement: Vec3, speed: f32) -> Result<Self, String> {
        let duration = displacement.length() / speed;
        if !duration.is_finite() || duration <= 0.0 {
            return Err("Tracktrain path needs a finite positive travel duration".into());
        }
        Ok(Self {
            pivot,
            route: TrainRoute::Straight {
                displacement,
                duration,
            },
        })
    }

    pub fn corners(pivot: Vec3, points: &[Vec3], speed: f32) -> Result<Self, String> {
        use map_core::linked_path::{MAX_POINTS, MIN_POINTS};
        if !(MIN_POINTS..=MAX_POINTS).contains(&points.len()) || points[0] != pivot {
            return Err("Corner train needs a bounded path starting at its pivot".into());
        }
        let mut time = 0.0;
        let mut corners = Vec::with_capacity(points.len() - 1);
        for pair in points.windows(2) {
            let [x, y, z] = (pair[1] - pair[0]).to_array();
            let duration = ((y * y + z * z) + x * x).sqrt() / speed;
            let arrival = time + duration;
            if !arrival.is_finite() || arrival <= time {
                return Err("Corner train needs finite positive travel time on each leg".into());
            }
            corners.push(TrainCorner {
                displacement: pair[1] - pivot,
                time: arrival,
            });
            time = arrival;
        }
        Ok(Self {
            pivot,
            route: TrainRoute::Corners(corners.into()),
        })
    }

    fn validate_path(&self, position: Vec3) -> Result<(), String> {
        let (position, pivot) = motion_frame(position, self.pivot)?;
        let fits = |displacement: Vec3| {
            let displacement = displacement.as_dvec3();
            [pivot + displacement, position + displacement]
                .into_iter()
                .all(|point| {
                    point.is_finite() && point.abs().max_element() <= SOURCE_COORDINATE_LIMIT
                })
        };
        let valid = match &self.route {
            TrainRoute::Straight { displacement, .. } => fits(*displacement),
            TrainRoute::Corners(corners) => corners.iter().all(|corner| fits(corner.displacement)),
        };
        if !valid {
            return Err("Particle parent track leaves Source map coordinates".into());
        }
        Ok(())
    }

    fn displacement_at(&self, seconds: f32) -> Vec3 {
        match &self.route {
            TrainRoute::Straight {
                displacement,
                duration,
            } => *displacement * ((seconds - 0.1) / duration).clamp(0.0, 1.0),
            TrainRoute::Corners(corners) => {
                let time = (seconds - 0.2).max(0.0);
                let index = corners.partition_point(|corner| corner.time < time);
                let (from, start) = index.checked_sub(1).map_or((Vec3::ZERO, 0.0), |prior| {
                    (corners[prior].displacement, corners[prior].time)
                });
                let Some(destination) = corners.get(index) else {
                    return from;
                };
                from.lerp(
                    destination.displacement,
                    (time - start) / (destination.time - start),
                )
            }
        }
    }
}

impl ModelMotion {
    pub fn new(duration: f32, offsets: Vec<Vec3>, looping: bool) -> Result<Self, String> {
        if !duration.is_finite() || duration <= 0.0 {
            return Err(
                "Particle model motion requires a finite positive playback duration".into(),
            );
        }
        if !(2..=MAX_RIGID_ANIMATION_FRAMES).contains(&offsets.len()) {
            return Err(format!(
                "Particle model motion requires 2–{MAX_RIGID_ANIMATION_FRAMES} frames"
            ));
        }
        if offsets[0] != Vec3::ZERO {
            return Err("Particle model motion must start with zero displacement".into());
        }
        if looping && offsets[offsets.len() - 1] != Vec3::ZERO {
            return Err("Particle model loops need matching first and last poses".into());
        }
        if offsets.iter().any(|offset| {
            !offset.is_finite()
                || offset.as_dvec3().abs().max_element() > 2.0 * SOURCE_COORDINATE_LIMIT
        }) {
            return Err(
                "Particle model motion requires finite offsets within Source coordinates".into(),
            );
        }
        Ok(Self {
            duration,
            offsets: offsets.into(),
            looping,
            rotation: None,
        })
    }

    pub fn with_rotation(mut self, pivot: DVec3, samples: Vec<DQuat>) -> Result<Self, String> {
        if self.looping
            || !pivot.is_finite()
            || pivot.abs().max_element() > SOURCE_COORDINATE_LIMIT
            || samples.len() != self.offsets.len()
            || samples[0] != DQuat::IDENTITY
            || samples
                .iter()
                .any(|sample| !sample.is_finite() || !sample.is_normalized())
            || samples
                .windows(2)
                .any(|pair| pair[0].dot(pair[1]).abs() < 0.001)
        {
            return Err("Particle model rotation needs a bounded first-playback pose track".into());
        }
        self.rotation = Some(ModelRotation {
            pivot,
            samples: samples.into(),
        });
        Ok(self)
    }

    pub fn has_rotation(&self) -> bool {
        self.rotation.is_some()
    }

    pub fn displacement_and_rotation(&self, seconds: f32) -> Result<(Vec3, DQuat), String> {
        self.validate_time(seconds)?;
        Ok(self.sample_at(seconds))
    }

    pub fn displacement_and_rotation_in_clip(&self, seconds: f32) -> Result<(Vec3, DQuat), String> {
        self.validate_first_playback(seconds)?;
        Ok(self.sample_at(seconds))
    }

    fn validate_time(&self, seconds: f32) -> Result<(), String> {
        if self.looping {
            checked_time(f64::from(seconds))?;
            return Ok(());
        }
        self.validate_first_playback(seconds)
    }

    fn validate_first_playback(&self, seconds: f32) -> Result<(), String> {
        if !(0.0..=self.duration).contains(&seconds) {
            return Err(format!(
                "Particle model motion requires time within its first playback (0–{} seconds)",
                self.duration
            ));
        }
        Ok(())
    }

    fn validate_path(&self, position: Vec3) -> Result<(), String> {
        let position = position.as_dvec3();
        let (center, radius) = self.rotation.as_ref().map_or((position, 0.0), |rotation| {
            (rotation.pivot, position.distance(rotation.pivot))
        });
        if !position.is_finite()
            || self.offsets.iter().any(|offset| {
                (center + offset.as_dvec3()).abs().max_element() + radius > SOURCE_COORDINATE_LIMIT
            })
        {
            return Err("Particle model motion leaves Source map coordinates".into());
        }
        Ok(())
    }

    fn sample_at(&self, seconds: f32) -> (Vec3, DQuat) {
        const STUDIO_INTERPOLATION_THRESHOLD: f32 = 0.001;
        let last = self.offsets.len() - 1;
        let seconds = if self.looping {
            seconds.rem_euclid(self.duration)
        } else {
            seconds
        };
        let frame = (seconds / self.duration) * last as f32;
        let index = (frame as usize).min(last);
        let rotation = self
            .rotation
            .as_ref()
            .map_or(DQuat::IDENTITY, |rotation| rotation.samples[index]);
        let fraction = frame.fract();
        if index == last || fraction <= STUDIO_INTERPOLATION_THRESHOLD {
            return (self.offsets[index], rotation);
        }
        let offset = self.offsets[index].lerp(self.offsets[index + 1], fraction);
        let rotation = self.rotation.as_ref().map_or(rotation, |track| {
            let mut next = track.samples[index + 1];
            if rotation.dot(next) < 0.0 {
                next = -next;
            }
            let fraction = f64::from(fraction);
            (rotation * (1.0 - fraction) + next * fraction).normalize()
        });
        (offset, rotation)
    }
}

impl Rotation {
    const START_DELAY: f32 = 0.2;
    const SPIN_UP_INTERVAL: f32 = 0.1;

    pub fn new(
        pivot: Vec3,
        axis: Vec3,
        degrees_per_second: f32,
        friction_percent: Option<f64>,
    ) -> Result<Self, String> {
        let speed = degrees_per_second.abs();
        if !axis.is_normalized() || !speed.is_finite() || speed == 0.0 || speed > 360.0 {
            return Err("Particle rotation needs a unit axis and a speed of up to 360°/s".into());
        }
        let spin_up = friction_percent
            .map(|percent| Self::spin_up_steps(speed, percent))
            .transpose()?;
        Ok(Self {
            pivot,
            axis,
            degrees_per_second,
            spin_up,
        })
    }

    fn spin_up_steps(target: f32, percent: f64) -> Result<Arc<[AngularStep]>, String> {
        let friction = (percent * 0.01) as f32;
        if !friction.is_finite() || !percent.is_finite() || percent < 0.0 {
            return Err("Rotating parent Friction must be finite and nonnegative".into());
        }
        let friction = if friction == 0.0 { 1.0 } else { friction };
        let increment = (f64::from(target) * f64::from(friction)) * 0.2;
        if increment as f32 == 0.0 {
            return Err("Rotating parent Friction cannot advance its startup speed".into());
        }
        let mut angle = 0.0;
        let mut speed = 0.0;
        let mut steps = Vec::new();
        let max_steps = (simulation::MAX_SECONDS / Self::SPIN_UP_INTERVAL) as usize + 1;
        for _ in 0..max_steps {
            speed = (f64::from(speed) + increment).min(f64::from(target)) as f32;
            steps.push(AngularStep { angle, speed });
            if speed == target {
                break;
            }
            angle += speed * Self::SPIN_UP_INTERVAL;
        }
        Ok(steps.into())
    }

    fn validate_orbit(&self, position: DVec3, offset: DVec3) -> Result<(), String> {
        let axis = self.axis.as_dvec3().normalize();
        let radial_offset = offset.reject_from_normalized(axis);
        let center = position - radial_offset;
        let radius = radial_offset.length();
        let extent = axis.map(|component| radius * (1.0 - component * component).max(0.0).sqrt());
        if (center.abs() + extent).max_element() > SOURCE_COORDINATE_LIMIT {
            return Err("Particle parent rotation leaves Source map coordinates".into());
        }
        Ok(())
    }

    fn orientation(&self, seconds: f32) -> Quat {
        let elapsed = (seconds - Self::START_DELAY).max(0.0);
        let degrees = match &self.spin_up {
            Some(steps) => {
                let time = (elapsed - Self::SPIN_UP_INTERVAL).max(0.0);
                let index = ((time / Self::SPIN_UP_INTERVAL) as usize).min(steps.len() - 1);
                let step = &steps[index];
                let remainder = (time - index as f32 * Self::SPIN_UP_INTERVAL).max(0.0);
                (step.angle + step.speed * remainder) * self.degrees_per_second.signum()
            }
            None => elapsed * self.degrees_per_second,
        };
        Quat::from_axis_angle(self.axis, degrees.to_radians())
    }
}

#[derive(Clone, Copy)]
struct Pose {
    position: Vec3,
    up: Vec3,
}

impl ControlPoint {
    fn validate(&self) -> Result<(), String> {
        if !self.position.is_finite() || !self.up.is_normalized() {
            return Err("Particle control point requires a finite position and unit up".into());
        }
        if let Some(motion) = &self.motion {
            motion.validate(self.position)?;
        }
        Ok(())
    }

    fn at(&self, seconds: f32) -> Pose {
        let mut pose = Pose {
            position: self.position,
            up: self.up,
        };
        match &self.motion {
            Some(Motion::Rotation(rotation)) => {
                let orientation = rotation.orientation(seconds);
                if orientation != Quat::IDENTITY {
                    pose.position = rotation.pivot + orientation * (self.position - rotation.pivot);
                    pose.up = orientation * self.up;
                }
            }
            Some(Motion::Track(track)) => pose.position += track.displacement_at(seconds),
            Some(Motion::Model(model)) => {
                let (offset, orientation) = model.sample_at(seconds);
                if let Some(rotation) = &model.rotation
                    && orientation != DQuat::IDENTITY
                {
                    pose.position = (rotation.pivot
                        + offset.as_dvec3()
                        + orientation * (self.position.as_dvec3() - rotation.pivot))
                        .as_vec3();
                    pose.up = (orientation * self.up.as_dvec3()).as_vec3();
                } else {
                    pose.position += offset;
                }
            }
            None => {}
        }
        pose
    }

    fn at_birth(
        &self,
        born: f32,
        [local_start, local_end]: [f32; 2],
        [scene_start, scene_end]: [f32; 2],
    ) -> Pose {
        let mut pose = self.at(scene_end);
        if self.motion.is_some() && local_end > local_start {
            let fraction = ((born - local_start) / (local_end - local_start)).clamp(0.0, 1.0);
            pose.position = self.at(scene_start).position.lerp(pose.position, fraction);
        }
        pose
    }
}

#[derive(Clone, Copy)]
struct SourcePoses<'a> {
    source: &'a ControlPoint,
    named: &'a [ControlPoint],
    tint: TintRgb,
}

#[derive(Debug, Clone)]
pub enum Tint {
    Standalone,
    Compiled([u8; 3]),
    Timeline(Arc<TimelineTint>),
}

impl Tint {
    pub fn moving_compiled(
        lighting: &Arc<PointLighting>,
        channel: LightingKind,
        gains: [f32; 64],
    ) -> Self {
        Self::Timeline(Arc::new(TimelineTint {
            lighting: Arc::downgrade(lighting),
            channel,
            styles: TintStyles::Frozen(Box::new(gains)),
        }))
    }

    pub fn authored_compiled(
        lighting: &Arc<PointLighting>,
        styles: &Arc<AuthoredLightStyles>,
        channel: LightingKind,
    ) -> Self {
        Self::Timeline(Arc::new(TimelineTint {
            lighting: Arc::downgrade(lighting),
            channel,
            styles: TintStyles::Authored(Arc::downgrade(styles)),
        }))
    }
}

#[derive(Debug)]
pub struct TimelineTint {
    lighting: Weak<PointLighting>,
    channel: LightingKind,
    styles: TintStyles,
}

#[derive(Debug)]
enum TintStyles {
    Frozen(Box<[f32; 64]>),
    Authored(Weak<AuthoredLightStyles>),
}

impl TimelineTint {
    fn validate_source(&self, asset: &Asset, source: &ControlPoint) -> Result<(), String> {
        let authored = matches!(&self.styles, TintStyles::Authored(_));
        let authored_tree = authored
            && match &source.motion {
                None => true,
                Some(Motion::Track(track)) => matches!(track.route, TrainRoute::Straight { .. }),
                Some(_) => false,
            };
        if (authored || source.motion.is_some()) && asset.supports_timeline_tint(authored_tree) {
            return Ok(());
        }
        Err(if authored {
            "Authored compiled particle lighting requires a fixed or straight-track water splash tree or a supported standalone splashwake or water droplet effect"
        } else {
            "Moving compiled particle lighting requires a supported standalone splashwake or water droplet effect"
        }
        .into())
    }

    fn sample(
        &self,
        position: Vec3,
        scene_time: f32,
        remaining: &mut usize,
    ) -> Result<TintRgb, SampleError> {
        let lighting = self.lighting.upgrade().ok_or_else(|| {
            SampleError::Lighting("Compiled particle lighting preparation was retired".into())
        })?;
        let point = position.to_array();
        let sample = match &self.styles {
            TintStyles::Frozen(gains) => lighting.sample(self.channel, point, gains, remaining),
            TintStyles::Authored(styles) => {
                let styles = styles.upgrade().ok_or_else(|| {
                    SampleError::Lighting("Authored light style preparation was retired".into())
                })?;
                styles.values_at(scene_time).and_then(|values| {
                    lighting.sample_authored(self.channel, point, &values, remaining)
                })
            }
        };
        sample
            .map(TintRgb)
            .map_err(|error| SampleError::Lighting(format!("Compiled particle lighting: {error}")))
    }
}

#[derive(Clone, Copy)]
struct TintRgb([u8; 3]);

#[derive(Clone, Copy)]
struct TintEvent {
    frame: u32,
    rgb: TintRgb,
}

struct TintInput<'a> {
    lighting: &'a TimelineTint,
    inherited: &'a [TintEvent],
    publish: bool,
}

impl TintRgb {
    const WHITE: Self = Self([255; 3]);

    fn rgb(self) -> [f32; 3] {
        self.0.map(|channel| f32::from(channel) * (1.0 / 255.0))
    }
}

pub(crate) enum SampleError {
    Lighting(String),
    Render(String),
}

impl From<String> for SampleError {
    fn from(error: String) -> Self {
        Self::Render(error)
    }
}

#[derive(Debug, Clone)]
pub struct Emitter {
    pub(crate) asset: Arc<Asset>,
    pub(crate) seed: u32,
    source: ControlPoint,
    named: Vec<ControlPoint>,
    tint: Tint,
}

pub(crate) struct CollectionQuads<'a> {
    pub(crate) appearance: &'a Appearance,
    pub(crate) material_index: usize,
    pub(crate) quads: Vec<Quad>,
}

impl Emitter {
    pub fn new(
        asset: Arc<Asset>,
        seed: u32,
        source: ControlPoint,
        named: Vec<ControlPoint>,
        tint: Tint,
    ) -> Result<Self, String> {
        if seed == 0 {
            return Err("Particle preview requires a nonzero seed".into());
        }
        if named.len() > MAX_NAMED_CONTROL_POINTS {
            return Err(format!(
                "Particle preview supports up to {MAX_NAMED_CONTROL_POINTS} named control points"
            ));
        }
        if source.parent != 0 {
            return Err("Particle source control point requires parent index zero".into());
        }
        if asset.requires_fixed_launch_basis() && (source.up != Vec3::Z || source.motion.is_some())
        {
            return Err("Particle impact droplets require a static source with zero angles".into());
        }
        if let Tint::Timeline(tint) = &tint {
            tint.validate_source(&asset, &source)?;
        }
        source.validate()?;
        asset.validate_control_points(&named)?;
        Ok(Self {
            asset,
            seed,
            source,
            named,
            tint,
        })
    }

    pub(crate) fn sort_origin(&self, seconds: f32) -> Vec3 {
        self.named
            .last()
            .unwrap_or(&self.source)
            .at(seconds)
            .position
    }

    pub fn validate_time(&self, seconds: f32) -> Result<(), String> {
        checked_time(f64::from(seconds))?;
        for point in std::iter::once(&self.source).chain(&self.named) {
            if let Some(Motion::Model(model)) = &point.motion {
                model.validate_time(seconds)?;
            }
        }
        Ok(())
    }

    pub(crate) fn sample(
        &self,
        camera: &crate::Camera,
        seconds: f32,
        remaining: &mut usize,
    ) -> Result<Vec<CollectionQuads<'_>>, SampleError> {
        self.validate_time(seconds)?;
        let mut count = 0;
        let mut sampled: Vec<(Collection, usize)> =
            Vec::with_capacity(self.asset.collections.len());
        let (tint, timeline_tint) = match &self.tint {
            Tint::Standalone => (TintRgb::WHITE, None),
            Tint::Compiled(rgb) => (TintRgb(*rgb), None),
            Tint::Timeline(tint) => (TintRgb::WHITE, Some(tint.as_ref())),
        };
        for (index, collection) in self.asset.collections.iter().enumerate() {
            let simulation = &collection.simulation;
            let seed = (u64::from(self.seed) - 1 + collection.seed_offset) % u64::from(u32::MAX);
            let tint_input = timeline_tint
                .filter(|_| simulation.uses_lighting_tint())
                .map(|lighting| TintInput {
                    lighting,
                    inherited: collection
                        .parent
                        .map_or(&[][..], |parent| sampled[parent].0.tint_events.as_slice()),
                    publish: self.asset.collections[index + 1..]
                        .iter()
                        .any(|child| child.parent == Some(index)),
                });
            let result = Collection::sample(
                simulation,
                collection.start,
                seconds,
                seed as u32 + 1,
                SourcePoses {
                    source: &self.source,
                    named: &self.named[..simulation.named_points(self.named.len())],
                    tint,
                },
                tint_input,
                remaining,
            )?;
            count += result.samples.len();
            sampled.push((result, collection.appearance));
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        if count > simulation::MAX_PARTICLES {
            return Err(SampleError::Render(
                "Particle preview exceeds its per-source particle budget".into(),
            ));
        }
        for (index, collection) in self.asset.collections.iter().enumerate().rev() {
            if let Some(parent) = collection.parent {
                let (mins, maxs) = (sampled[index].0.mins, sampled[index].0.maxs);
                sampled[parent].0.mins = sampled[parent].0.mins.min(mins);
                sampled[parent].0.maxs = sampled[parent].0.maxs.max(maxs);
            }
        }
        let eye = camera.position;
        let root = &sampled[0].0;
        let nearest = eye.clamp(root.mins, root.maxs);
        if eye.distance_squared(nearest)
            > self.asset.collections[0]
                .simulation
                .max_draw_distance_squared()
        {
            return Ok(Vec::new());
        }
        sampled
            .into_iter()
            .filter(|(collection, _)| !collection.samples.is_empty())
            .map(|(collection, material_index)| {
                let appearance = &self.asset.appearances[material_index];
                let inside = eye == eye.clamp(collection.mins, collection.maxs);
                Ok(CollectionQuads {
                    appearance,
                    material_index,
                    quads: self.collection_quads(collection, appearance, camera, inside)?,
                })
            })
            .collect()
    }

    fn collection_quads(
        &self,
        collection: Collection,
        appearance: &Appearance,
        camera: &crate::Camera,
        inside_bounds: bool,
    ) -> Result<Vec<Quad>, String> {
        let eye = camera.position;
        let forward = camera.forward();
        let origin = self.source.position;
        let card = appearance.sprite_card.as_ref();
        let mut quads = Vec::with_capacity(collection.samples.len());
        for particle in collection.samples {
            let center = origin + Vec3::from_array(particle.offset);
            let alpha = (particle.alpha * 255.0).round_ties_even();
            if alpha <= 0.0
                || particle.radius == 0.0
                || inside_bounds && (center - eye).dot(forward) < 0.0
            {
                continue;
            }
            let opacity = alpha / 255.0;
            let (corners, opacity, card_tint, frames) = if let Some(card) = card {
                let distance = eye.distance(center);
                let [fade_start, fade_end, size_limit] = card.kind.size_limits();
                let tint = sprite_card_tint(distance, particle.radius, fade_start, fade_end);
                let opacity = opacity * tint;
                if opacity < 1.0 / 255.0 {
                    continue;
                }
                let radius = particle.radius.min(size_limit * distance);
                let (right, up) = if card.kind == CardKind::VerticalSplash {
                    let Some(right) = Vec3::Z.cross(center - eye).try_normalize() else {
                        continue;
                    };
                    let (sine, cosine) = particle.yaw.sin_cos();
                    (
                        Vec3::new(
                            -right.x * cosine - right.y * sine,
                            right.x * sine - right.y * cosine,
                            0.0,
                        ),
                        Vec3::Z,
                    )
                } else if particle.yaw != 0.0 {
                    let (sine, cosine) = particle.yaw.sin_cos();
                    (camera.right() * cosine + forward * sine, camera.up())
                } else {
                    (camera.right(), camera.up())
                };
                (
                    sprite_card_corners(center, radius, particle.rotation, right, up)?,
                    opacity,
                    tint,
                    Some(sprite_card_frames(
                        card,
                        collection.animation_rate,
                        collection.second_animation_rate,
                        &particle,
                    )?),
                )
            } else if collection.billboard {
                (
                    sprite_card_corners(
                        center,
                        particle.radius,
                        particle.rotation,
                        camera.right(),
                        -camera.up(),
                    )?,
                    opacity,
                    1.0,
                    None,
                )
            } else {
                (
                    appearance::quad(center.to_array(), particle.radius, particle.rotation)?,
                    opacity,
                    1.0,
                    None,
                )
            };
            quads.push(Quad {
                center: center.to_array(),
                corners,
                radius: particle.radius,
                opacity,
                color: particle.color,
                frames,
                card_tint,
            });
        }
        if appearance.blend != crate::icons::Blend::Additive {
            let distance = |quad: &Quad| eye.distance_squared(quad.center.into());
            quads.sort_by(|a, b| distance(b).total_cmp(&distance(a)));
        }
        Ok(quads)
    }
}

struct Collection {
    samples: Vec<Sample>,
    tint_events: Vec<TintEvent>,
    mins: Vec3,
    maxs: Vec3,
    animation_rate: Option<simulation::SpriteRate>,
    second_animation_rate: Option<simulation::SpriteRate>,
    billboard: bool,
}

impl Collection {
    fn sample(
        simulation: &Simulation,
        start: TimelineStart,
        seconds: f32,
        seed: u32,
        poses: SourcePoses<'_>,
        tint_input: Option<TintInput<'_>>,
        remaining: &mut usize,
    ) -> Result<Self, SampleError> {
        let origin = poses.source.position;
        let (samples, active_steps, tint_events) =
            simulation.sample(start, seconds, seed, poses, tint_input, remaining)?;
        let animation_rate = simulation.sprite_card_animation_rate();
        let (mut mins, mut maxs) = samples
            .iter()
            .map(|particle| origin + Vec3::from_array(particle.offset))
            .fold((Vec3::MAX, Vec3::MIN), |(mins, maxs), center| {
                (mins.min(center), maxs.max(center))
            });
        if !samples.is_empty() {
            let (min_padding, max_padding) = simulation.bounds_padding();
            mins += Vec3::from_array(min_padding);
            maxs += Vec3::from_array(max_padding);
        }
        let billboard = simulation.is_ambient_bubble();
        if billboard && active_steps >= 2
            || (animation_rate.is_some() || simulation.is_static_sprite_card())
                && start.control_point_bounds(seconds, active_steps)
        {
            for point in std::iter::once(poses.source).chain(poses.named) {
                let center = point.at(seconds).position;
                mins = mins.min(center);
                maxs = maxs.max(center);
            }
        }
        Ok(Self {
            samples,
            tint_events,
            mins,
            maxs,
            animation_rate,
            second_animation_rate: simulation.second_sprite_card_animation_rate(),
            billboard,
        })
    }
}

fn sprite_card_frames(
    card: &appearance::SpriteCard,
    rate: Option<simulation::SpriteRate>,
    second_rate: Option<simulation::SpriteRate>,
    particle: &Sample,
) -> Result<SpriteFrames, String> {
    let primary = primary_sprite_card_frames(card, rate, particle)?;
    let secondary = match (card.dual_sequence_zoom(), second_rate) {
        (Some(zoom), Some(rate)) => {
            let sheet = card
                .animated_atlas
                .as_ref()
                .and_then(|atlas| atlas.sequence(0))
                .ok_or("Dual SpriteCard requires a default second sequence")?;
            let mut pair = sprite_card_frame_pair(sheet, rate, particle.age)?;
            let final_scale = 1.0 / zoom;
            let middle_scale = 0.5 * (1.0 + final_scale);
            let old_scale = middle_scale + (final_scale - middle_scale) * pair.blend;
            let new_scale = 1.0 + (middle_scale - 1.0) * pair.blend;
            pair.first = zoomed_sprite_rect(pair.first, old_scale);
            pair.second = zoomed_sprite_rect(pair.second, new_scale);
            Some(pair)
        }
        (None, None) => None,
        _ => return Err("Dual SpriteCard requires independent animation rates".into()),
    };
    Ok(SpriteFrames { primary, secondary })
}

fn primary_sprite_card_frames(
    card: &appearance::SpriteCard,
    rate: Option<simulation::SpriteRate>,
    particle: &Sample,
) -> Result<SheetFramePair, String> {
    if let Some(atlas) = &card.static_atlas {
        return atlas.frame_pair(particle.sequence).ok_or_else(|| {
            format!(
                "SpriteCard sheet has no particle sequence {}",
                particle.sequence
            )
        });
    }
    let sheet = if let Some(atlas) = &card.animated_atlas {
        Some(atlas.sequence(particle.sequence).ok_or_else(|| {
            format!(
                "SpriteCard sheet has no particle sequence {}",
                particle.sequence
            )
        })?)
    } else {
        card.sheet.as_ref()
    };
    match (sheet, rate) {
        (Some(sheet), Some(rate)) => {
            let mut frames = sprite_card_frame_pair(sheet, rate, particle.age)?;
            if card.kind == CardKind::VerticalSplash {
                frames.second = frames.first;
                frames.blend = 0.0;
            }
            Ok(frames)
        }
        (None, None) => {
            const WHOLE_TEXTURE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
            Ok(SheetFramePair {
                first: WHOLE_TEXTURE,
                second: WHOLE_TEXTURE,
                blend: 1.0,
            })
        }
        _ => Err("SpriteCard sheet and animation must use the same profile".into()),
    }
}

fn sprite_card_frame_pair(
    sheet: &source_formats::vtf::ParticleSheet,
    rate: simulation::SpriteRate,
    age: f32,
) -> Result<SheetFramePair, String> {
    let sample_count = f32::from(PARTICLE_SHEET_SAMPLE_COUNT);
    let age_scale = match rate {
        simulation::SpriteRate::CyclesPerSecond(rate) => rate * sample_count,
        simulation::SpriteRate::FramesPerSecond(rate) => {
            rate * sample_count / f32::from(sheet.frame_count())
        }
    };
    let index = age * age_scale;
    if !index.is_finite() || index < 0.0 {
        return Err("SpriteCard frame sampling requires a finite nonnegative age".into());
    }
    Ok(sheet.frame_pair_at(index as u32))
}

fn zoomed_sprite_rect([left, top, right, bottom]: [f32; 4], scale: f32) -> [f32; 4] {
    let inner = 0.5 + 0.5 * scale;
    let outer = 0.5 - 0.5 * scale;
    [
        right + (left - right) * inner,
        bottom + (top - bottom) * inner,
        right + (left - right) * outer,
        bottom + (top - bottom) * outer,
    ]
}

fn sprite_card_tint(distance: f32, radius: f32, start: f32, end: f32) -> f32 {
    let fade_start = start * distance;
    let fade_end = end * distance;
    let near = if radius > fade_end {
        0.0
    } else if radius > fade_start {
        (fade_end - radius) / (fade_end - fade_start)
    } else {
        1.0
    };
    let far = 1.0 - ((distance - 99_600.0) * (1.0 / 400.0)).clamp(0.0, 1.0);
    near * far
}

fn sprite_card_corners(
    center: Vec3,
    radius: f32,
    rotation: f32,
    right: Vec3,
    up: Vec3,
) -> Result<[[f32; 3]; 4], String> {
    let (sine, cosine) = rotation.sin_cos();
    let right = right * radius;
    let up = up * radius;
    let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(|[u, v]| {
        (center + right * (cosine * u + sine * v) + up * (sine * u - cosine * v)).to_array()
    });
    if !corners
        .iter()
        .flatten()
        .all(|coordinate| coordinate.is_finite())
    {
        return Err("SpriteCard corners must be finite".into());
    }
    Ok(corners)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SpriteFrames {
    pub(crate) primary: SheetFramePair,
    pub(crate) secondary: Option<SheetFramePair>,
}

#[derive(Debug)]
pub(crate) struct Quad {
    pub(crate) center: [f32; 3],
    pub(crate) corners: [[f32; 3]; 4],
    pub(crate) radius: f32,
    pub(crate) opacity: f32,
    pub(crate) color: [u8; 3],
    pub(crate) frames: Option<SpriteFrames>,
    pub(crate) card_tint: f32,
}
