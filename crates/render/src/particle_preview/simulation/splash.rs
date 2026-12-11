use glam::Vec3;
use source_formats::particle::Property::{Bool, Float, Int, Vector};
use std::ops::RangeInclusive;

use super::super::appearance::VERTICAL_SEQUENCE_FRAMES;
use super::noise::{self, VelocityNoise};
use super::{
    Bounds, ColorRandom, Emission, Fade, Fields, OPERATOR_RANDOM_STRIDE, Particle, Program,
    RadiusScale, RandomFades, Sample, Simulation, Timeline, alpha_bounds, fade_out_bounds,
    has_initializer_order, native_math, operators, validate_continuous, validate_renderer,
    validate_sphere,
};

const VERTICAL_FPS_RANGE: RangeInclusive<f32> = 24.0..=40.0;
const MAX_VERTICAL_EMISSION_RATE: f32 = 12.0;
const VERTICAL_RADIUS_EXPONENT: f32 = 1.25;
const VERTICAL_YAW_LIMIT: f32 = 180.0;
const VERTICAL_ROLL: f32 = 8.0;
const VERTICAL_TIME_SCALE: f32 = 3.0;
const VERTICAL_FADE: f32 = 0.125;
const VERTICAL_DRAG: f32 = 0.005;
const DROPLET_CAPACITY: usize = 120;
const DROPLET_GRAVITY: f32 = -400.0;
const DROPLET_LOCAL_Z: Bounds = Bounds {
    min: 50.0,
    max: 20.0,
};
const DROPLET_NOISE: VelocityNoise = VelocityNoise {
    min: [-30.0, -30.0, 35.0],
    max: [30.0, 30.0, 75.0],
    spatial_scale: 0.01,
    time_scale: 30.0,
};
const DROPLET_INITIALIZERS: [&str; 8] = [
    "Color Random",
    "Lifetime Random",
    "Alpha Random",
    "Radius Random",
    "Rotation Random",
    "Position Within Sphere Random",
    "Velocity Noise",
    "Sequence Random",
];

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Vertical,
    Droplets,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Splash {
    Vertical {
        animation_rate: f32,
        yaw: Option<Bounds>,
    },
    Droplets {
        radial_speed: Bounds,
    },
}

struct Initializers {
    profile: Splash,
    color: ColorRandom,
    lifetime: Bounds,
    alpha: Bounds,
    radius: Bounds,
    distance: Bounds,
}

impl Kind {
    pub(super) fn classify(program: &Program, renderer: &Fields<'_>) -> Option<Self> {
        match renderer.values.get("orientation_type") {
            Some(Int(1)) => Some(Self::Vertical),
            Some(Int(0)) if has_initializer_order(program, &DROPLET_INITIALIZERS, &[]) => {
                Some(Self::Droplets)
            }
            _ => None,
        }
    }

    pub(super) fn compile(
        self,
        program: &Program,
        renderer: Fields<'_>,
        material: String,
        capacity: usize,
        max_draw_distance_squared: f32,
    ) -> Result<Simulation, String> {
        let (initializers, emission, radius_scale, fade_out, capacity) = match self {
            Self::Vertical => {
                renderer.require("animation rate")?;
                let animation_rate = renderer.float("animation rate", VERTICAL_FPS_RANGE, 0.0)?;
                validate_renderer(&renderer, 1, animation_rate, false, true)?;
                renderer.require("use animation rate as fps")?;
                let emission = continuous(program, f32::MIN_POSITIVE..=MAX_VERTICAL_EMISSION_RATE)?;
                let initializers = Initializers::vertical(program, animation_rate)?;
                let ([decay, fade_out, movement], []) = operators(
                    program,
                    "operators",
                    ["Lifespan Decay", "Alpha Fade Out Random", "Movement Basic"],
                    [],
                )?;
                decay.validate(&[], &[])?;
                validate_movement(movement, 0.0, VERTICAL_DRAG)?;
                let fade_out = fade_out_bounds(fade_out, true)?;
                if fade_out.min != VERTICAL_FADE || fade_out.max != VERTICAL_FADE {
                    return Err("Vertical splash requires the stock fade duration".into());
                }
                if capacity < emission.pre_decay_peak(initializers.lifetime) {
                    return Err("Vertical splash exceeds the active particle preview budget".into());
                }
                (initializers, emission, None, fade_out, capacity)
            }
            Self::Droplets => {
                validate_renderer(&renderer, 0, 0.1, false, false)?;
                if capacity != DROPLET_CAPACITY {
                    return Err(format!(
                        "Splash droplets require an authored limit of {DROPLET_CAPACITY} particles"
                    ));
                }
                let emission = continuous(program, 500.0..=500.0)?;
                let initializers = Initializers::droplets(program)?;
                let ([decay, fade_out, movement, radius_scale], []) = operators(
                    program,
                    "operators",
                    [
                        "Lifespan Decay",
                        "Alpha Fade Out Random",
                        "Movement Basic",
                        "Radius Scale",
                    ],
                    [],
                )?;
                decay.validate(&[], &[])?;
                validate_movement(movement, DROPLET_GRAVITY, 0.0)?;
                let fade_out = fade_out_bounds(fade_out, true)?;
                let radius_scale =
                    RadiusScale::compile(radius_scale, initializers.radius.max, 3.0..=3.0, 1.5)?;
                (
                    initializers,
                    emission,
                    Some(radius_scale),
                    fade_out,
                    capacity,
                )
            }
        };
        Ok(Simulation {
            material,
            emission,
            max_draw_distance_squared,
            capacity,
            lifetime: initializers.lifetime,
            alpha: initializers.alpha,
            radius: initializers.radius,
            distance: initializers.distance,
            positive_z: matches!(self, Self::Droplets),
            radius_scale,
            color: Some(initializers.color),
            random_rotation: false,
            rotate_before_position: false,
            random_fades: Some(RandomFades {
                fade_in: Bounds { min: 0.0, max: 0.0 },
                fade_out,
            }),
            fire: None,
            world_offset: None,
            ember_alpha_oscillation: false,
            splash: Some(initializers.profile),
            spread: None,
            dust: None,
            impact: None,
            vista_smoke: None,
            bubble: None,
        })
    }
}

impl Initializers {
    fn vertical(program: &Program, animation_rate: f32) -> Result<Self, String> {
        let ([color, alpha, radius, position, offset, lifetime, noise], [yaw]) = operators(
            program,
            "initializers",
            [
                "Color Random",
                "Alpha Random",
                "Radius Random",
                "Position Within Sphere Random",
                "Position Modify Offset Random",
                "lifetime from sequence",
                "Remap Noise to Scalar",
            ],
            ["Rotation Yaw Random"],
        )?;
        offset.validate(
            &[],
            &[
                ("control_point_number", Int(0)),
                ("offset min", Vector([0.0, 0.0, 1.0])),
                ("offset max", Vector([0.0, 0.0, 1.0])),
                ("offset in local space 0/1", Bool(false)),
                ("offset proportional to radius 0/1", Bool(true)),
            ],
        )?;
        offset.require("offset min")?;
        offset.require("offset max")?;
        offset.require("offset proportional to radius 0/1")?;
        lifetime.validate(&["frames per second"], &[])?;
        lifetime.require("frames per second")?;
        let lifetime = f32::from(VERTICAL_SEQUENCE_FRAMES)
            / lifetime.float("frames per second", VERTICAL_FPS_RANGE, 0.0)?;
        noise.validate(
            &[],
            &[
                ("time noise coordinate scale", Float(VERTICAL_TIME_SCALE)),
                ("spatial noise coordinate scale", Float(1.0)),
                ("output field", Int(4)),
                ("time coordinate offset", Float(0.0)),
                ("spatial coordinate offset", Vector([0.0; 3])),
                ("absolute value", Bool(false)),
                ("invert absolute value", Bool(false)),
                ("output minimum", Float(-VERTICAL_ROLL)),
                ("output maximum", Float(VERTICAL_ROLL)),
                ("world time noise coordinate scale", Float(0.0)),
            ],
        )?;
        for key in [
            "time noise coordinate scale",
            "spatial noise coordinate scale",
            "output field",
            "output minimum",
            "output maximum",
        ] {
            noise.require(key)?;
        }
        let yaw = yaw.map(yaw_bounds).transpose()?;
        let distance = position_bounds(&position, true)?;
        radial_speed(&position, false)?;
        Ok(Self {
            profile: Splash::Vertical {
                animation_rate,
                yaw,
            },
            color: ColorRandom::compile(color, None)?,
            lifetime: Bounds {
                min: lifetime,
                max: lifetime,
            },
            alpha: alpha_bounds(alpha)?,
            radius: radius_bounds(radius, true)?,
            distance,
        })
    }

    fn droplets(program: &Program) -> Result<Self, String> {
        let (
            [
                color,
                lifetime,
                alpha,
                radius,
                spin,
                position,
                noise,
                sequence,
            ],
            [],
        ) = operators(program, "initializers", DROPLET_INITIALIZERS, [])?;
        lifetime.validate(
            &["lifetime_min", "lifetime_max"],
            &[("lifetime_random_exponent", Float(1.0))],
        )?;
        let lifetime = Bounds::new(
            lifetime.float("lifetime_min", 0.35..=0.5, 0.0)?,
            lifetime.float("lifetime_max", 0.35..=0.5, 0.0)?,
            lifetime.label,
        )?;
        spin.validate(
            &[],
            &[
                ("rotation_initial", Float(0.0)),
                ("rotation_offset_min", Float(0.0)),
                ("rotation_offset_max", Float(360.0)),
                ("rotation_random_exponent", Float(1.0)),
            ],
        )?;
        DROPLET_NOISE.validate(noise)?;
        sequence.validate(&[], &[("sequence_min", Int(0)), ("sequence_max", Int(31))])?;
        sequence.require("sequence_max")?;
        let distance = position_bounds(&position, false)?;
        let radial_speed = radial_speed(&position, true)?;
        Ok(Self {
            profile: Splash::Droplets { radial_speed },
            color: ColorRandom::compile(color, None)?,
            lifetime,
            alpha: alpha_bounds(alpha)?,
            radius: radius_bounds(radius, false)?,
            distance,
        })
    }
}

impl Splash {
    pub(super) fn spawn(
        self,
        simulation: &Simulation,
        state: &mut Timeline<'_>,
        born: f32,
        step_start: f32,
    ) {
        let source = state.poses.source;
        let pose = source.at_birth(born, [step_start, state.time], state.scene_step);
        let displacement = pose.position - source.position;
        let random = &mut state.random;
        let color = simulation.sample_color(random, state.poses.tint.rgb());
        let (lifetime, alpha, radius, offset, previous_offset, rotation, yaw) = match self {
            Self::Vertical { yaw, .. } => {
                let alpha = simulation.alpha.at(random.next());
                let radius = simulation
                    .radius
                    .at(random.next().powf(VERTICAL_RADIUS_EXPONENT));
                let (mut offset, _) = random.sphere(simulation.distance, false, true, 1.0);
                random.skip(3);
                offset[2] += radius;
                random.skip(1);
                let point = pose.position
                    + Vec3::from_array(offset)
                    + Vec3::splat(born * VERTICAL_TIME_SCALE);
                let rotation = (f64::from(VERTICAL_ROLL).to_radians() as f32) * noise::at(point);
                let yaw = yaw.map_or(0.0, |bounds| bounds.at(random.next()).to_radians());
                (
                    simulation.lifetime.min,
                    alpha,
                    radius,
                    offset,
                    offset,
                    rotation,
                    yaw,
                )
            }
            Self::Droplets { radial_speed } => {
                let lifetime = simulation.lifetime.at(random.next());
                let alpha = simulation.alpha.at(random.next());
                let radius = simulation.radius.at(random.next());
                let rotation = random.rotation();
                let (offset, direction) = random.sphere(simulation.distance, true, false, 1.0);
                let radial_speed = radial_speed.at(random.next());
                random.skip(2);
                let local_speed = DROPLET_LOCAL_Z.at(random.next());
                let velocity = Vec3::from_array(direction) * radial_speed + pose.up * local_speed;
                let noise = DROPLET_NOISE.velocity(pose.position + Vec3::from_array(offset), born);
                let prev = Vec3::from_array(offset)
                    - velocity * state.previous_dt
                    - noise * state.previous_dt;
                random.skip(1);
                (
                    lifetime,
                    alpha,
                    radius,
                    offset,
                    prev.to_array(),
                    rotation,
                    0.0,
                )
            }
        };
        let fade = simulation.random_fades.as_ref().map(|fades| Fade {
            fade_in: 0.0,
            fade_out: fades
                .fade_out
                .at(random.for_operator(state.spawned, OPERATOR_RANDOM_STRIDE)),
        });
        state.particles.push(Particle {
            sample: Sample {
                offset: (displacement + Vec3::from_array(offset)).to_array(),
                age: 0.0,
                radius,
                alpha,
                rotation,
                yaw,
                color,
                sequence: 0,
            },
            previous_offset: (displacement + Vec3::from_array(previous_offset)).to_array(),
            born,
            lifetime,
            initial_radius: radius,
            initial_alpha: alpha,
            initial_color: [0.0; 3],
            fade,
            oscillation: None,
        });
        state.spawned += 1;
    }

    pub(super) fn step(self, simulation: &Simulation, state: &mut Timeline<'_>, dt: f32) {
        let mut index = 0;
        while index < state.particles.len() {
            let particle = &mut state.particles[index];
            particle.sample.age = state.time - particle.born;
            if particle.sample.age >= particle.lifetime {
                state.particles.swap_remove(index);
            } else {
                index += 1;
            }
        }
        let dt_ratio = dt / state.previous_dt;
        let gravity = DROPLET_GRAVITY * (dt * dt);
        for particle in &mut state.particles {
            let life = particle.sample.age * native_math::reciprocal(particle.lifetime);
            if let Some(fade) = &particle.fade
                && let Some(alpha) = fade.alpha_out(life, 1.0, particle.initial_alpha)
            {
                particle.sample.alpha = alpha;
            }
            if let Self::Droplets { .. } = self {
                let current = Vec3::from_array(particle.sample.offset);
                let previous = Vec3::from_array(particle.previous_offset);
                let next = (current - previous) * dt_ratio + current + Vec3::new(0.0, 0.0, gravity);
                particle.previous_offset = current.to_array();
                particle.sample.offset = next.to_array();
                if let Some(scale) = &simulation.radius_scale {
                    scale.apply(particle, life);
                }
            }
        }
        state.previous_dt = dt;
    }
}

fn continuous(program: &Program, rate: RangeInclusive<f32>) -> Result<Emission, String> {
    let ([emitter], []) = operators(program, "emitters", ["emit_continuously"], [])?;
    validate_continuous(&emitter, false)?;
    Ok(Emission::Continuous {
        rate: emitter.float("emission_rate", rate, 100.0)?,
        duration: emitter.float("emission_duration", 0.0..=0.0, 0.0)?,
    })
}

fn yaw_bounds(yaw: Fields<'_>) -> Result<Bounds, String> {
    yaw.validate(
        &["yaw_offset_min", "yaw_offset_max"],
        &[
            ("yaw_initial", Float(0.0)),
            ("yaw_random_exponent", Float(1.0)),
        ],
    )?;
    yaw.require("yaw_offset_min")?;
    yaw.require("yaw_offset_max")?;
    Bounds::new(
        yaw.float(
            "yaw_offset_min",
            -VERTICAL_YAW_LIMIT..=VERTICAL_YAW_LIMIT,
            0.0,
        )?,
        yaw.float(
            "yaw_offset_max",
            -VERTICAL_YAW_LIMIT..=VERTICAL_YAW_LIMIT,
            0.0,
        )?,
        yaw.label,
    )
}

fn radius_bounds(radius: Fields<'_>, vertical: bool) -> Result<Bounds, String> {
    let (limit, exponent) = if vertical {
        (32.0, VERTICAL_RADIUS_EXPONENT)
    } else {
        (1.0, 1.0)
    };
    radius.validate(
        &["radius_min", "radius_max"],
        &[("radius_random_exponent", Float(exponent))],
    )?;
    if vertical {
        radius.require("radius_random_exponent")?;
    }
    Bounds::new(
        radius.float("radius_min", 0.01..=limit, 1.0)?,
        radius.float("radius_max", 0.01..=limit, 1.0)?,
        radius.label,
    )
}

fn position_bounds(position: &Fields<'_>, planar: bool) -> Result<Bounds, String> {
    let (bias, absolute_bias, max_distance) = if planar {
        ([1.0, 1.0, 0.0], [0.0; 3], 20.0)
    } else {
        ([1.0; 3], [0.0, 0.0, 1.0], 18.0)
    };
    validate_sphere(position, bias, false)?;
    if planar {
        position.require("distance_bias")?;
    }
    match position.values.get("distance_bias_absolute_value") {
        None if planar => {}
        Some(Vector(bias)) if *bias == absolute_bias => {}
        _ => return Err("Splash sphere requires the authored Z bias".into()),
    }
    Bounds::new(
        position.float("distance_min", 0.0..=max_distance, 0.0)?,
        position.float("distance_max", 0.0..=max_distance, 0.0)?,
        position.label,
    )
}

fn radial_speed(position: &Fields<'_>, droplets: bool) -> Result<Bounds, String> {
    let (min, max, radial_limit) = if droplets {
        (DROPLET_LOCAL_Z.min, DROPLET_LOCAL_Z.max, 70.0)
    } else {
        (0.0, 0.0, 0.0)
    };
    position.vertical("speed_in_local_coordinate_system_min", min..=min)?;
    position.vertical("speed_in_local_coordinate_system_max", max..=max)?;
    Bounds::new(
        position.float("speed_min", 0.0..=radial_limit, 0.0)?,
        position.float("speed_max", 0.0..=radial_limit, 0.0)?,
        position.label,
    )
}

fn validate_movement(movement: Fields<'_>, gravity: f32, drag: f32) -> Result<(), String> {
    movement.validate(
        &[],
        &[
            ("gravity", Vector([0.0, 0.0, gravity])),
            ("drag", Float(drag)),
            ("max constraint passes", Int(3)),
        ],
    )?;
    if gravity != 0.0 {
        movement.require("gravity")?;
    }
    if drag != 0.0 {
        movement.require("drag")?;
    }
    Ok(())
}
