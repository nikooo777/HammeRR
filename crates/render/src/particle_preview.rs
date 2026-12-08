use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use glam::Vec3;
use source_formats::gamefs::GameFs;
use source_formats::vtf::{PARTICLE_SHEET_SAMPLE_COUNT, SheetFramePair};

mod appearance;
mod simulation;
use simulation::Simulation;

pub const MAX_TIME: f64 = simulation::MAX_SECONDS as f64;
pub const MAX_ENTITIES: usize = 16;
pub(crate) const MAX_QUADS: usize = MAX_ENTITIES * simulation::MAX_PARTICLES;
const SPRITE_CARD_SIZE_FADE: f32 = 10.0;
const SPRITE_CARD_SIZE_LIMIT: f32 = 20.0;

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
    appearance: appearance::Appearance,
    bytes: usize,
    pub(crate) id: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SpriteCardMaterial {
    pub(crate) add_self: f32,
    pub(crate) overbright: f32,
}

impl Asset {
    pub fn load(
        fs: &GameFs,
        program: &source_formats::particle::Program,
    ) -> Result<Arc<Self>, String> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let simulation = Simulation::compile(program)?;
        let appearance = appearance::Appearance::load(fs, simulation.material())?;
        if appearance.sprite_card.is_some() != simulation.sprite_card_rate().is_some() {
            return Err(
                "Particle renderer and mounted material use different sprite profiles".into(),
            );
        }
        let texture = appearance
            .material
            .base
            .as_ref()
            .ok_or("Particle preview has no base texture")?;
        let bytes = size_of::<Self>()
            + texture.encoded_size()
            + (0..texture.mip_count)
                .map(|mip| {
                    let (width, height) = texture.mip_size(mip);
                    width as usize * height as usize * 4
                })
                .sum::<usize>();
        Ok(Arc::new(Self {
            simulation,
            appearance,
            bytes,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        }))
    }

    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn material(&self) -> &crate::materials::MaterialInfo {
        &self.appearance.material
    }

    pub(crate) fn blend(&self) -> crate::icons::Blend {
        self.appearance.blend
    }

    pub(crate) fn clamp_edges(&self) -> bool {
        self.appearance.clamp_edges
    }

    pub(crate) fn sprite_card(&self) -> Option<SpriteCardMaterial> {
        self.appearance
            .sprite_card
            .as_ref()
            .map(|card| SpriteCardMaterial {
                add_self: card.add_self,
                overbright: card.overbright,
            })
    }
}

#[derive(Debug, Clone)]
pub struct Emitter {
    pub asset: Arc<Asset>,
    pub origin: [f32; 3],
    pub seed: u32,
}

impl Emitter {
    pub(crate) fn sample(&self, camera: &crate::Camera, seconds: f32) -> Result<Vec<Quad>, String> {
        let samples = self.asset.simulation.sample(seconds, self.seed)?;
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        let origin = Vec3::from_array(self.origin);
        let (mins, maxs) = samples
            .iter()
            .map(|particle| origin + Vec3::from_array(particle.offset))
            .fold((Vec3::MAX, Vec3::MIN), |(mins, maxs), center| {
                (mins.min(center), maxs.max(center))
            });
        let (min_padding, max_padding) = self.asset.simulation.bounds_padding();
        let mins = mins + Vec3::from_array(min_padding);
        let maxs = maxs + Vec3::from_array(max_padding);
        let eye = camera.position;
        let nearest = eye.clamp(mins, maxs);
        if eye.distance_squared(nearest) > self.asset.simulation.max_draw_distance_squared() {
            return Ok(Vec::new());
        }
        let inside_bounds = eye == nearest;
        let forward = camera.forward();
        let card = self
            .asset
            .appearance
            .sprite_card
            .as_ref()
            .zip(self.asset.simulation.sprite_card_rate());
        let mut quads = Vec::with_capacity(samples.len());
        for particle in samples {
            let center = origin + Vec3::from_array(particle.offset);
            let alpha = (particle.alpha * 255.0).round_ties_even();
            if alpha <= 0.0
                || particle.radius == 0.0
                || inside_bounds && (center - eye).dot(forward) < 0.0
            {
                continue;
            }
            let opacity = alpha / 255.0;
            let (corners, opacity, card_tint, frames) = if let Some((card, rate)) = card {
                let distance = eye.distance(center);
                let tint = sprite_card_tint(distance, particle.radius);
                let opacity = opacity * tint;
                if opacity < 1.0 / 255.0 {
                    continue;
                }
                let radius = particle.radius.min(SPRITE_CARD_SIZE_LIMIT * distance);
                let sample_count = f32::from(PARTICLE_SHEET_SAMPLE_COUNT);
                let age = particle.age * (rate * sample_count);
                if !age.is_finite() || age < 0.0 {
                    return Err(
                        "SpriteCard frame sampling requires a finite nonnegative age".into(),
                    );
                }
                let index = (age as u32).min(u32::from(PARTICLE_SHEET_SAMPLE_COUNT - 1));
                (
                    sprite_card_corners(camera, center, radius, particle.rotation)?,
                    opacity,
                    tint,
                    Some(card.sheet.frame_pair(index as u16)),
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
        Ok(quads)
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
