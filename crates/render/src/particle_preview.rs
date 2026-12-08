use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use glam::Vec3;
use source_formats::gamefs::GameFs;
use source_formats::vtf::{PARTICLE_SHEET_SAMPLE_COUNT, SheetFramePair};

mod appearance;
mod simulation;
pub(crate) use appearance::Appearance;
use appearance::CardTexture;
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
    simulation: Simulation,
    child: Option<Child>,
    appearance: Appearance,
    bytes: usize,
    pub(crate) id: u64,
}

#[derive(Debug)]
struct Child {
    simulation: Simulation,
    appearance: Option<Appearance>,
}

impl Asset {
    pub fn load(
        fs: &GameFs,
        program: &source_formats::particle::Program,
    ) -> Result<Arc<Self>, String> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let simulation = Simulation::compile(program)?;
        let child = program
            .child
            .as_deref()
            .map(|program| {
                if program.child.is_some() {
                    return Err("Particle preview excludes nested child systems".into());
                }
                Simulation::compile(program)
                    .map_err(|error| format!("Child system {}: {error}", program.name))
            })
            .transpose()?;
        if child.as_ref().is_some_and(|child| {
            simulation.maximum_live_particles() + child.maximum_live_particles()
                > simulation::MAX_PARTICLES
        }) {
            return Err("Particle parent and child exceed the per-source particle budget".into());
        }
        let sequences = [&simulation]
            .into_iter()
            .chain(child.as_ref())
            .filter_map(|simulation| {
                simulation
                    .sprite_card_animation()
                    .map(|(sequence, _)| sequence)
            })
            .collect::<Vec<_>>();
        let shared_card = child
            .as_ref()
            .is_some_and(|child| sequences == [2, 1] && child.material() == simulation.material());
        let card = if simulation.is_static_sprite_card() {
            Some(CardTexture::StaticAdditive)
        } else if sequences.is_empty() {
            None
        } else {
            Some(CardTexture::Animated(&sequences))
        };
        let appearance = Appearance::load(fs, simulation.material(), card)?;
        let child = child
            .map(|simulation| -> Result<Child, String> {
                let appearance = if shared_card {
                    None
                } else {
                    if !appearance.refractive
                        || simulation.sprite_card_animation().is_some()
                        || simulation.is_static_sprite_card()
                    {
                        return Err("Particle preview requires a shared SpriteCard atlas or a Refract parent with an additive Unlit child".into());
                    }
                    let appearance = Appearance::load(fs, simulation.material(), None)
                        .map_err(|error| format!("Child material: {error}"))?;
                    if appearance.refractive || appearance.blend != crate::icons::Blend::Additive {
                        return Err("Refract particle preview requires an additive Unlit child".into());
                    }
                    Some(appearance)
                };
                Ok(Child { simulation, appearance })
            })
            .transpose()?;
        let mut bytes =
            size_of::<Self>() + simulation.material().len() + texture_bytes(&appearance)?;
        if let Some(child) = &child {
            bytes += child.simulation.material().len();
            if let Some(appearance) = &child.appearance {
                bytes += texture_bytes(appearance)?;
            }
        }
        Ok(Arc::new(Self {
            simulation,
            child,
            appearance,
            bytes,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        }))
    }

    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }

    pub fn uses_launch_orientation(&self) -> bool {
        self.simulation.uses_launch_orientation()
            || self
                .child
                .as_ref()
                .is_some_and(|child| child.simulation.uses_launch_orientation())
    }

    pub fn supports_control_point_one(&self) -> bool {
        self.simulation.supports_control_point_one()
    }

    pub fn is_refractive(&self) -> bool {
        self.appearance.refractive
    }

    pub(crate) fn primary_appearance(&self) -> &Appearance {
        &self.appearance
    }

    pub(crate) fn child_appearance(&self) -> Option<&Appearance> {
        self.child
            .as_ref()
            .and_then(|child| child.appearance.as_ref())
    }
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
    pub(crate) uses_child_material: bool,
    pub(crate) quads: Vec<Quad>,
}

impl Emitter {
    pub(crate) fn sample(
        &self,
        camera: &crate::Camera,
        seconds: f32,
    ) -> Result<Vec<CollectionQuads<'_>>, String> {
        let origin = Vec3::from_array(self.origin);
        let control_point_one = self.control_point_one.map(|point| ControlPoint {
            position: point.position - origin,
            ..point
        });
        let root = Collection::sample(
            &self.asset.simulation,
            origin,
            seconds,
            self.seed,
            self.launch_up,
            control_point_one,
        )?;
        let child = self
            .asset
            .child
            .as_ref()
            .map(|child| {
                let seed = (u64::from(self.seed) - 1 + CHILD_SEED_OFFSET) % u64::from(u32::MAX);
                Collection::sample(
                    &child.simulation,
                    origin,
                    seconds,
                    seed as u32 + 1,
                    self.launch_up,
                    None,
                )
            })
            .transpose()?;
        let count = root.samples.len() + child.as_ref().map_or(0, |child| child.samples.len());
        if count == 0 {
            return Ok(Vec::new());
        }
        if count > simulation::MAX_PARTICLES {
            return Err("Particle preview exceeds its per-source particle budget".into());
        }
        let (mins, maxs) = child.as_ref().map_or((root.mins, root.maxs), |child| {
            (root.mins.min(child.mins), root.maxs.max(child.maxs))
        });
        let eye = camera.position;
        let nearest = eye.clamp(mins, maxs);
        if eye.distance_squared(nearest) > self.asset.simulation.max_draw_distance_squared() {
            return Ok(Vec::new());
        }
        let appearance = self.asset.primary_appearance();
        let mut collections = vec![CollectionQuads {
            appearance,
            uses_child_material: false,
            quads: self.collection_quads(root, appearance, camera, eye == nearest)?,
        }];
        if let Some(child) = child
            && !child.samples.is_empty()
        {
            let inside = eye == eye.clamp(child.mins, child.maxs);
            let child_appearance = self.asset.child_appearance();
            let appearance = child_appearance.unwrap_or(appearance);
            collections.push(CollectionQuads {
                appearance,
                uses_child_material: child_appearance.is_some(),
                quads: self.collection_quads(child, appearance, camera, inside)?,
            });
        }
        Ok(collections)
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
                let tint = sprite_card_tint(distance, particle.radius);
                let opacity = opacity * tint;
                if opacity < 1.0 / 255.0 {
                    continue;
                }
                let radius = particle.radius.min(SPRITE_CARD_SIZE_LIMIT * distance);
                (
                    sprite_card_corners(camera, center, radius, particle.rotation)?,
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
        let samples = simulation.sample(seconds, seed, launch_up, control_point_one)?;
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
            let age = particle_age * (rate * sample_count);
            if !age.is_finite() || age < 0.0 {
                return Err("SpriteCard frame sampling requires a finite nonnegative age".into());
            }
            let index = (age as u32).min(u32::from(PARTICLE_SHEET_SAMPLE_COUNT - 1));
            Ok(sheet.frame_pair(index as u16))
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

fn sprite_card_tint(distance: f32, radius: f32) -> f32 {
    let fade_start = SPRITE_CARD_SIZE_FADE * distance;
    let size_limit = SPRITE_CARD_SIZE_LIMIT * distance;
    let near = if radius > size_limit {
        0.0
    } else if radius > fade_start {
        (size_limit - radius) / (size_limit - fade_start)
    } else {
        1.0
    };
    let far = 1.0 - ((distance - 99_600.0) * (1.0 / 400.0)).clamp(0.0, 1.0);
    near * far
}

fn sprite_card_corners(
    camera: &crate::Camera,
    center: Vec3,
    radius: f32,
    rotation: f32,
) -> Result<[[f32; 3]; 4], String> {
    let (sine, cosine) = rotation.sin_cos();
    let right = camera.right() * radius;
    let up = camera.up() * radius;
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
