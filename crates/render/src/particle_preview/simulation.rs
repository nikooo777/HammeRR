use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use glam::Vec3;
use source_formats::gamefs::asset_relative;
use source_formats::particle::{Operator, Program, Property};
use source_formats::vmt::material_path;
use source_formats::vtf::{PARTICLE_SHEET_SAMPLE_COUNT, ParticleAnimatedAtlas};

use super::appearance::CardKind;
use super::{SampleError, SourcePoses, TimelineTint, TintEvent, TintInput, TintRgb};

mod bubble;
mod dust;
mod impact;
mod noise;
mod splash;
mod spread;
mod vista_smoke;

pub(crate) const MAX_SECONDS: f32 = 20.0;
pub(crate) const MAX_PARTICLES: usize = 160;
pub(crate) const BOUNDS_PADDING: f32 = 10.0;
pub const MAX_NAMED_CONTROL_POINTS: usize = 7;
const MAX_LEGACY_PARTICLES: usize = 128;
const MIN_PADDING: [f32; 3] = [-BOUNDS_PADDING; 3];
const WATER_MAX_PADDING: [f32; 3] = [BOUNDS_PADDING; 3];
const FIRE_MAX_PADDING: [f32; 3] = [BOUNDS_PADDING, BOUNDS_PADDING, 128.0];
const GIB_MIN_PADDING: [f32; 3] = [-32.0, -32.0, -24.0];
const GIB_MAX_PADDING: [f32; 3] = [32.0, 32.0, 96.0];
const FIRE_INITIALIZERS: [&str; 5] = [
    "Radius Random",
    "Alpha Random",
    "Rotation Random",
    "Lifetime Random",
    "Position Within Sphere Random",
];
const SMALL_FIRE_INITIALIZERS: [&str; 2] = ["Sequence Random", "Color Random"];
const FLAMEOUT_INITIALIZERS: [&str; 2] = ["Sequence Random", "Position Modify Offset Random"];
const EMBER_INITIALIZERS: [&str; 5] = [
    "Color Random",
    "Lifetime Random",
    "Position Within Sphere Random",
    "Radius Random",
    "Position Modify Offset Random",
];
const MAX_SPRITE_ANIMATION_RATE: f32 =
    i32::MAX as f32 / (MAX_SECONDS * PARTICLE_SHEET_SAMPLE_COUNT as f32);
const SMALL_LIFETIME_EXPONENT: f32 = 0.3;
const FIRE_DRAG: f32 = 0.0005;
const FLAMEOUT_ROTATION_DEGREES: f32 = 25.0;
const FLAMEOUT_OFFSET_MIN: [f32; 3] = [-4.0, -4.0, 4.0];
const FLAMEOUT_OFFSET_MAX: [f32; 3] = [4.0, 4.0, 12.0];
const EMBER_SPAWN_BIAS: [f32; 3] = [0.5, 0.5, 1.0];
const EMBER_FORCE_LIMIT: f32 = 150.0;
const EMBER_DRAG: f32 = 0.01;
const EMBER_ALPHA_RATE: Bounds = Bounds {
    min: 5.0,
    max: 10.0,
};
const EMBER_ALPHA_FREQUENCY: Bounds = Bounds { min: 3.0, max: 8.0 };
const EMBER_ALPHA_MULTIPLIER: f32 = 2.0;
const EMBER_ALPHA_PHASE: f32 = 0.5;
const SIMD_LANES: usize = 4;
const STEPS_PER_SECOND: u32 = 20;
pub(super) const STEP: f32 = 1.0 / STEPS_PER_SECOND as f32;
const MAX_STEPS: u32 = (MAX_SECONDS * STEPS_PER_SECOND as f32) as u32;
const MAX_RATE: f32 = 6.0;
const MAX_FINITE_WATER_RATE: f32 = 8.0;
const MAX_FINITE_WATER_DURATION: f32 = 0.5;
const MAX_SCALED_WATER_RADIUS: f32 = 512.0;
const SURFACE_SPLASH_MATERIAL: &str = "materials/particle/water/watersplash_001a_refract.vmt";
const SURFACE_SPLASH_PARTICLES: usize = 2;
const SPLASH_RING_INITIALIZERS: [&str; 5] = [
    "Lifetime Random",
    "Alpha Random",
    "Radius Random",
    "Rotation Random",
    "Position Within Sphere Random",
];
const NORMALIZE_BYTE: f32 = 1.0 / 255.0;
const OPERATOR_RANDOM_STRIDE: u32 = 17;
const GIB_PULL: f32 = 200.0;
const GIB_OSCILLATION_RATE: Bounds = Bounds {
    min: 0.2,
    max: -0.2,
};
const GIB_OSCILLATION_FREQUENCY: Bounds = Bounds { min: 3.0, max: 0.8 };
const GIB_OSCILLATION_MULTIPLIER: f32 = 2.0;
const GIB_OSCILLATION_PHASE: f32 = 0.5;
const FADE_OUT_MIN: &str = "fade out time min";
const FADE_OUT_MAX: &str = "fade out time max";
const TINT_UPDATE_DISTANCE: f32 = 32.0;
const SPLASHWAKE_MATERIAL: &str = "materials/effects/splashwake1.vmt";

type Properties = BTreeMap<String, Property>;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    pub(crate) offset: [f32; 3],
    pub(crate) age: f32,
    pub(crate) radius: f32,
    pub(crate) alpha: f32,
    pub(crate) rotation: f32,
    pub(crate) yaw: f32,
    pub(crate) color: [u8; 3],
    pub(crate) sequence: u8,
}

#[derive(Clone, Copy)]
pub(super) struct BirthControlPoints {
    pub(super) positions: [Vec3; MAX_NAMED_CONTROL_POINTS + 1],
    pub(super) parents: [u8; MAX_NAMED_CONTROL_POINTS + 1],
}

#[derive(Debug)]
pub(crate) struct Simulation {
    material: String,
    emission: Emission,
    max_draw_distance_squared: f32,
    capacity: usize,
    lifetime: Bounds,
    alpha: Bounds,
    radius: Bounds,
    distance: Bounds,
    positive_z: bool,
    radius_scale: Option<RadiusScale>,
    color: Option<ColorRandom>,
    random_rotation: bool,
    rotate_before_position: bool,
    random_fades: Option<RandomFades>,
    fire: Option<Fire>,
    world_offset: Option<WorldOffset>,
    ember_alpha_oscillation: bool,
    splash: Option<splash::Splash>,
    spread: Option<spread::Spread>,
    dust: Option<dust::Dust>,
    bubble: Option<bubble::Bubble>,
    impact: Option<impact::Impact>,
    vista_smoke: Option<vista_smoke::VistaSmoke>,
}

#[derive(Debug)]
struct Fire {
    profile: SpriteProfile,
    animation: Option<SpriteAnimation>,
    radial_speed: Bounds,
    local_z_speed: Bounds,
    gravity: f32,
    log_drag: f32,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum SpriteRate {
    CyclesPerSecond(f32),
    FramesPerSecond(f32),
}

#[derive(Debug, Clone, Copy)]
struct SpriteAnimation {
    sequence: u8,
    rate: f32,
}

#[derive(Debug, Clone, Copy)]
struct WorldOffset {
    min: [f32; 3],
    max: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpriteProfile {
    Medium,
    Small,
    Flameouts,
    BurningGib,
    Embers,
}

impl SpriteProfile {
    fn compile(program: &Program) -> Result<Self, String> {
        if has_initializer_order(program, &FIRE_INITIALIZERS, &SMALL_FIRE_INITIALIZERS) {
            return Ok(Self::Small);
        }
        if has_initializer_order(program, &FIRE_INITIALIZERS, &FLAMEOUT_INITIALIZERS) {
            return Ok(Self::Flameouts);
        }
        if has_initializer_order(program, &EMBER_INITIALIZERS, &[]) {
            return Ok(Self::Embers);
        }
        if !has_initializer_order(program, &FIRE_INITIALIZERS, &[]) {
            return Err("Particle preview has unsupported SpriteCard initializers".into());
        }
        let oscillates = program
            .functions
            .get("operators")
            .and_then(|entries| entries.get(2))
            .is_some_and(|entry| entry.name == "Oscillate Vector");
        if oscillates {
            Ok(Self::BurningGib)
        } else {
            Ok(Self::Medium)
        }
    }

    fn planar_spawn(self) -> bool {
        matches!(self, Self::Medium | Self::BurningGib)
    }
}

fn bounds_padding(sprite: Option<SpriteProfile>) -> ([f32; 3], [f32; 3]) {
    match sprite {
        Some(SpriteProfile::BurningGib) => (GIB_MIN_PADDING, GIB_MAX_PADDING),
        None | Some(SpriteProfile::Embers) => (MIN_PADDING, WATER_MAX_PADDING),
        Some(_) => (MIN_PADDING, FIRE_MAX_PADDING),
    }
}

#[derive(Debug)]
struct RadiusScale {
    start: f32,
    end: f32,
    bias: Option<f32>,
}

#[derive(Debug, Clone, Copy)]
enum Emission {
    Continuous { rate: f32, duration: f32 },
    Instantaneous { count: usize },
}

#[derive(Debug, Clone, Copy)]
struct Bounds {
    min: f32,
    max: f32,
}

impl Bounds {
    fn new(min: f32, max: f32, context: &str) -> Result<Self, String> {
        if min > max {
            return Err(format!("{context} maximum must be at least the minimum"));
        }
        Ok(Self { min, max })
    }

    fn at(self, fraction: f32) -> f32 {
        self.min + (self.max - self.min) * fraction
    }

    fn normalized_byte(self) -> Self {
        Self {
            min: self.min * NORMALIZE_BYTE,
            max: self.max * NORMALIZE_BYTE,
        }
    }
}

#[derive(Debug)]
struct ColorRandom {
    color: [f32; 3],
    color_delta: [f32; 3],
    tint: f32,
}

#[derive(Debug)]
struct RandomFades {
    fade_in: Bounds,
    fade_out: Bounds,
}

#[derive(Debug)]
struct Fade {
    fade_in: f32,
    fade_out: f32,
}

#[derive(Debug)]
struct Particle {
    sample: Sample,
    previous_offset: [f32; 3],
    born: f32,
    lifetime: f32,
    initial_radius: f32,
    initial_alpha: f32,
    initial_color: [f32; 3],
    fade: Option<Fade>,
    oscillation: Option<Oscillation>,
}

#[derive(Debug, Clone, Copy)]
enum Oscillation {
    Position {
        rate: [f32; 3],
        frequency: [f32; 3],
        start: f32,
    },
    Alpha {
        rate: f32,
        frequency: f32,
    },
}

impl Simulation {
    pub(crate) fn compile(program: &Program) -> Result<Self, String> {
        if !cfg!(target_arch = "x86_64") {
            return Err("Particle preview requires the installed x86-64 operator math".into());
        }
        use Property::{Bool, Color, Float, Int, Text, Vector};

        let ([renderer], []) = operators(program, "renderers", ["render_animated_sprites"], [])?;
        renderer.require("orientation_type")?;
        let splash = splash::Kind::classify(program, &renderer);
        let is_spread = spread::Spread::matches(program);
        let puff = dust::Kind::classify(program);
        let is_bubble = bubble::Bubble::matches(program);
        let impact = impact::Kind::classify(program);
        let is_vista_smoke = vista_smoke::VistaSmoke::matches(program);
        let sprite = match (splash, renderer.values.get("orientation_type")) {
            (None, Some(Int(0))) if is_spread => Some(SpriteProfile::Embers),
            (None, Some(Int(0)))
                if puff.is_some() || is_bubble || impact.is_some() || is_vista_smoke =>
            {
                None
            }
            (None, Some(Int(0))) => Some(SpriteProfile::compile(program)?),
            (None, Some(Int(2))) | (Some(_), _) => None,
            _ => return Err("Particle preview has an unsupported sprite orientation".into()),
        };
        let rotate_before_position =
            matches!(renderer.values.get("orientation_type"), Some(Int(2)))
                && has_initializer_order(program, &SPLASH_RING_INITIALIZERS, &[]);
        let is_fire = sprite.is_some();
        let is_small = sprite == Some(SpriteProfile::Small);
        let is_flameouts = sprite == Some(SpriteProfile::Flameouts);
        let is_gib = sprite == Some(SpriteProfile::BurningGib);
        let is_embers = sprite == Some(SpriteProfile::Embers);
        let animated_fire = is_fire && !is_embers;
        if is_fire {
            renderer.require("animation rate")?;
        }
        if is_spread && !is_embers {
            return Err("Ember spread requires the sheetless additive SpriteCard renderer".into());
        }
        let is_small_fire = is_small || is_flameouts;
        let (min_padding, max_padding) = if is_bubble {
            bubble::BOUNDS_PADDING
        } else if is_vista_smoke {
            vista_smoke::BOUNDS_PADDING
        } else {
            puff.map_or_else(|| bounds_padding(sprite), dust::Kind::bounds_padding)
        };
        let definition = Fields::definition(program);
        definition.validate(
            &[
                "material",
                "max_particles",
                "maximum draw distance",
                "time to sleep when not drawn",
            ],
            &[
                ("preventnamebasedlookup", Bool(false)),
                ("initial_particles", Int(0)),
                ("bounding_box_control_point", Int(0)),
                ("bounding_box_min", Vector(min_padding)),
                ("bounding_box_max", Vector(max_padding)),
                ("cull_radius", Float(0.0)),
                ("cull_cost", Float(1.0)),
                ("cull_control_point", Int(0)),
                ("cull_replacement_definition", Text(String::new())),
                ("radius", Float(5.0)),
                ("color", Color([255; 4])),
                ("rotation", Float(0.0)),
                ("rotation_speed", Float(0.0)),
                ("normal", Vector([0.0, 0.0, 1.0])),
                ("sequence_number", Int(0)),
                ("sequence_number 1", Int(0)),
                ("group id", Int(0)),
                (
                    "maximum time step",
                    Float(if is_bubble { 0.5 } else { 0.1 }),
                ),
                ("maximum sim tick rate", Float(0.0)),
                ("minimum sim tick rate", Float(0.0)),
                ("minimum rendered frames", Int(0)),
                (
                    "control point to disable rendering if it is the camera",
                    Int(-1),
                ),
                ("sort particles", Bool(true)),
                ("batch particle systems", Bool(false)),
                ("view model effect", Bool(false)),
            ],
        )?;
        if animated_fire {
            definition.require("bounding_box_max")?;
        }
        if is_gib {
            definition.require("bounding_box_min")?;
        }
        let material = definition.material()?;
        let is_surface_burst = rotate_before_position && material == SURFACE_SPLASH_MATERIAL;
        let is_splash_ring = rotate_before_position && !is_surface_burst;
        let capacity_range = if is_spread {
            spread::AUTHORED_CAPACITY..=spread::AUTHORED_CAPACITY
        } else if is_embers {
            15..=15
        } else {
            1..=1000
        };
        let capacity = definition.integer("max_particles", capacity_range, 1000)? as usize;
        let max_draw_distance =
            definition.float("maximum draw distance", 0.0..=100_000.0, 100_000.0)?;
        // Seeking has no runtime visibility history, so it does not sleep the simulation.
        definition.float("time to sleep when not drawn", 0.0..=f32::MAX, 8.0)?;
        for (group, operators) in &program.functions {
            if !operators.is_empty()
                && !(matches!(
                    group.as_str(),
                    "emitters" | "initializers" | "operators" | "renderers"
                ) || (is_gib
                    || is_embers
                    || is_vista_smoke
                    || matches!(puff, Some(dust::Kind::Smoke | dust::Kind::BoxSmoke)))
                    && group == "forces"
                    || is_bubble && group == "constraints")
            {
                return Err(format!("Particle preview excludes function group {group}"));
            }
        }

        if let Some(kind) = splash {
            return kind.compile(
                program,
                renderer,
                material,
                capacity,
                max_draw_distance * max_draw_distance,
            );
        }
        if is_spread {
            return spread::Spread::compile(
                program,
                renderer,
                material,
                capacity,
                max_draw_distance * max_draw_distance,
            );
        }
        if let Some(kind) = puff {
            return kind.compile(
                program,
                renderer,
                material,
                capacity,
                max_draw_distance * max_draw_distance,
            );
        }
        if is_bubble {
            return bubble::Bubble::compile(
                program,
                renderer,
                material,
                capacity,
                max_draw_distance * max_draw_distance,
            );
        }
        if let Some(kind) = impact {
            return kind.compile(
                program,
                renderer,
                material,
                capacity,
                max_draw_distance * max_draw_distance,
            );
        }
        if is_vista_smoke {
            return vista_smoke::VistaSmoke::compile(
                program,
                renderer,
                material,
                capacity,
                max_draw_distance * max_draw_distance,
            );
        }
        let emission = Emission::compile(program, sprite, is_surface_burst)?;
        if is_fire && !matches!(emission, Emission::Continuous { .. }) {
            return Err("Fire particle preview requires continuous emission".into());
        }
        let mut sprite_sequence = 0;
        let (lifetime, alpha, radius, position, color, rotation, world_offset) = if is_embers {
            let ([color, lifetime, position, radius, offset], []) =
                operators(program, "initializers", EMBER_INITIALIZERS, [])?;
            let world_offset = WorldOffset::compile_ember(offset)?;
            (
                lifetime,
                None,
                radius,
                position,
                Some(color),
                None,
                Some(world_offset),
            )
        } else if is_small_fire {
            let names = if is_small {
                SMALL_FIRE_INITIALIZERS
            } else {
                FLAMEOUT_INITIALIZERS
            };
            let ([radius, alpha, rotation, lifetime, position], [sequence, trailing]) =
                operators(program, "initializers", FIRE_INITIALIZERS, names)?;
            let (Some(sequence), Some(trailing)) = (sequence, trailing) else {
                return Err(format!(
                    "Small fire particle preview requires Sequence Random and {}",
                    names[1]
                ));
            };
            sequence.validate(&["sequence_min", "sequence_max"], &[])?;
            sequence.require("sequence_min")?;
            sequence.require("sequence_max")?;
            let min = sequence.integer("sequence_min", 0..=i32::from(u8::MAX), 0)?;
            sequence.integer("sequence_max", min..=min, min)?;
            sprite_sequence = min as u8;
            let (color, world_offset) = if is_small {
                (Some(trailing), None)
            } else {
                validate_world_offset(trailing, FLAMEOUT_OFFSET_MIN, FLAMEOUT_OFFSET_MAX)?;
                (
                    None,
                    Some(WorldOffset {
                        min: FLAMEOUT_OFFSET_MIN,
                        max: FLAMEOUT_OFFSET_MAX,
                    }),
                )
            };
            (
                lifetime,
                Some(alpha),
                radius,
                position,
                color,
                Some(rotation),
                world_offset,
            )
        } else if is_fire {
            let ([radius, alpha, rotation, lifetime, position], []) =
                operators(program, "initializers", FIRE_INITIALIZERS, [])?;
            (
                lifetime,
                Some(alpha),
                radius,
                position,
                None,
                Some(rotation),
                None,
            )
        } else if rotate_before_position {
            let ([lifetime, alpha, radius, rotation, position], []) =
                operators(program, "initializers", SPLASH_RING_INITIALIZERS, [])?;
            (
                lifetime,
                Some(alpha),
                radius,
                position,
                None,
                Some(rotation),
                None,
            )
        } else {
            let ([lifetime, alpha, radius, position], [color, rotation]) = operators(
                program,
                "initializers",
                [
                    "Lifetime Random",
                    "Alpha Random",
                    "Radius Random",
                    "Position Within Sphere Random",
                ],
                ["Color Random", "Rotation Random"],
            )?;
            (
                lifetime,
                Some(alpha),
                radius,
                position,
                color,
                rotation,
                None,
            )
        };
        let lifetime_exponent = if is_small {
            SMALL_LIFETIME_EXPONENT
        } else {
            1.0
        };
        lifetime.validate(
            &["lifetime_min", "lifetime_max"],
            &[("lifetime_random_exponent", Float(lifetime_exponent))],
        )?;
        let lifetime = if is_small {
            lifetime.require("lifetime_random_exponent")?;
            Bounds {
                min: lifetime.float("lifetime_min", 1.0..=1.0, 0.0)?,
                max: lifetime.float("lifetime_max", 0.6..=0.6, 0.0)?,
            }
        } else if is_embers {
            Bounds::new(
                lifetime.float("lifetime_min", 0.5..=0.5, 0.0)?,
                lifetime.float("lifetime_max", 1.0..=2.0, 0.0)?,
                lifetime.label,
            )?
        } else {
            let limit = if is_gib {
                0.7
            } else if is_flameouts {
                0.6
            } else {
                MAX_SECONDS
            };
            Bounds::new(
                lifetime.float("lifetime_min", STEP..=limit, 0.0)?,
                lifetime.float("lifetime_max", STEP..=limit, 0.0)?,
                lifetime.label,
            )?
        };
        let maximum_live = emission.pre_decay_peak(lifetime);
        let capacity = if rotate_before_position {
            capacity
        } else {
            capacity.min(MAX_LEGACY_PARTICLES)
        };
        if ((is_small_fire || is_gib || is_surface_burst) && capacity < maximum_live)
            || (is_splash_ring && capacity.min(maximum_live) > MAX_LEGACY_PARTICLES)
        {
            return Err(format!(
                "{} exceeds the active particle preview budget",
                definition.label
            ));
        }
        let alpha = if let Some(alpha) = alpha {
            alpha_bounds(alpha)?
        } else {
            Bounds { min: 1.0, max: 1.0 }
        };
        radius.validate(
            &["radius_min", "radius_max"],
            &[("radius_random_exponent", Float(1.0))],
        )?;
        let (radius_min, radius_max) = if is_embers {
            (1.0..=1.0, 3.0..=3.0)
        } else {
            (0.01..=64.0, 0.01..=64.0)
        };
        let radius = Bounds::new(
            radius.float("radius_min", radius_min, if is_embers { 0.0 } else { 1.0 })?,
            radius.float("radius_max", radius_max, 1.0)?,
            radius.label,
        )?;
        let (distance, positive_z) = sphere(&position, sprite, is_splash_ring)?;
        let color = color
            .map(|color| ColorRandom::compile(color, sprite))
            .transpose()?;
        if let Some(rotation) = &rotation {
            let (min, max) = if is_flameouts {
                (-FLAMEOUT_ROTATION_DEGREES, FLAMEOUT_ROTATION_DEGREES)
            } else {
                (0.0, 360.0)
            };
            rotation.validate(
                &[],
                &[
                    ("rotation_initial", Float(0.0)),
                    ("rotation_offset_min", Float(min)),
                    ("rotation_offset_max", Float(max)),
                    ("rotation_random_exponent", Float(1.0)),
                ],
            )?;
            if is_flameouts {
                rotation.require("rotation_offset_min")?;
                rotation.require("rotation_offset_max")?;
            }
        }

        let (decay, fade_out, movement, scaling, fade_in, ember_alpha_oscillation) = if is_gib {
            let ([movement, decay, oscillation, fade_in, fade_out], []) = operators(
                program,
                "operators",
                [
                    "Movement Basic",
                    "Lifespan Decay",
                    "Oscillate Vector",
                    "Alpha Fade In Random",
                    "Alpha Fade Out Random",
                ],
                [],
            )?;
            Oscillation::validate_position(&oscillation)?;
            validate_pull(program)?;
            (decay, fade_out, movement, None, Some(fade_in), false)
        } else if is_embers {
            let ([movement, fade_in, decay, fade_out], [oscillation]) = operators(
                program,
                "operators",
                [
                    "Movement Basic",
                    "Alpha Fade In Random",
                    "Lifespan Decay",
                    "Alpha Fade Out Random",
                ],
                ["Oscillate Scalar"],
            )?;
            if let Some(oscillation) = &oscillation {
                Oscillation::validate_alpha(oscillation)?;
            }
            validate_random_force(program)?;
            (
                decay,
                fade_out,
                movement,
                None,
                Some(fade_in),
                oscillation.is_some(),
            )
        } else if is_fire {
            let ([movement, decay, fade_in, fade_out], []) = operators(
                program,
                "operators",
                [
                    "Movement Basic",
                    "Lifespan Decay",
                    "Alpha Fade In Random",
                    "Alpha Fade Out Random",
                ],
                [],
            )?;
            (decay, fade_out, movement, None, Some(fade_in), false)
        } else {
            let ([decay, fade_out, movement, scaling], [fade_in]) = operators(
                program,
                "operators",
                [
                    "Lifespan Decay",
                    "Alpha Fade Out Random",
                    "Movement Basic",
                    "Radius Scale",
                ],
                ["Alpha Fade In Random"],
            )?;
            (decay, fade_out, movement, Some(scaling), fade_in, false)
        };
        let drag = if is_embers {
            EMBER_DRAG
        } else if is_small_fire || is_gib {
            FIRE_DRAG
        } else {
            0.0
        };
        movement.validate(
            &["gravity"],
            &[("drag", Float(drag)), ("max constraint passes", Int(3))],
        )?;
        let animation_rate = if animated_fire {
            renderer.float("animation rate", 0.0..=MAX_SPRITE_ANIMATION_RATE, 0.0)?
        } else {
            0.1
        };
        let fire = if let Some(profile) = sprite {
            let animation = animated_fire.then_some(SpriteAnimation {
                sequence: sprite_sequence,
                rate: animation_rate,
            });
            Some(Fire::compile(
                profile, animation, &position, &movement, drag,
            )?)
        } else {
            movement.vertical("gravity", 0.0..=0.0)?;
            None
        };
        decay.validate(&[], &[])?;
        match emission {
            Emission::Continuous { .. }
                if !is_fire && !is_splash_ring && color.is_some() != fade_in.is_some() =>
            {
                return Err(
                    "Continuous particle preview requires Color Random and Alpha Fade In Random together"
                        .into(),
                );
            }
            Emission::Instantaneous { .. }
                if fade_in.is_some() || (rotation.is_some() && !is_surface_burst) =>
            {
                return Err("Instantaneous particle preview excludes fade-in and rotation".into());
            }
            _ => {}
        }
        let proportional = !(is_small || is_gib);
        let fade_out = fade_out_bounds(fade_out, proportional)?;
        let random_fades = match fade_in {
            Some(fade_in) => Some(RandomFades::compile(
                fade_in,
                fade_out,
                sprite,
                is_splash_ring,
            )?),
            None if is_surface_burst => Some(RandomFades {
                fade_in: Bounds { min: 0.0, max: 0.0 },
                fade_out,
            }),
            None if fade_out.min == 1.0 && fade_out.max == 1.0 => None,
            None => return Err("Fade-out without fade-in must span the whole lifetime".into()),
        };
        let radius_scale = scaling
            .map(|scaling| {
                RadiusScale::compile_water(scaling, emission, radius.max, is_splash_ring)
            })
            .transpose()?;
        validate_renderer(
            &renderer,
            if is_fire { 0 } else { 2 },
            animation_rate,
            animated_fire
                && matches!(
                    renderer.values.get("animation_fit_lifetime"),
                    Some(Bool(true))
                ),
            false,
        )?;
        Ok(Self {
            material,
            emission,
            max_draw_distance_squared: max_draw_distance * max_draw_distance,
            capacity,
            lifetime,
            alpha,
            radius,
            distance,
            positive_z,
            radius_scale,
            color,
            random_rotation: rotation.is_some(),
            rotate_before_position,
            random_fades,
            fire,
            world_offset,
            ember_alpha_oscillation,
            splash: None,
            spread: None,
            dust: None,
            bubble: None,
            impact: None,
            vista_smoke: None,
        })
    }

    pub(crate) fn material(&self) -> &str {
        &self.material
    }

    pub(super) fn maximum_live_particles_for(&self, highest: usize) -> usize {
        let peak = if let Some(spread) = self.spread {
            spread.maximum_live(highest, self.lifetime)
        } else {
            self.emission.pre_decay_peak(self.lifetime)
        };
        self.capacity.min(peak)
    }

    fn emission_for(&self, highest: usize) -> Emission {
        self.spread
            .map_or(self.emission, |spread| spread.emission(highest))
    }

    pub(crate) fn max_draw_distance_squared(&self) -> f32 {
        self.max_draw_distance_squared
    }

    fn sprite_card_animation(&self) -> Option<(u8, SpriteRate)> {
        if let Some(splash::Splash::Vertical { animation_rate, .. }) = self.splash {
            return Some((0, SpriteRate::FramesPerSecond(animation_rate)));
        }
        let animation = self.fire.as_ref()?.animation?;
        Some((
            animation.sequence,
            SpriteRate::CyclesPerSecond(animation.rate),
        ))
    }

    pub(super) fn sprite_card_animation_rate(&self) -> Option<SpriteRate> {
        if let Some(smoke) = &self.vista_smoke {
            return Some(SpriteRate::CyclesPerSecond(smoke.rates()[0]));
        }
        self.impact
            .as_ref()
            .map(impact::Impact::animation_rate)
            .or_else(|| self.sprite_card_animation().map(|(_, rate)| rate))
    }

    pub(super) fn second_sprite_card_animation_rate(&self) -> Option<SpriteRate> {
        self.vista_smoke
            .as_ref()
            .map(|smoke| SpriteRate::CyclesPerSecond(smoke.rates()[1]))
    }

    pub(super) fn bind_sequence_lifetimes(
        &mut self,
        atlas: Option<&ParticleAnimatedAtlas>,
    ) -> Result<(), String> {
        if let Some(impact) = &mut self.impact {
            impact.bind_sequence_lifetimes(atlas)?;
        }
        Ok(())
    }

    pub(super) fn retained_sequence_bytes(&self) -> usize {
        self.impact
            .as_ref()
            .map_or(0, impact::Impact::retained_bytes)
    }

    pub(super) fn sprite_card_sequences(&self) -> Option<RangeInclusive<u8>> {
        if let Some(smoke) = &self.vista_smoke {
            return Some(smoke.sequences());
        }
        if let Some(impact) = &self.impact {
            return Some(impact.sequences());
        }
        if let Some(dust) = &self.dust {
            return Some(dust.sequences());
        }
        self.sprite_card_animation()
            .map(|(sequence, _)| sequence..=sequence)
    }

    pub(super) fn sprite_card_kind(&self) -> Option<CardKind> {
        if self.vista_smoke.is_some() {
            return Some(CardKind::VistaSmoke);
        }
        if self.impact.is_some() {
            return Some(CardKind::ImpactDroplet);
        }
        match self.splash {
            Some(splash::Splash::Vertical { .. }) => return Some(CardKind::VerticalSplash),
            Some(splash::Splash::Droplets { .. }) => return Some(CardKind::Droplet),
            None => {}
        }
        if let Some(dust) = &self.dust {
            return Some(dust.sprite_card_kind());
        }
        Some(match self.sprite_profile()? {
            SpriteProfile::Medium | SpriteProfile::BurningGib => CardKind::MediumFire,
            SpriteProfile::Small | SpriteProfile::Flameouts => CardKind::SmallFire,
            SpriteProfile::Embers => CardKind::Ember,
        })
    }

    pub(super) fn is_static_sprite_card(&self) -> bool {
        matches!(
            self.sprite_card_kind(),
            Some(CardKind::Ember | CardKind::Droplet | CardKind::Dust | CardKind::Smoke)
        )
    }

    fn is_droplet_sprite_card(&self) -> bool {
        matches!(self.splash, Some(splash::Splash::Droplets { .. }))
    }

    pub(super) fn named_points(&self, supplied: usize) -> usize {
        if self.supports_control_point_hierarchy() {
            supplied
        } else {
            supplied.min(usize::from(
                self.is_ambient_bubble() || self.sprite_profile() == Some(SpriteProfile::Embers),
            ))
        }
    }

    pub(super) fn supports_control_point_hierarchy(&self) -> bool {
        self.spread.is_some()
    }

    fn sprite_profile(&self) -> Option<SpriteProfile> {
        self.fire.as_ref().map(|fire| fire.profile)
    }

    pub(crate) fn bounds_padding(&self) -> ([f32; 3], [f32; 3]) {
        if self.is_ambient_bubble() {
            bubble::BOUNDS_PADDING
        } else if self.vista_smoke.is_some() {
            vista_smoke::BOUNDS_PADDING
        } else {
            self.dust.as_ref().map_or_else(
                || bounds_padding(self.sprite_profile()),
                dust::Dust::bounds_padding,
            )
        }
    }

    pub(super) fn is_ambient_bubble(&self) -> bool {
        self.bubble.is_some()
    }

    pub(super) fn uses_launch_orientation(&self) -> bool {
        self.is_ambient_bubble()
            || self.is_droplet_sprite_card()
            || self
                .dust
                .as_ref()
                .is_some_and(dust::Dust::uses_launch_orientation)
            || self
                .fire
                .as_ref()
                .is_some_and(|fire| fire.local_z_speed.max > 0.0)
    }

    pub(super) fn requires_fixed_launch_basis(&self) -> bool {
        self.impact.is_some()
    }

    pub(super) fn uses_lighting_tint(&self) -> bool {
        self.color.as_ref().is_some_and(|color| color.tint > 0.0)
    }

    pub(super) fn supports_timeline_tint(&self) -> bool {
        self.material == SPLASHWAKE_MATERIAL && self.has_continuous_color_tint()
    }

    pub(super) fn has_continuous_color_tint(&self) -> bool {
        self.uses_lighting_tint()
            && matches!(
                self.emission,
                Emission::Continuous { rate, duration: 0.0 } if rate.is_finite() && rate > 0.0
            )
    }

    pub(super) fn sample(
        &self,
        start: TimelineStart,
        seconds: f32,
        seed: u32,
        poses: SourcePoses<'_>,
        tint_input: Option<TintInput<'_>>,
        remaining: &mut usize,
    ) -> Result<(Vec<Sample>, u32, Vec<TintEvent>), SampleError> {
        if !(0.0..=MAX_SECONDS).contains(&seconds) {
            return Err(format!(
                "Particle preview time must be finite and within 0–{MAX_SECONDS} seconds"
            )
            .into());
        }
        let steps = (f64::from(seconds) * f64::from(STEPS_PER_SECOND)).floor() as u32;
        let remainder =
            (f64::from(seconds) - f64::from(steps) / f64::from(STEPS_PER_SECOND)) as f32;
        if start.frame > steps || (start.frame == steps && remainder < 1e-22) {
            return Ok((Vec::new(), 0, Vec::new()));
        }
        let mut state = Timeline {
            particles: Vec::new(),
            random: Random { seed, query: 0 },
            force_random: Random {
                seed: seed ^ 0x9e3779b9,
                query: 0,
            },
            poses,
            tint_cache: tint_input.map(|input| TintCache {
                lighting: input.lighting,
                remaining,
                inherited: input.inherited,
                inherited_rgb: None,
                own_position: None,
                own_events: input.publish.then(Vec::new),
            }),
            emission: self.emission_for(poses.named.len()),
            time: start.local_time,
            scene_step: [start.scene_time; 2],
            previous_dt: STEP,
            births: 0.0,
            emitted: 0,
            spawned: 0,
        };
        for frame in start.frame..steps {
            self.step(&mut state, frame, STEP)?;
        }
        if remainder >= 1e-22 {
            self.step(&mut state, steps, remainder)?;
        }
        let particles = state
            .particles
            .into_iter()
            .map(|particle| {
                let mut sample = particle.sample;
                if self.impact.is_some() {
                    sample.offset =
                        (Vec3::from_array(sample.offset) - poses.source.position).to_array();
                }
                sample
            })
            .collect();
        Ok((
            particles,
            steps - start.frame + u32::from(remainder >= 1e-22),
            state
                .tint_cache
                .and_then(|cache| cache.own_events)
                .unwrap_or_default(),
        ))
    }

    fn step(&self, state: &mut Timeline<'_>, frame: u32, dt: f32) -> Result<(), SampleError> {
        state.time += dt;
        let scene_time = state.scene_step[1] + dt;
        state.scene_step = [scene_time - dt, scene_time];
        if let Some(impact) = &self.impact {
            return impact.step(self, state, dt).map_err(Into::into);
        }
        self.emit(state, frame, dt)?;
        if let Some(smoke) = &self.vista_smoke {
            smoke.step(self, state, dt);
            return Ok(());
        }
        if let Some(bubble) = &self.bubble {
            bubble.step(state, dt);
            return Ok(());
        }
        if let Some(splash) = &self.splash {
            splash.step(self, state, dt);
            return Ok(());
        }
        if let Some(dust) = &self.dust
            && dust.step_smoke(self, state, dt)
        {
            return Ok(());
        }

        let sprite = self.sprite_profile();
        let is_gib = sprite == Some(SpriteProfile::BurningGib);
        let is_embers = sprite == Some(SpriteProfile::Embers);
        let movement = self
            .fire
            .as_ref()
            .map(|fire| (fire.gravity, fire.log_drag))
            .or_else(|| self.dust.as_ref().map(dust::Dust::movement));
        if let Some((gravity, log_drag)) = movement {
            let dt_ratio = (dt / state.previous_dt) * (dt * 29.999998 * log_drag).exp();
            let dt_squared = dt * dt;
            let source = state.poses.source;
            let pull_origin = if is_gib {
                source.at(state.scene_step[1]).position - source.position
            } else {
                Vec3::ZERO
            };
            let force_random = &mut state.force_random;
            for block in state.particles.chunks_mut(SIMD_LANES) {
                let accelerations = is_embers.then(|| force_random.ember_accelerations(gravity));
                for (lane, particle) in block.iter_mut().enumerate() {
                    let acceleration = if is_gib {
                        gib_acceleration(
                            (Vec3::from_array(particle.sample.offset) - pull_origin).to_array(),
                            gravity,
                        )
                    } else if let Some(accelerations) = &accelerations {
                        accelerations[lane]
                    } else {
                        [0.0, 0.0, gravity]
                    };
                    advance_position(
                        particle,
                        acceleration,
                        dt_ratio,
                        dt_squared,
                        is_gib || is_embers,
                    );
                }
            }
        }
        state.previous_dt = dt;
        let time = state.time;
        if is_embers {
            decay_embers(&mut state.particles, time);
        } else {
            state.particles.retain_mut(|particle| {
                particle.sample.age = time - particle.born;
                particle.sample.age < particle.lifetime
            });
        }
        let absolute_fade_in = sprite == Some(SpriteProfile::Small);
        let absolute_fade_out = absolute_fade_in || is_gib;
        for particle in &mut state.particles {
            let age = particle.sample.age;
            let life = age * native_math::reciprocal(particle.lifetime);
            if let Some(Oscillation::Position {
                rate, frequency, ..
            }) = particle.oscillation
            {
                oscillate_position(&mut particle.sample.offset, life, dt, rate, frequency);
            }
            if let Some(fade) = &particle.fade {
                let fade_in_age = if absolute_fade_in {
                    age
                } else {
                    life.clamp(0.0, 1.0)
                };
                let (fade_out_age, fade_end) = if absolute_fade_out {
                    (age, particle.lifetime)
                } else {
                    (life, 1.0)
                };
                let alpha_in = if is_embers {
                    None
                } else {
                    fade.alpha_in(fade_in_age, particle.initial_alpha)
                };
                let alpha_out = fade.alpha_out(fade_out_age, fade_end, particle.initial_alpha);
                let alpha = if sprite.is_some() {
                    alpha_out.or(alpha_in)
                } else {
                    alpha_in.or(alpha_out)
                };
                if let Some(alpha) = alpha {
                    particle.sample.alpha = alpha;
                }
            } else if life > 0.0 {
                let fade = spline(life, 1.0);
                particle.sample.alpha =
                    (particle.initial_alpha - particle.initial_alpha * fade).max(0.0);
            }
            if let Some(Oscillation::Alpha { rate, frequency }) = particle.oscillation
                && (0.0..1.0).contains(&life)
            {
                let phase = frequency * (EMBER_ALPHA_MULTIPLIER * time + EMBER_ALPHA_PHASE);
                let delta = rate * dt * oscillation_wave(phase);
                particle.sample.alpha = (particle.sample.alpha + delta).clamp(0.0, 1.0);
            }
            if let Some(scaling) = &self.radius_scale {
                scaling.apply(particle, life);
            }
        }
        Ok(())
    }

    fn emit(&self, state: &mut Timeline<'_>, frame: u32, dt: f32) -> Result<(), SampleError> {
        let previous_time = state.time - dt;
        let (rate, duration) = match state.emission {
            Emission::Continuous { rate, duration } => (rate, duration),
            Emission::Instantaneous { count } => {
                if state.spawned == 0 {
                    for _ in 0..count {
                        self.spawn(state, 0.0, previous_time);
                    }
                }
                return Ok(());
            }
        };

        let (start, end) = if duration > 0.0 {
            (previous_time.max(0.0), state.time.min(duration))
        } else {
            (previous_time, state.time)
        };
        let elapsed = end - start;
        if elapsed <= 0.0 {
            return Ok(());
        }
        state.births += rate * elapsed;
        let total = state.births.floor() as u32;
        let emit = (total - state.emitted) as usize;
        state.emitted = total;
        let emit = emit.min(self.capacity - state.particles.len());
        if emit != 0 {
            state.refresh_tint(frame)?;
            let interval = elapsed / emit as f32;
            let mut born = start;
            for _ in 0..emit {
                born = (born + interval).min(end);
                self.spawn(state, born, previous_time);
            }
        }
        Ok(())
    }

    fn spawn(&self, state: &mut Timeline<'_>, born: f32, step_start: f32) {
        if let Some(smoke) = &self.vista_smoke {
            smoke.spawn(self, state, born, step_start);
            return;
        }
        if let Some(bubble) = &self.bubble {
            bubble.spawn(self, state, born, step_start);
            return;
        }
        if let Some(splash) = &self.splash {
            splash.spawn(self, state, born, step_start);
            return;
        }
        if let Some(spread) = self.spread {
            spread.spawn(self, state, born, step_start);
            return;
        }
        if let Some(dust) = &self.dust {
            dust.spawn(self, state, born, step_start);
            return;
        }
        let random = &mut state.random;
        let sequence = state.spawned;
        let sprite = self.sprite_profile();
        let is_embers = sprite == Some(SpriteProfile::Embers);
        let light = state.poses.tint.rgb();
        let color = is_embers.then(|| self.sample_color(random, light));
        let (lifetime, alpha, radius, mut rotation) = if is_embers {
            (self.lifetime.at(random.next()), self.alpha.min, None, 0.0)
        } else if let Some(profile) = sprite {
            let radius = self.radius.at(random.next());
            let alpha = self.alpha.at(random.next());
            let rotation = if profile == SpriteProfile::Flameouts {
                let limit = FLAMEOUT_ROTATION_DEGREES.to_radians();
                -limit + (limit + limit) * random.next()
            } else {
                random.rotation()
            };
            let fraction = random.next();
            let lifetime = self.lifetime.at(if profile == SpriteProfile::Small {
                fraction.powf(SMALL_LIFETIME_EXPONENT)
            } else {
                fraction
            });
            (lifetime, alpha, Some(radius), rotation)
        } else {
            let lifetime = self.lifetime.at(random.next());
            let alpha = self.alpha.at(random.next());
            let radius = self.radius.at(random.next());
            (lifetime, alpha, Some(radius), 0.0)
        };
        if self.rotate_before_position {
            rotation = random.rotation();
        }
        let source = state.poses.source;
        let point = if is_embers && random.next() >= 0.5 {
            state.poses.named.first().unwrap_or(source)
        } else {
            source
        };
        let pose = point.at_birth(born, [step_start, state.time], state.scene_step);
        let xy_bias = if is_embers { EMBER_SPAWN_BIAS[0] } else { 1.0 };
        let (mut offset, direction) = random.sphere(
            self.distance,
            self.positive_z,
            sprite.is_some_and(SpriteProfile::planar_spawn),
            xy_bias,
        );
        offset = (pose.position - source.position + Vec3::from_array(offset)).to_array();
        let mut previous_offset = if let Some(fire) = &self.fire {
            let radial_speed = if fire.radial_speed.max > 0.0 {
                fire.radial_speed.at(random.next())
            } else {
                0.0
            };
            random.skip(2);
            let local_z_speed = fire.local_z_speed.at(random.next());
            let velocity = Vec3::from_array(direction) * radial_speed + pose.up * local_z_speed;
            (Vec3::from_array(offset) - velocity * state.previous_dt).to_array()
        } else {
            random.skip(3);
            offset
        };
        let radius = radius.unwrap_or_else(|| self.radius.at(random.next()));
        if matches!(
            sprite,
            Some(SpriteProfile::Small | SpriteProfile::Flameouts)
        ) {
            random.skip(1);
        }
        let color = color.unwrap_or_else(|| self.sample_color(random, light));
        if let Some(WorldOffset { min, max }) = self.world_offset {
            let delta = random.world_offset(min, max);
            for ((current, previous), delta) in
                offset.iter_mut().zip(&mut previous_offset).zip(delta)
            {
                *current += delta;
                *previous += delta;
            }
        }
        if sprite.is_none() && self.random_rotation && !self.rotate_before_position {
            rotation = random.rotation();
        }
        let fade_operators = match sprite {
            Some(SpriteProfile::BurningGib) => [3, 4],
            Some(SpriteProfile::Embers) => [1, 3],
            Some(_) => [2, 3],
            None => [4, 1],
        };
        let fade = self
            .random_fades
            .as_ref()
            .map(|fades| fades.sample(random, sequence, fade_operators));
        let oscillation = if sprite == Some(SpriteProfile::BurningGib) {
            Some(Oscillation::position_sample(random, sequence))
        } else if self.ember_alpha_oscillation {
            Some(Oscillation::alpha_sample(random, sequence))
        } else {
            None
        };
        state.particles.push(Particle {
            sample: Sample {
                offset,
                age: 0.0,
                alpha,
                radius,
                rotation,
                yaw: 0.0,
                color,
                sequence: 0,
            },
            previous_offset,
            born,
            lifetime,
            initial_radius: radius,
            initial_alpha: alpha,
            initial_color: [0.0; 3],
            fade,
            oscillation,
        });
        state.spawned += 1;
    }

    fn sample_color(&self, random: &mut Random, light: [f32; 3]) -> [u8; 3] {
        quantize_color(self.sample_color_rgb(random, light))
    }

    fn sample_color_rgb(&self, random: &mut Random, light: [f32; 3]) -> [f32; 3] {
        self.color
            .as_ref()
            .map_or([1.0; 3], |color| color.sample(random.next(), light))
    }
}

fn advance_position(
    particle: &mut Particle,
    acceleration: [f32; 3],
    dt_ratio: f32,
    dt_squared: f32,
    has_force: bool,
) {
    for ((current, previous), axis_acceleration) in particle
        .sample
        .offset
        .iter_mut()
        .zip(&mut particle.previous_offset)
        .zip(acceleration)
    {
        let displacement = (*current - *previous) * dt_ratio;
        let acceleration_delta = axis_acceleration * dt_squared;
        // The native force path adds acceleration to the position before displacement.
        let next = if has_force {
            (*current + acceleration_delta) + displacement
        } else {
            (displacement + *current) + acceleration_delta
        };
        *previous = std::mem::replace(current, next);
    }
}

impl Fire {
    fn compile(
        profile: SpriteProfile,
        animation: Option<SpriteAnimation>,
        position: &Fields<'_>,
        movement: &Fields<'_>,
        drag: f32,
    ) -> Result<Self, String> {
        for key in [
            "distance_bias",
            "speed_min",
            "speed_max",
            "speed_in_local_coordinate_system_min",
            "speed_in_local_coordinate_system_max",
        ] {
            position.require(key)?;
        }
        movement.require("gravity")?;
        if profile != SpriteProfile::Medium {
            movement.require("drag")?;
        }
        let radial_min_limit =
            if matches!(profile, SpriteProfile::BurningGib | SpriteProfile::Embers) {
                0.0
            } else {
                10.0
            };
        let radial_speed = Bounds::new(
            position.float("speed_min", 0.0..=radial_min_limit, 0.0)?,
            position.float(
                "speed_max",
                match profile {
                    SpriteProfile::Medium => 0.0..=10.0,
                    SpriteProfile::Small => 0.0..=0.0,
                    SpriteProfile::Flameouts | SpriteProfile::BurningGib => 8.0..=8.0,
                    SpriteProfile::Embers => 15.0..=15.0,
                },
                0.0,
            )?,
            position.label,
        )?;
        let (local_z_min, local_z_max) = match profile {
            SpriteProfile::BurningGib => (0.0..=0.0, 0.0..=0.0),
            SpriteProfile::Embers => (12.0..=22.0, 38.0..=48.0),
            _ => (0.0..=30.0, 0.0..=30.0),
        };
        let local_z_speed = Bounds::new(
            position.vertical("speed_in_local_coordinate_system_min", local_z_min)?,
            position.vertical("speed_in_local_coordinate_system_max", local_z_max)?,
            position.label,
        )?;
        let gravity = movement.vertical(
            "gravity",
            match profile {
                SpriteProfile::Medium => 0.0..=90.0,
                SpriteProfile::Small => 30.0..=30.0,
                SpriteProfile::Flameouts => 40.0..=40.0,
                SpriteProfile::BurningGib => 100.0..=100.0,
                SpriteProfile::Embers => 10.0..=40.0,
            },
        )?;
        Ok(Self {
            profile,
            animation,
            radial_speed,
            local_z_speed,
            gravity,
            log_drag: (1.0 - drag).ln(),
        })
    }
}

impl WorldOffset {
    fn compile_ember(offset: Fields<'_>) -> Result<Self, String> {
        let z = Bounds::new(
            offset.vertical("offset min", 24.0..=36.0)?,
            offset.vertical("offset max", 40.0..=64.0)?,
            offset.label,
        )?;
        let min = [0.0, 0.0, z.min];
        let max = [0.0, 0.0, z.max];
        validate_world_offset(offset, min, max)?;
        Ok(Self { min, max })
    }
}

fn validate_world_offset(offset: Fields<'_>, min: [f32; 3], max: [f32; 3]) -> Result<(), String> {
    use Property::{Bool, Int, Vector};

    offset.validate(
        &[],
        &[
            ("control_point_number", Int(0)),
            ("offset in local space 0/1", Bool(false)),
            ("offset max", Vector(max)),
            ("offset min", Vector(min)),
            ("offset proportional to radius 0/1", Bool(false)),
        ],
    )?;
    offset.require("offset max")?;
    offset.require("offset min")
}

fn decay_embers(particles: &mut Vec<Particle>, time: f32) {
    for particle in particles.iter_mut() {
        particle.sample.age = time - particle.born;
        let life = particle.sample.age * native_math::reciprocal(particle.lifetime);
        if let Some(fade) = &particle.fade
            && let Some(alpha) = fade.alpha_in(life.clamp(0.0, 1.0), particle.initial_alpha)
        {
            particle.sample.alpha = alpha;
        }
    }
    let mut index = 0;
    while index < particles.len() {
        if particles[index].sample.age >= particles[index].lifetime {
            particles.swap_remove(index);
        } else {
            index += 1;
        }
    }
}

fn validate_random_force(program: &Program) -> Result<(), String> {
    use Property::Vector;

    let ([force], []) = operators(program, "forces", ["random force"], [])?;
    force.validate(
        &[],
        &[
            ("min force", Vector([-EMBER_FORCE_LIMIT; 3])),
            ("max force", Vector([EMBER_FORCE_LIMIT; 3])),
        ],
    )?;
    force.require("min force")?;
    force.require("max force")
}

fn validate_pull(program: &Program) -> Result<(), String> {
    use Property::{Float, Int};

    let ([pull], []) = operators(program, "forces", ["Pull towards control point"], [])?;
    pull.validate(
        &[],
        &[
            ("amount of force", Float(GIB_PULL)),
            ("control point number", Int(0)),
            ("falloff power", Float(0.0)),
        ],
    )?;
    pull.require("amount of force")?;
    pull.require("falloff power")
}

fn gib_acceleration(offset: [f32; 3], gravity: f32) -> [f32; 3] {
    let [x, y, z] = offset;
    let length = (x * x + y * y + z * z).sqrt();
    if length > f32::EPSILON {
        let pull = native_math::reciprocal_refined(length) * -GIB_PULL;
        [x * pull, y * pull, gravity + z * pull]
    } else {
        [0.0, 0.0, gravity]
    }
}

impl Oscillation {
    fn validate_position(oscillation: &Fields<'_>) -> Result<(), String> {
        use Property::{Bool, Float, Int, Vector};

        oscillation.validate(
            &[],
            &[
                ("oscillation field", Int(0)),
                (
                    "oscillation rate min",
                    Vector([GIB_OSCILLATION_RATE.min; 3]),
                ),
                (
                    "oscillation rate max",
                    Vector([GIB_OSCILLATION_RATE.max; 3]),
                ),
                (
                    "oscillation frequency min",
                    Vector([GIB_OSCILLATION_FREQUENCY.min; 3]),
                ),
                (
                    "oscillation frequency max",
                    Vector([GIB_OSCILLATION_FREQUENCY.max; 3]),
                ),
                ("proportional 0/1", Bool(true)),
                ("start time min", Float(0.0)),
                ("start time max", Float(0.0)),
                ("end time min", Float(1.0)),
                ("end time max", Float(1.0)),
                ("start/end proportional", Bool(true)),
                ("oscillation multiplier", Float(GIB_OSCILLATION_MULTIPLIER)),
                ("oscillation start phase", Float(GIB_OSCILLATION_PHASE)),
            ],
        )?;
        for key in [
            "oscillation rate min",
            "oscillation rate max",
            "oscillation frequency min",
            "oscillation frequency max",
        ] {
            oscillation.require(key)?;
        }
        Ok(())
    }

    fn validate_alpha(oscillation: &Fields<'_>) -> Result<(), String> {
        use Property::{Bool, Float, Int};

        oscillation.validate(
            &[],
            &[
                ("oscillation field", Int(7)),
                ("oscillation rate min", Float(EMBER_ALPHA_RATE.min)),
                ("oscillation rate max", Float(EMBER_ALPHA_RATE.max)),
                (
                    "oscillation frequency min",
                    Float(EMBER_ALPHA_FREQUENCY.min),
                ),
                (
                    "oscillation frequency max",
                    Float(EMBER_ALPHA_FREQUENCY.max),
                ),
                ("proportional 0/1", Bool(false)),
                ("start time min", Float(0.0)),
                ("start time max", Float(0.0)),
                ("end time min", Float(1.0)),
                ("end time max", Float(1.0)),
                ("start/end proportional", Bool(true)),
                ("oscillation multiplier", Float(EMBER_ALPHA_MULTIPLIER)),
                ("oscillation start phase", Float(EMBER_ALPHA_PHASE)),
            ],
        )?;
        for key in [
            "oscillation rate min",
            "oscillation rate max",
            "oscillation frequency min",
            "oscillation frequency max",
            "proportional 0/1",
        ] {
            oscillation.require(key)?;
        }
        Ok(())
    }

    fn position_sample(random: &Random, particle: u32) -> Self {
        let base = 2 * OPERATOR_RANDOM_STRIDE;
        let rate = [3, 7, 9]
            .map(|axis| GIB_OSCILLATION_RATE.at(random.for_operator(particle, base + axis)));
        let frequency = [8, 12, 15]
            .map(|axis| GIB_OSCILLATION_FREQUENCY.at(random.for_operator(particle, base + axis)));
        Self::Position {
            rate,
            frequency,
            start: 0.0,
        }
    }

    fn alpha_sample(random: &Random, particle: u32) -> Self {
        let base = 4 * OPERATOR_RANDOM_STRIDE;
        Self::Alpha {
            frequency: EMBER_ALPHA_FREQUENCY.at(random.for_operator(particle, base)),
            rate: EMBER_ALPHA_RATE.at(random.for_operator(particle, base + 1)),
        }
    }
}

fn oscillate_position(
    offset: &mut [f32; 3],
    life: f32,
    dt: f32,
    rate: [f32; 3],
    frequency: [f32; 3],
) {
    if !(0.0..1.0).contains(&life) {
        return;
    }
    for (axis, current) in offset.iter_mut().enumerate() {
        let phase = frequency[axis] * GIB_OSCILLATION_MULTIPLIER * life + GIB_OSCILLATION_PHASE;
        let sine = oscillation_wave(phase);
        let rate = rate[axis];
        let delta = if axis == 2 {
            sine * rate * dt
        } else {
            rate * dt * sine
        };
        *current += delta;
    }
}

fn oscillation_wave(phase: f32) -> f32 {
    let whole_periods = (phase * 0.5).floor() * 2.0;
    let remainder = phase - whole_periods;
    let half_period = if remainder >= 1.0 { 1.0 } else { 0.0 };
    let sine = (whole_periods + half_period + (1.0 - phase)) * (remainder - half_period) * 4.0;
    if half_period != 0.0 { -sine } else { sine }
}

impl RadiusScale {
    fn compile_water(
        scaling: Fields<'_>,
        emission: Emission,
        maximum_radius: f32,
        splash_ring: bool,
    ) -> Result<Self, String> {
        let (start_range, end_max) = match emission {
            Emission::Continuous { .. } if splash_ring => (0.0..=2.0, 12.0),
            Emission::Continuous { .. } => (1.0..=2.0, 12.0),
            Emission::Instantaneous { .. } => (0.0..=1.0, 8.0),
        };
        Self::compile(scaling, maximum_radius, start_range, end_max)
    }

    fn compile(
        scaling: Fields<'_>,
        maximum_radius: f32,
        start_range: std::ops::RangeInclusive<f32>,
        end_max: f32,
    ) -> Result<Self, String> {
        Self::compile_bounded(
            scaling,
            maximum_radius,
            start_range,
            end_max,
            MAX_SCALED_WATER_RADIUS,
        )
    }

    fn compile_bounded(
        scaling: Fields<'_>,
        maximum_radius: f32,
        start_range: RangeInclusive<f32>,
        end_max: f32,
        scaled_limit: f32,
    ) -> Result<Self, String> {
        use Property::{Bool, Float};
        scaling.validate(
            &["radius_start_scale", "radius_end_scale", "scale_bias"],
            &[
                ("start_time", Float(0.0)),
                ("end_time", Float(1.0)),
                ("ease_in_and_out", Bool(false)),
            ],
        )?;
        let start = scaling.float("radius_start_scale", start_range, 1.0)?;
        let end = scaling.float("radius_end_scale", 0.125..=end_max, 1.0)?;
        if maximum_radius * start.max(end) > scaled_limit {
            return Err(format!(
                "Scaled particle radius exceeds {scaled_limit} units"
            ));
        }
        let bias = scaling.float("scale_bias", 0.125..=0.875, 0.5)?;
        let bias = (bias != 0.5).then(|| native_math::bias_parameter(bias));
        Ok(Self { start, end, bias })
    }

    fn apply(&self, particle: &mut Particle, life: f32) {
        if (0.0..1.0).contains(&life) {
            let t = life * native_math::reciprocal_refined(1.0);
            let t = self.bias.map_or(t, |bias| {
                let denominator = 1.0 + bias * (1.0 - t);
                t * native_math::reciprocal_refined(denominator)
            });
            let scale = self.start + (self.end - self.start) * t;
            particle.sample.radius = particle.initial_radius * scale;
        }
    }
}

impl Emission {
    fn pre_decay_peak(self, lifetime: Bounds) -> usize {
        match self {
            Self::Continuous { rate, duration } => {
                let pre_decay_peak = (rate * lifetime.min.max(lifetime.max)).ceil() as usize + 1;
                if duration > 0.0 {
                    pre_decay_peak.min((rate * duration).ceil() as usize)
                } else {
                    pre_decay_peak
                }
            }
            Self::Instantaneous { count } => count,
        }
    }

    fn compile(
        program: &Program,
        sprite: Option<SpriteProfile>,
        surface_burst: bool,
    ) -> Result<Self, String> {
        use Property::{Float, Int};

        let [operator] = program
            .functions
            .get("emitters")
            .map(Vec::as_slice)
            .unwrap_or(&[])
        else {
            return Err("Particle preview requires exactly one emitter".into());
        };
        let emitter = Fields::operator(operator);
        match operator.name.as_str() {
            "emit_continuously" if !surface_burst => {
                let is_embers = sprite == Some(SpriteProfile::Embers);
                validate_continuous(&emitter, is_embers)?;
                let max_duration = if sprite.is_none() {
                    MAX_FINITE_WATER_DURATION
                } else {
                    0.0
                };
                let duration = emitter.float("emission_duration", 0.0..=max_duration, 0.0)?;
                let rate = emitter.float(
                    "emission_rate",
                    match sprite {
                        Some(SpriteProfile::Small) => 12.0..=12.0,
                        Some(SpriteProfile::Flameouts) => 7.0..=7.0,
                        Some(SpriteProfile::BurningGib) => 3.0..=3.0,
                        Some(SpriteProfile::Embers) => 3.0..=8.0,
                        None if duration > 0.0 => 0.0..=MAX_FINITE_WATER_RATE,
                        _ => 0.0..=MAX_RATE,
                    },
                    100.0,
                )?;
                if rate == 0.0 {
                    return Err(
                        "Particle preview requires a positive continuous emission rate".into(),
                    );
                }
                Ok(Self::Continuous { rate, duration })
            }
            "emit_instantaneously" => {
                let count = if surface_burst {
                    SURFACE_SPLASH_PARTICLES
                } else {
                    1
                };
                emitter.validate(
                    &[],
                    &[
                        ("emission_start_time", Float(0.0)),
                        ("num_to_emit", Int(count as i32)),
                        ("num_to_emit_minimum", Int(-1)),
                        ("maximum emission per frame", Int(100)),
                        ("emission count scale control point", Int(-1)),
                        ("emission count scale control point field", Int(0)),
                    ],
                )?;
                emitter.require("num_to_emit")?;
                emitter.require("maximum emission per frame")?;
                Ok(Self::Instantaneous { count })
            }
            _ => Err(format!(
                "Particle preview excludes emitter {}",
                operator.name
            )),
        }
    }
}

fn validate_continuous(emitter: &Fields<'_>, scale_to_control_points: bool) -> Result<(), String> {
    use Property::{Bool, Float, Int};
    let scale = if scale_to_control_points { 1.0 } else { 0.0 };
    emitter.validate(
        &["emission_rate", "emission_duration"],
        &[
            ("emission_start_time", Float(0.0)),
            ("scale emission to used control points", Float(scale)),
            ("use parent particles for emission scaling", Bool(false)),
            ("emission count scale control point", Int(-1)),
            ("emission count scale control point field", Int(0)),
            ("emit particles for killed parent particles", Bool(false)),
        ],
    )?;
    if scale_to_control_points {
        emitter.require("scale emission to used control points")?;
    }
    Ok(())
}

fn alpha_bounds(alpha: Fields<'_>) -> Result<Bounds, String> {
    alpha.validate(
        &["alpha_min", "alpha_max"],
        &[("alpha_random_exponent", Property::Float(1.0))],
    )?;
    Ok(Bounds::new(
        alpha.integer("alpha_min", 0..=255, 255)? as f32,
        alpha.integer("alpha_max", 0..=255, 255)? as f32,
        alpha.label,
    )?
    .normalized_byte())
}

fn fade_out_bounds(fade: Fields<'_>, proportional: bool) -> Result<Bounds, String> {
    use Property::{Bool, Float};
    fade.validate(
        &[FADE_OUT_MIN, FADE_OUT_MAX],
        &[
            ("fade out time exponent", Float(1.0)),
            ("proportional 0/1", Bool(proportional)),
            ("ease in and out", Bool(true)),
            ("fade bias", Float(0.5)),
        ],
    )?;
    if !proportional {
        fade.require("proportional 0/1")?;
    }
    fade.fade_duration(FADE_OUT_MIN, FADE_OUT_MAX)
}

fn spline(age: f32, duration: f32) -> f32 {
    let t = (age * native_math::reciprocal(duration)).clamp(0.0, 1.0);
    (t * t) * (3.0 - 2.0 * t)
}

impl ColorRandom {
    fn compile(color: Fields<'_>, sprite: Option<SpriteProfile>) -> Result<Self, String> {
        use Property::Color;

        Self::validate_fields(&color)?;
        color.require("tint_perc")?;
        let palette = match sprite {
            Some(SpriteProfile::Small) => Some(([150, 150, 150, 255], [255; 4])),
            Some(SpriteProfile::Embers) => Some(([169, 16, 16, 255], [238, 204, 18, 255])),
            _ => None,
        };
        let tint_max = if palette.is_some() { 0.0 } else { 1.0 };
        let tint = color.float("tint_perc", 0.0..=tint_max, 0.0)?;
        if let Some((first, second)) = palette
            && (!matches!(color.values.get("color1"), Some(Color(value)) if *value == first)
                || !matches!(color.values.get("color2"), Some(Color(value)) if *value == second))
        {
            return Err("Particle Color Random requires the stock SpriteCard colors".into());
        }
        Ok(Self::from_endpoints(
            color.rgb("color1")?,
            color.rgb("color2")?,
            tint,
        ))
    }

    fn compile_spread(color: Fields<'_>) -> Result<Self, String> {
        Self::validate_fields(&color)?;
        let tint = color.float("tint_perc", 0.0..=0.0, 0.0)?;
        let endpoint = |key| {
            if color.values.contains_key(key) {
                color.rgb(key)
            } else {
                Ok([1.0; 3])
            }
        };
        Ok(Self::from_endpoints(
            endpoint("color1")?,
            endpoint("color2")?,
            tint,
        ))
    }

    fn validate_fields(color: &Fields<'_>) -> Result<(), String> {
        use Property::{Color, Float, Int};
        color.validate(
            &["color1", "color2", "tint_perc"],
            &[
                ("tint control point", Int(0)),
                ("tint clamp min", Color([0; 4])),
                ("tint clamp max", Color([255; 4])),
                (
                    "tint update movement threshold",
                    Float(TINT_UPDATE_DISTANCE),
                ),
            ],
        )
    }

    fn from_endpoints(color: [f32; 3], second: [f32; 3], tint: f32) -> Self {
        let color_delta = std::array::from_fn(|axis| second[axis] - color[axis]);
        Self {
            color,
            color_delta,
            tint,
        }
    }

    fn sample(&self, fraction: f32, light: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|axis| {
            let rgb = self.color[axis] + self.color_delta[axis] * fraction;
            rgb + (light[axis] - rgb) * self.tint
        })
    }
}

fn quantize_color(rgb: [f32; 3]) -> [u8; 3] {
    rgb.map(|channel| (channel * 255.0).round_ties_even() as u8)
}

impl RandomFades {
    fn compile(
        fade_in: Fields<'_>,
        fade_out: Bounds,
        sprite: Option<SpriteProfile>,
        allow_fixed_fade_in: bool,
    ) -> Result<Self, String> {
        use Property::{Bool, Float};
        let proportional = sprite != Some(SpriteProfile::Small);
        fade_in.validate(
            &["fade in time min", "fade in time max"],
            &[
                ("fade in time exponent", Float(1.0)),
                ("proportional 0/1", Bool(proportional)),
                ("fade in curve exponent", Float(0.0)),
            ],
        )?;
        if !proportional {
            fade_in.require("proportional 0/1")?;
        }
        let fade_in = fade_in.fade_duration("fade in time min", "fade in time max")?;
        let flameouts = sprite == Some(SpriteProfile::Flameouts);
        let gib = sprite == Some(SpriteProfile::BurningGib);
        let embers = sprite == Some(SpriteProfile::Embers);
        if flameouts && (fade_out.min != 0.25 || fade_out.max != 0.25) {
            return Err("Flameout fade-out must span the last quarter of its lifetime".into());
        }
        if gib && (fade_in.min != 0.125 || fade_in.max != 0.125) {
            return Err("Burning gib fade-in must span the first eighth of its lifetime".into());
        }
        if embers
            && (fade_in.min != 0.25
                || fade_in.max != 0.25
                || fade_out.min != 0.25
                || fade_out.max != 0.25)
        {
            return Err("Ember fades must each span a quarter of the particle lifetime".into());
        }
        if (!gib && !embers && !allow_fixed_fade_in && fade_in.min == fade_in.max)
            || (!flameouts && !embers && fade_out.min == fade_out.max)
        {
            return Err("Particle random fades require nonconstant durations".into());
        }
        Ok(Self { fade_in, fade_out })
    }

    fn sample(&self, random: &Random, sequence: u32, [fade_in, fade_out]: [u32; 2]) -> Fade {
        Fade {
            fade_in: self
                .fade_in
                .at(random.for_operator(sequence, fade_in * OPERATOR_RANDOM_STRIDE)),
            fade_out: self
                .fade_out
                .at(random.for_operator(sequence, fade_out * OPERATOR_RANDOM_STRIDE)),
        }
    }
}

impl Fade {
    fn alpha_in(&self, age: f32, initial_alpha: f32) -> Option<f32> {
        (age < self.fade_in).then(|| initial_alpha * spline(age, self.fade_in))
    }

    fn alpha_out(&self, age: f32, end: f32, initial_alpha: f32) -> Option<f32> {
        let fade_start = end - self.fade_out;
        (age > fade_start).then(|| {
            let progress = spline(age - fade_start, self.fade_out);
            (initial_alpha - initial_alpha * progress).max(0.0)
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TimelineStart {
    initial_local_time: f32,
    local_time: f32,
    scene_time: f32,
    frame: u32,
}

impl TimelineStart {
    pub(super) fn control_point_bounds(self, seconds: f32, active_steps: u32) -> bool {
        if self.initial_local_time < 0.0 {
            active_steps >= 2
        } else {
            seconds > 2.0 * STEP
        }
    }

    pub(super) fn child(self, delay: f32) -> Self {
        let initial_local_time = self.initial_local_time - delay;
        let mut start = Self {
            initial_local_time,
            local_time: initial_local_time,
            scene_time: self.scene_time,
            frame: self.frame,
        };
        // Children receive their first step when their parent first runs its operators.
        while start.local_time < 0.0 && start.frame <= MAX_STEPS {
            start.local_time += STEP;
            start.scene_time += STEP;
            start.frame += 1;
        }
        start
    }
}

struct Timeline<'a> {
    particles: Vec<Particle>,
    random: Random,
    force_random: Random,
    poses: SourcePoses<'a>,
    tint_cache: Option<TintCache<'a>>,
    emission: Emission,
    time: f32,
    scene_step: [f32; 2],
    previous_dt: f32,
    births: f32,
    emitted: u32,
    spawned: u32,
}

struct TintCache<'a> {
    lighting: &'a TimelineTint,
    remaining: &'a mut usize,
    inherited: &'a [TintEvent],
    inherited_rgb: Option<TintRgb>,
    own_position: Option<Vec3>,
    own_events: Option<Vec<TintEvent>>,
}

impl Timeline<'_> {
    fn refresh_tint(&mut self, frame: u32) -> Result<(), SampleError> {
        let Some(cache) = &mut self.tint_cache else {
            return Ok(());
        };
        while let Some((event, future)) = cache.inherited.split_first()
            && event.frame <= frame
        {
            cache.inherited_rgb = Some(event.rgb);
            cache.inherited = future;
        }
        if let Some(rgb) = cache.inherited_rgb {
            self.poses.tint = rgb;
            return Ok(());
        }
        // Color Random samples CP0 at the end of the current simulation step.
        let scene_time = self.scene_step[1];
        let position = self.poses.source.at(scene_time).position;
        if cache
            .own_position
            .is_some_and(|previous| previous.distance(position) < TINT_UPDATE_DISTANCE)
        {
            return Ok(());
        }
        let rgb = cache
            .lighting
            .sample(position, scene_time, cache.remaining)?;
        self.poses.tint = rgb;
        cache.own_position = Some(position);
        if let Some(events) = &mut cache.own_events {
            if events.len() == MAX_STEPS as usize {
                return Err(SampleError::Lighting(
                    "Particle preview exceeds its per-collection tint event budget".into(),
                ));
            }
            events.push(TintEvent { frame, rgb });
        }
        Ok(())
    }
}

struct Random {
    seed: u32,
    query: u32,
}

impl Random {
    fn at(&self, relative: u32) -> f32 {
        Self::value(self.seed.wrapping_add(self.query).wrapping_add(relative))
    }

    fn for_operator(&self, sequence: u32, offset: u32) -> f32 {
        let particle_id = self.seed.wrapping_add(sequence);
        Self::value(self.seed.wrapping_add(particle_id).wrapping_add(offset))
    }

    fn value(index: u32) -> f32 {
        const BINS: u32 = 4096;
        const MASK: u32 = BINS - 1;
        let mut index = index & MASK;
        index = (index ^ (index >> 5)).wrapping_mul(0xaad) & MASK;
        index = (index ^ (index >> 7)).wrapping_mul(0xd97) & MASK;
        let bin = index ^ (index >> 5);
        let millionths = (bin * 1_000_000 + BINS / 2) / BINS;
        (f64::from(millionths) / 1_000_000.0) as f32
    }

    fn next(&mut self) -> f32 {
        let value = self.at(0);
        self.skip(1);
        value
    }

    fn skip(&mut self, samples: u32) {
        self.query = self.query.wrapping_add(samples);
    }

    fn rotation(&mut self) -> f32 {
        self.next() * std::f32::consts::TAU
    }

    fn sphere(
        &mut self,
        distance: Bounds,
        positive_z: bool,
        planar: bool,
        xy_bias: f32,
    ) -> ([f32; 3], [f32; 3]) {
        let polar = (1.0 - 2.0 * (self.at(0) * 0.9999 + 0.0001)).acos();
        let azimuth = (f64::from(self.at(1) * 0.9999 + 0.0001) * std::f64::consts::TAU) as f32;
        let radius = (self.at(2) * 0.9999 + 0.0001).cbrt();
        self.skip(1);
        let (sin_polar, cos_polar) = polar.sin_cos();
        let (sin_azimuth, cos_azimuth) = azimuth.sin_cos();
        let xy = radius * sin_polar;
        let [x, y, mut z] = [
            xy * cos_azimuth * xy_bias,
            xy * sin_azimuth * xy_bias,
            radius * cos_polar,
        ];
        if planar {
            z = 0.0;
        } else if positive_z {
            z = z.abs();
        }
        let length_squared = (z * z + 1e-10) + x * x + y * y;
        let direction_scale = native_math::inverse_sqrt_refined(length_squared);
        let distance = distance.at(radius);
        let direction = [
            x * direction_scale,
            y * direction_scale,
            z * direction_scale,
        ];
        (
            [
                direction[0] * distance,
                direction[1] * distance,
                distance * z * direction_scale,
            ],
            direction,
        )
    }

    fn world_offset(&mut self, min: [f32; 3], max: [f32; 3]) -> [f32; 3] {
        let offset = std::array::from_fn(|axis| {
            min[axis] + (max[axis] - min[axis]) * self.at(self.seed.wrapping_add(axis as u32))
        });
        self.skip(1);
        offset
    }

    fn ember_accelerations(&mut self, gravity: f32) -> [[f32; 3]; SIMD_LANES] {
        let gravity = [0.0, 0.0, gravity];
        let accelerations = std::array::from_fn(|lane| {
            std::array::from_fn(|axis| {
                let index = (axis * SIMD_LANES + lane) as u32;
                self.at(index) * (2.0 * EMBER_FORCE_LIMIT) + gravity[axis] - EMBER_FORCE_LIMIT
            })
        });
        self.skip((3 * SIMD_LANES) as u32);
        accelerations
    }
}

fn sphere(
    position: &Fields<'_>,
    sprite: Option<SpriteProfile>,
    splash_ring: bool,
) -> Result<(Bounds, bool), String> {
    use Property::Vector;

    let is_embers = sprite == Some(SpriteProfile::Embers);
    let bias = if is_embers {
        EMBER_SPAWN_BIAS
    } else if splash_ring || sprite.is_some_and(SpriteProfile::planar_spawn) {
        [1.0, 1.0, 0.0]
    } else {
        [1.0; 3]
    };
    validate_sphere(position, bias, is_embers)?;
    if sprite.is_none() {
        position.float("speed_min", 0.0..=0.0, 0.0)?;
        position.float("speed_max", 0.0..=0.0, 0.0)?;
        position.vertical("speed_in_local_coordinate_system_min", 0.0..=0.0)?;
        position.vertical("speed_in_local_coordinate_system_max", 0.0..=0.0)?;
    }
    let positive_z = match position.values.get("distance_bias_absolute_value") {
        None | Some(Vector([0.0, 0.0, 0.0])) if !is_embers => false,
        Some(Vector([0.0, 0.0, 1.0])) if is_embers || sprite.is_none() => true,
        _ if is_embers => return Err("Ember sphere requires a positive Z bias".into()),
        _ => return Err("Position Within Sphere Random supports a Z-only absolute bias".into()),
    };
    let max_distance = match sprite {
        Some(SpriteProfile::Small | SpriteProfile::Flameouts) => 0.0,
        Some(SpriteProfile::BurningGib) => 1.0,
        _ if splash_ring => 0.0,
        _ => 128.0,
    };
    let (min_range, max_range) = if is_embers {
        (4.0..=32.0, 8.0..=48.0)
    } else {
        (0.0..=max_distance, 0.0..=max_distance)
    };
    let distance = Bounds::new(
        position.float("distance_min", min_range, 0.0)?,
        position.float("distance_max", max_range, 0.0)?,
        position.label,
    )?;
    Ok((distance, positive_z))
}

fn validate_sphere(
    position: &Fields<'_>,
    bias: [f32; 3],
    distribute_to_control_points: bool,
) -> Result<(), String> {
    use Property::{Bool, Float, Int, Vector};
    position.validate(
        &[
            "distance_min",
            "distance_max",
            "distance_bias_absolute_value",
            "speed_min",
            "speed_max",
            "speed_in_local_coordinate_system_min",
            "speed_in_local_coordinate_system_max",
        ],
        &[
            ("control_point_number", Int(0)),
            ("create in model", Int(0)),
            ("bias in local system", Bool(false)),
            ("distance_bias", Vector(bias)),
            (
                "randomly distribute to highest supplied control point",
                Bool(distribute_to_control_points),
            ),
            ("randomly distribution growth time", Float(0.0)),
            ("speed_random_exponent", Float(1.0)),
        ],
    )?;
    if distribute_to_control_points {
        position.require("randomly distribute to highest supplied control point")?;
    }
    Ok(())
}

fn validate_renderer(
    renderer: &Fields<'_>,
    orientation: i32,
    animation_rate: f32,
    fit_lifetime: bool,
    use_fps: bool,
) -> Result<(), String> {
    validate_renderer_with_secondary(
        renderer,
        orientation,
        animation_rate,
        fit_lifetime,
        use_fps,
        0.0,
    )
}

fn validate_renderer_with_secondary(
    renderer: &Fields<'_>,
    orientation: i32,
    animation_rate: f32,
    fit_lifetime: bool,
    use_fps: bool,
    secondary_rate: f32,
) -> Result<(), String> {
    use Property::{Bool, Float, Int};
    renderer.validate(
        &[],
        &[
            ("orientation_type", Int(orientation)),
            ("orientation control point", Int(-1)),
            ("animation rate", Float(animation_rate)),
            ("second sequence animation rate", Float(secondary_rate)),
            ("animation_fit_lifetime", Bool(fit_lifetime)),
            ("use animation rate as fps", Bool(use_fps)),
            ("visibility proxy input control point number", Int(-1)),
            ("visibility proxy radius", Float(1.0)),
            ("visibility input minimum", Float(0.0)),
            ("visibility input maximum", Float(1.0)),
            ("visibility alpha scale minimum", Float(0.0)),
            ("visibility alpha scale maximum", Float(1.0)),
            ("visibility radius scale minimum", Float(1.0)),
            ("visibility radius scale maximum", Float(1.0)),
        ],
    )
}

fn has_initializer_order(program: &Program, names: &[&str], trailing: &[&str]) -> bool {
    program
        .functions
        .get("initializers")
        .is_some_and(|entries| {
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .eq(names.iter().chain(trailing).copied())
        })
}

fn operators<'a, const N: usize, const T: usize>(
    program: &'a Program,
    group: &str,
    names: [&str; N],
    optional: [&str; T],
) -> Result<([Fields<'a>; N], [Option<Fields<'a>>; T]), String> {
    let entries = program
        .functions
        .get(group)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let (entries, trailing) = entries
        .split_at_checked(N)
        .filter(|(_, trailing)| trailing.len() <= T)
        .ok_or_else(|| format!("Particle preview has an unsupported number of {group}"))?;
    let entries: &[Operator; N] = entries.try_into().expect("split at base operator count");
    if entries
        .iter()
        .zip(names)
        .any(|(entry, name)| entry.name != name)
    {
        return Err(format!(
            "Particle preview requires {group} in this order: {}",
            names.join(", ")
        ));
    }
    if trailing
        .iter()
        .zip(optional)
        .any(|(entry, name)| entry.name != name)
    {
        return Err(format!("Particle preview has unsupported trailing {group}"));
    }
    Ok((
        entries.each_ref().map(Fields::operator),
        std::array::from_fn(|index| trailing.get(index).map(Fields::operator)),
    ))
}

const FADE_PARAMETERS: &[&str] = &[
    "operator end fadein",
    "operator end fadeout",
    "operator fade oscillate",
    "operator start fadein",
    "operator start fadeout",
];

struct Fields<'a> {
    label: &'a str,
    values: &'a Properties,
    operator: bool,
}

impl<'a> Fields<'a> {
    fn definition(program: &'a Program) -> Self {
        Self {
            label: &program.name,
            values: &program.properties,
            operator: false,
        }
    }

    fn operator(operator: &'a Operator) -> Self {
        Self {
            label: &operator.name,
            values: &operator.properties,
            operator: true,
        }
    }

    fn require(&self, key: &str) -> Result<(), String> {
        if !self.values.contains_key(key) {
            return Err(format!("{} requires an explicit {key}", self.label));
        }
        Ok(())
    }

    fn fade_duration(&self, min: &str, max: &str) -> Result<Bounds, String> {
        self.require(min)?;
        self.require(max)?;
        Bounds::new(
            self.float(min, 0.01..=1.0, 0.25)?,
            self.float(max, 0.01..=1.0, 0.25)?,
            self.label,
        )
    }

    fn rgb(&self, key: &str) -> Result<[f32; 3], String> {
        let Some(Property::Color([red, green, blue, 255])) = self.values.get(key) else {
            return Err(format!("{} requires an opaque {key} color", self.label));
        };
        Ok([*red, *green, *blue].map(|byte| f32::from(byte) * NORMALIZE_BYTE))
    }

    fn validate(&self, variable: &[&str], fixed: &[(&str, Property)]) -> Result<(), String> {
        for (key, value) in self.values {
            if let Some((_, expected)) = fixed.iter().find(|(name, _)| name == &key.as_str()) {
                if same_property(value, expected) {
                    continue;
                }
            } else if variable.contains(&key.as_str())
                || self.operator
                    && FADE_PARAMETERS.contains(&key.as_str())
                    && matches!(value, Property::Float(0.0))
            {
                continue;
            }
            return Err(format!("{} has unsupported parameter {key}", self.label));
        }
        Ok(())
    }

    fn float(
        &self,
        key: &str,
        range: std::ops::RangeInclusive<f32>,
        default: f32,
    ) -> Result<f32, String> {
        let value = match self.values.get(key) {
            Some(Property::Float(value)) => *value,
            None => default,
            _ => return Err(format!("{} requires a float {key}", self.label)),
        };
        if !range.contains(&value) || value.is_subnormal() {
            return Err(format!(
                "{} requires {key} in {}..={}",
                self.label,
                range.start(),
                range.end()
            ));
        }
        Ok(value)
    }

    fn vertical(&self, key: &str, range: std::ops::RangeInclusive<f32>) -> Result<f32, String> {
        let z = match self.values.get(key) {
            None => 0.0,
            Some(Property::Vector([0.0, 0.0, z])) => *z,
            _ => return Err(format!("{} requires a Z-only vector for {key}", self.label)),
        };
        if !range.contains(&z) || z.is_subnormal() {
            return Err(format!(
                "{} requires {key} Z in {}..={}",
                self.label,
                range.start(),
                range.end()
            ));
        }
        Ok(z)
    }

    fn integer(
        &self,
        key: &str,
        range: std::ops::RangeInclusive<i32>,
        default: i32,
    ) -> Result<i32, String> {
        let value = match self.values.get(key) {
            Some(Property::Int(value)) => *value,
            None => default,
            _ => return Err(format!("{} requires an integer {key}", self.label)),
        };
        if !range.contains(&value) {
            return Err(format!(
                "{} requires {key} in {}..={}",
                self.label,
                range.start(),
                range.end()
            ));
        }
        Ok(value)
    }

    fn material(&self) -> Result<String, String> {
        let Some(Property::Text(name)) = self.values.get("material") else {
            return Err("Particle preview requires an explicit mounted material".into());
        };
        let normalized =
            asset_relative(name).map_err(|error| format!("Particle material: {error}"))?;
        let stem = normalized.strip_prefix("materials/").unwrap_or(&normalized);
        let stem = stem.strip_suffix(".vmt").unwrap_or(stem);
        if stem.is_empty()
            || normalized.len() > 240
            || !stem
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'-'))
        {
            return Err("Particle preview requires a canonical mounted material path".into());
        }
        Ok(material_path(&normalized))
    }
}

fn same_property(actual: &Property, expected: &Property) -> bool {
    match (actual, expected) {
        (Property::Float(a), Property::Float(b)) => a == b,
        (Property::Int(a), Property::Int(b)) => a == b,
        (Property::Bool(a), Property::Bool(b)) => a == b,
        (Property::Text(a), Property::Text(b)) => a == b,
        (Property::Color(a), Property::Color(b)) => a == b,
        (Property::Vector(a), Property::Vector(b)) => a == b,
        _ => false,
    }
}

mod native_math {
    #[cfg(target_arch = "x86_64")]
    pub(super) fn reciprocal(value: f32) -> f32 {
        use core::arch::x86_64::{_mm_cvtss_f32, _mm_rcp_ss, _mm_set_ss};
        // SSE is guaranteed by x86-64, and each intrinsic operates on a scalar lane.
        unsafe { _mm_cvtss_f32(_mm_rcp_ss(_mm_set_ss(value))) }
    }

    #[cfg(not(target_arch = "x86_64"))]
    pub(super) fn reciprocal(_: f32) -> f32 {
        unreachable!("Particle preview requires x86-64");
    }

    pub(super) fn reciprocal_refined(value: f32) -> f32 {
        let estimate = reciprocal(value);
        (estimate + estimate) - ((value * estimate) * estimate)
    }

    pub(super) fn bias_parameter(value: f32) -> f32 {
        let estimate = reciprocal(value);
        (estimate + estimate) - ((value * estimate) * estimate + 2.0)
    }

    pub(super) fn inverse_sqrt_refined(value: f32) -> f32 {
        let estimate = inverse_sqrt_estimate(value);
        (estimate * (3.0 - estimate * estimate * value)) * 0.5
    }

    #[cfg(target_arch = "x86_64")]
    pub(super) fn inverse_sqrt_estimate(value: f32) -> f32 {
        use core::arch::x86_64::{_mm_cvtss_f32, _mm_rsqrt_ss, _mm_set_ss};
        // SSE is guaranteed by x86-64, and each intrinsic operates on a scalar lane.
        unsafe { _mm_cvtss_f32(_mm_rsqrt_ss(_mm_set_ss(value))) }
    }

    #[cfg(not(target_arch = "x86_64"))]
    pub(super) fn inverse_sqrt_estimate(_: f32) -> f32 {
        unreachable!("Particle preview requires x86-64");
    }
}
