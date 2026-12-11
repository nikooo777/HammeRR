use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use glam::Vec3;
use source_formats::gamefs::GameFs;
use source_formats::particle::{MAX_PREVIEW_COLLECTIONS, Program};
use source_formats::vtf::{PARTICLE_SHEET_SAMPLE_COUNT, SheetFramePair};

mod appearance;
mod simulation;
pub(crate) use appearance::Appearance;
use appearance::{CardKind, CardTexture};
use simulation::{Sample, Simulation};

pub const MAX_TIME: f64 = simulation::MAX_SECONDS as f64;
pub const MAX_ENTITIES: usize = 16;
pub(crate) const MAX_QUADS: usize = MAX_ENTITIES * simulation::MAX_PARTICLES;
const SPRITE_CARD_SIZE_FADE: f32 = 10.0;
const SPRITE_CARD_SIZE_LIMIT: f32 = 20.0;
const CHILD_SEED_OFFSET: u64 = 129;
pub(crate) const REFRACT_AMOUNT: f32 = -0.2;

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
}

struct AppearanceRequest<'a> {
    material: &'a str,
    card: Option<CardKind>,
    sequences: Vec<u8>,
}

impl Asset {
    pub fn load(fs: &GameFs, program: &Program) -> Result<Arc<Self>, String> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let mut collections = Vec::new();
        compile_collections(program, 0, None, &mut collections)?;
        let peak: usize = collections
            .iter()
            .map(|collection| collection.simulation.maximum_live_particles())
            .sum();
        if peak > simulation::MAX_PARTICLES {
            return Err("Particle hierarchy exceeds the per-source particle budget".into());
        }

        let mut requests: Vec<AppearanceRequest<'_>> = Vec::new();
        let mut assignments = Vec::with_capacity(collections.len());
        for collection in &collections {
            let simulation = &collection.simulation;
            let material = simulation.material();
            let sequence = simulation
                .sprite_card_animation()
                .map(|(sequence, _)| sequence);
            let card = if simulation.is_vertical_sprite_card() {
                Some(CardKind::VerticalSplash)
            } else if simulation.is_droplet_sprite_card() {
                Some(CardKind::Droplet)
            } else if simulation.is_static_sprite_card() {
                Some(CardKind::Ember)
            } else {
                sequence.map(|sequence| match sequence {
                    0 => CardKind::MediumFire,
                    _ => CardKind::SmallFire,
                })
            };
            let index = match requests
                .iter()
                .position(|request| request.material == material && request.card == card)
            {
                Some(index) => index,
                None => {
                    let index = requests.len();
                    requests.push(AppearanceRequest {
                        material,
                        card,
                        sequences: Vec::new(),
                    });
                    index
                }
            };
            if let Some(sequence) = sequence
                && !requests[index].sequences.contains(&sequence)
            {
                requests[index].sequences.push(sequence);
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
                Appearance::load(fs, request.material, card)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if assignments[1..]
            .iter()
            .any(|&index| appearances[index].refractive)
        {
            return Err("Particle refraction requires the root collection".into());
        }
        for (collection, appearance) in collections.iter_mut().zip(assignments) {
            collection.appearance = appearance;
        }
        let mut bytes = size_of::<Self>()
            + collections.capacity() * size_of::<CollectionAsset>()
            + appearances.capacity() * size_of::<Appearance>();
        bytes += collections
            .iter()
            .map(|collection| collection.simulation.material().len())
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

    pub fn supports_control_point_one(&self) -> bool {
        self.collections
            .iter()
            .any(|collection| collection.simulation.supports_control_point_one())
    }

    pub(crate) fn appearances(&self) -> &[Appearance] {
        &self.appearances
    }
}

fn compile_collections(
    program: &Program,
    seed_offset: u64,
    parent: Option<usize>,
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
    });
    for (sibling, child) in program.children.iter().enumerate() {
        compile_collections(
            child,
            seed_offset + (sibling as u64 + 1) * CHILD_SEED_OFFSET,
            Some(index),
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
    Ok(texture.encoded_size() + decoded)
}

#[derive(Debug, Clone, Copy)]
pub struct ControlPoint {
    pub position: Vec3,
    pub up: Vec3,
}

#[derive(Debug, Clone)]
pub struct Emitter {
    pub asset: Arc<Asset>,
    pub origin: [f32; 3],
    pub seed: u32,
    pub launch_up: Vec3,
    pub control_point_one: Option<ControlPoint>,
}

pub(crate) struct CollectionQuads<'a> {
    pub(crate) appearance: &'a Appearance,
    pub(crate) material_index: usize,
    pub(crate) quads: Vec<Quad>,
}

impl Emitter {
    pub(crate) fn sample(
        &self,
        camera: &crate::Camera,
        seconds: f32,
    ) -> Result<Vec<CollectionQuads<'_>>, String> {
        if self.seed == 0 {
            return Err("Particle preview requires a nonzero seed".into());
        }
        let origin = Vec3::from_array(self.origin);
        let control_point_one = self.control_point_one.map(|point| ControlPoint {
            position: point.position - origin,
            ..point
        });
        let mut count = 0;
        let mut sampled = Vec::with_capacity(self.asset.collections.len());
        for collection in &self.asset.collections {
            let simulation = &collection.simulation;
            let seed = (u64::from(self.seed) - 1 + collection.seed_offset) % u64::from(u32::MAX);
            let control_point = if simulation.supports_control_point_one() {
                control_point_one
            } else {
                None
            };
            let result = Collection::sample(
                simulation,
                origin,
                seconds,
                seed as u32 + 1,
                self.launch_up,
                control_point,
            )?;
            count += result.samples.len();
            sampled.push((result, collection.appearance));
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        if count > simulation::MAX_PARTICLES {
            return Err("Particle preview exceeds its per-source particle budget".into());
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
        let origin = Vec3::from_array(self.origin);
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
                let (fade_start, fade_end, size_limit) = match card.kind {
                    CardKind::VerticalSplash => (0.675, 0.75, 0.85),
                    _ => (
                        SPRITE_CARD_SIZE_FADE,
                        SPRITE_CARD_SIZE_LIMIT,
                        SPRITE_CARD_SIZE_LIMIT,
                    ),
                };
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
                        particle.age,
                    )?),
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
    mins: Vec3,
    maxs: Vec3,
    animation_rate: Option<f32>,
}

impl Collection {
    fn sample(
        simulation: &Simulation,
        origin: Vec3,
        seconds: f32,
        seed: u32,
        launch_up: Vec3,
        control_point_one: Option<ControlPoint>,
    ) -> Result<Self, String> {
        let samples = simulation.sample(seconds, seed, launch_up, control_point_one, origin)?;
        let animation_rate = simulation.sprite_card_animation().map(|(_, rate)| rate);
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
        if (animation_rate.is_some() || simulation.is_static_sprite_card())
            && seconds > 2.0 * simulation::STEP
        {
            mins = mins.min(origin);
            maxs = maxs.max(origin);
            if let Some(point) = control_point_one {
                let center = origin + point.position;
                mins = mins.min(center);
                maxs = maxs.max(center);
            }
        }
        Ok(Self {
            samples,
            mins,
            maxs,
            animation_rate,
        })
    }
}

fn sprite_card_frames(
    card: &appearance::SpriteCard,
    rate: Option<f32>,
    particle_age: f32,
) -> Result<SheetFramePair, String> {
    match (&card.sheet, rate) {
        (Some(sheet), Some(rate)) => {
            let sample_count = f32::from(PARTICLE_SHEET_SAMPLE_COUNT);
            let mut age_scale = rate * sample_count;
            if card.kind == CardKind::VerticalSplash {
                age_scale /= f32::from(sheet.frame_count());
            }
            let age = particle_age * age_scale;
            if !age.is_finite() || age < 0.0 {
                return Err("SpriteCard frame sampling requires a finite nonnegative age".into());
            }
            let index = (age as u32).min(u32::from(PARTICLE_SHEET_SAMPLE_COUNT - 1));
            let mut frames = sheet.frame_pair(index as u16);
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

#[derive(Debug)]
pub(crate) struct Quad {
    pub(crate) center: [f32; 3],
    pub(crate) corners: [[f32; 3]; 4],
    pub(crate) radius: f32,
    pub(crate) opacity: f32,
    pub(crate) color: [u8; 3],
    pub(crate) frames: Option<SheetFramePair>,
    pub(crate) card_tint: f32,
}
