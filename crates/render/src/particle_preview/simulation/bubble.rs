use glam::Vec3;
use source_formats::particle::Property::{Bool, Float, Int, Vector};

use super::super::appearance::BUBBLE_MATERIAL;
use super::noise::{self, VelocityNoise};
use super::{
    Bounds, ColorRandom, Emission, Fade, Fields, OPERATOR_RANDOM_STRIDE, Oscillation, Particle,
    Program, Sample, Simulation, Timeline, advance_position, alpha_bounds, fade_out_bounds,
    has_initializer_order, native_math, operators, oscillation_wave, validate_continuous,
    validate_renderer, validate_sphere,
};

pub(super) const BOUNDS_PADDING: ([f32; 3], [f32; 3]) =
    ([-128.0, -128.0, -256.0], [128.0, 128.0, 8.0]);
const INITIALIZERS: [&str; 8] = [
    "Color Random",
    "Lifetime Random",
    "Alpha Random",
    "Rotation Random",
    "Position Within Sphere Random",
    "Position Modify Offset Random",
    "Velocity Noise",
    "Remap Noise to Scalar",
];
const ROLL: Bounds = Bounds {
    min: -45.0,
    max: 45.0,
};
const RADIAL_SPEED: Bounds = Bounds { min: 0.0, max: 8.0 };
const LOCAL_SPEED: Bounds = Bounds {
    min: -10.0,
    max: -5.0,
};
const OFFSET_MIN: [f32; 3] = [0.0, 0.0, -64.0];
const OFFSET_MAX: [f32; 3] = [0.0, 0.0, -128.0];
const GRAVITY: f32 = 50.0;
const VELOCITY_NOISE: VelocityNoise = VelocityNoise {
    min: [-24.0, -24.0, -100.0],
    max: [24.0, 24.0, 50.0],
    spatial_scale: 1.0,
    time_scale: 0.0,
};
const NOISE_RADIUS: Bounds = Bounds { min: 0.5, max: 1.5 };
const OSCILLATION_RATE: Bounds = Bounds {
    min: -0.6,
    max: 0.0,
};
const OSCILLATION_FREQUENCY: Bounds = Bounds { min: 1.5, max: 6.0 };
const OSCILLATION_START: Bounds = Bounds { min: 0.1, max: 0.2 };
const OSCILLATION_MULTIPLIER: f32 = 2.0;
const OSCILLATION_PHASE: f32 = 0.5;
const OSCILLATION_SAMPLES: u32 = 5 * OPERATOR_RANDOM_STRIDE;
const FADE_IN_SAMPLES: u32 = 6 * OPERATOR_RANDOM_STRIDE;
const CONSTRAINT_PASSES: i32 = 3;
const RADIUS_IN: RadiusWindow = RadiusWindow {
    life_start: 0.0,
    life_end: 0.1,
    scale_start: 0.0,
    scale_end: 1.0,
};
const RADIUS_OUT: RadiusWindow = RadiusWindow {
    life_start: 0.3,
    life_end: 1.0,
    scale_start: 1.0,
    scale_end: 0.7,
};

#[derive(Debug)]
pub(super) struct Bubble {
    plane: PlanarConstraint,
    fade_in: Bounds,
    fade_out: f32,
}

#[derive(Debug)]
struct PlanarConstraint {
    offset: f32,
    normal_z: f32,
}

struct RadiusWindow {
    life_start: f32,
    life_end: f32,
    scale_start: f32,
    scale_end: f32,
}

impl Bubble {
    pub(super) fn matches(program: &Program) -> bool {
        has_initializer_order(program, &INITIALIZERS, &[])
    }

    pub(super) fn compile(
        program: &Program,
        renderer: Fields<'_>,
        material: String,
        capacity: usize,
        max_draw_distance_squared: f32,
    ) -> Result<Simulation, String> {
        if material != BUBBLE_MATERIAL {
            return Err("Ambient bubbles require the mounted effects/bubble material".into());
        }
        validate_renderer(&renderer, 0, 0.1, false, false)?;
        let ([emitter], []) = operators(program, "emitters", ["emit_continuously"], [])?;
        validate_continuous(&emitter, false)?;
        emitter.require("emission_rate")?;
        let emission = Emission::Continuous {
            rate: emitter.float("emission_rate", 1.0..=8.0, 5.0)?,
            duration: emitter.float("emission_duration", 0.0..=0.0, 0.0)?,
        };
        let (
            [
                color,
                lifetime,
                alpha,
                roll,
                sphere,
                offset,
                velocity,
                noise_radius,
            ],
            [],
        ) = operators(program, "initializers", INITIALIZERS, [])?;
        let color = ColorRandom::compile(color, None)?;
        lifetime.validate(
            &["lifetime_min", "lifetime_max"],
            &[("lifetime_random_exponent", Float(1.0))],
        )?;
        lifetime.require("lifetime_min")?;
        lifetime.require("lifetime_max")?;
        let lifetime = Bounds::new(
            lifetime.float("lifetime_min", 1.0..=4.0, 2.0)?,
            lifetime.float("lifetime_max", 1.0..=4.0, 4.0)?,
            lifetime.label,
        )?;
        let alpha = alpha_bounds(alpha)?;
        roll.validate(
            &[],
            &[
                ("rotation_initial", Float(0.0)),
                ("rotation_offset_min", Float(ROLL.min)),
                ("rotation_offset_max", Float(ROLL.max)),
                ("rotation_random_exponent", Float(1.0)),
            ],
        )?;
        roll.require("rotation_offset_min")?;
        roll.require("rotation_offset_max")?;
        let distance = sphere_profile(sphere)?;
        offset.validate(
            &[],
            &[
                ("offset min", Vector(OFFSET_MIN)),
                ("offset max", Vector(OFFSET_MAX)),
                ("control_point_number", Int(0)),
                ("offset in local space 0/1", Bool(false)),
                ("offset proportional to radius 0/1", Bool(false)),
            ],
        )?;
        offset.require("offset min")?;
        offset.require("offset max")?;
        VELOCITY_NOISE.validate(velocity)?;
        noise_radius.validate(
            &[],
            &[
                ("time noise coordinate scale", Float(1.0)),
                ("spatial noise coordinate scale", Float(1.0)),
                ("output field", Int(3)),
                ("time coordinate offset", Float(0.0)),
                ("spatial coordinate offset", Vector([0.0; 3])),
                ("absolute value", Bool(false)),
                ("invert absolute value", Bool(false)),
                ("output minimum", Float(NOISE_RADIUS.min)),
                ("output maximum", Float(NOISE_RADIUS.max)),
                ("world time noise coordinate scale", Float(0.0)),
            ],
        )?;
        for key in ["output field", "output minimum", "output maximum"] {
            noise_radius.require(key)?;
        }

        let (
            [
                decay,
                fade_out,
                movement,
                grow,
                shrink,
                oscillation,
                fade_in,
            ],
            [],
        ) = operators(
            program,
            "operators",
            [
                "Lifespan Decay",
                "Alpha Fade Out Random",
                "Movement Basic",
                "Radius Scale",
                "Radius Scale",
                "Oscillate Vector",
                "Alpha Fade In Random",
            ],
            [],
        )?;
        decay.validate(&[], &[])?;
        let fade_out = fade_out_bounds(fade_out, true)?;
        if fade_out.min != fade_out.max {
            return Err("Ambient bubbles require a fixed proportional fade-out".into());
        }
        movement.validate(
            &[],
            &[
                ("max constraint passes", Int(CONSTRAINT_PASSES)),
                ("drag", Float(0.0)),
                ("gravity", Vector([0.0, 0.0, GRAVITY])),
            ],
        )?;
        movement.require("gravity")?;
        RADIUS_IN.validate(grow)?;
        RADIUS_OUT.validate(shrink)?;
        validate_oscillation(oscillation)?;
        fade_in.validate(
            &["fade in time min", "fade in time max"],
            &[
                ("fade in time exponent", Float(1.0)),
                ("proportional 0/1", Bool(true)),
                ("fade in curve exponent", Float(0.0)),
            ],
        )?;
        let fade_in = fade_in.fade_duration("fade in time min", "fade in time max")?;
        let ([plane], []) = operators(
            program,
            "constraints",
            ["Prevent passing through a plane"],
            [],
        )?;
        let plane = PlanarConstraint::compile(plane)?;

        Ok(Simulation {
            material,
            emission,
            max_draw_distance_squared,
            capacity,
            lifetime,
            alpha,
            radius: NOISE_RADIUS,
            distance,
            positive_z: false,
            radius_scale: None,
            color: Some(color),
            random_rotation: false,
            rotate_before_position: false,
            random_fades: None,
            fire: None,
            world_offset: None,
            ember_alpha_oscillation: false,
            splash: None,
            spread: None,
            dust: None,
            impact: None,
            vista_smoke: None,
            bubble: Some(Self {
                plane,
                fade_in,
                fade_out: fade_out.min,
            }),
        })
    }

    pub(super) fn spawn(
        &self,
        simulation: &Simulation,
        state: &mut Timeline<'_>,
        born: f32,
        step_start: f32,
    ) {
        let source = state.poses.source;
        let pose = source.at_birth(born, [step_start, state.time], state.scene_step);
        let random = &mut state.random;
        let color = simulation.sample_color(random, state.poses.tint.rgb());
        let lifetime = simulation.lifetime.at(random.next());
        let alpha = simulation.alpha.at(random.next());
        let rotation = ROLL.at(random.next()).to_radians();
        let (mut position, mut direction) = random.sphere(simulation.distance, true, false, 1.0);
        position[2] = -position[2];
        direction[2] = -direction[2];
        let radial_speed = RADIAL_SPEED.at(random.next());
        random.skip(2);
        let local_speed = LOCAL_SPEED.at(random.next());
        let offset = random.world_offset(OFFSET_MIN, OFFSET_MAX);
        let position = pose.position + Vec3::from_array(position) + Vec3::from_array(offset);
        let velocity = Vec3::from_array(direction) * radial_speed + pose.up * local_speed;
        let noise_velocity = VELOCITY_NOISE.velocity(position, born);
        let radius = NOISE_RADIUS.at(0.5 + 0.5 * noise::at(position + Vec3::splat(born)));
        let offset = position - source.position;
        let previous = offset - velocity * state.previous_dt - noise_velocity * state.previous_dt;
        let sequence = state.spawned;
        let fade_in = self
            .fade_in
            .at(random.for_operator(sequence, FADE_IN_SAMPLES));
        let oscillation = Oscillation::Position {
            rate: [3, 7, 9].map(|axis| {
                OSCILLATION_RATE.at(random.for_operator(sequence, OSCILLATION_SAMPLES + axis))
            }),
            frequency: [8, 12, 15].map(|axis| {
                OSCILLATION_FREQUENCY.at(random.for_operator(sequence, OSCILLATION_SAMPLES + axis))
            }),
            start: OSCILLATION_START.at(random.for_operator(sequence, OSCILLATION_SAMPLES + 11)),
        };
        state.particles.push(Particle {
            sample: Sample {
                offset: offset.to_array(),
                age: 0.0,
                radius,
                alpha,
                rotation,
                yaw: 0.0,
                color,
                sequence: 0,
            },
            previous_offset: previous.to_array(),
            born,
            lifetime,
            initial_radius: radius,
            initial_alpha: alpha,
            initial_color: [0.0; 3],
            fade: Some(Fade {
                fade_in,
                fade_out: self.fade_out,
            }),
            oscillation: Some(oscillation),
        });
        state.spawned += 1;
    }

    pub(super) fn step(&self, state: &mut Timeline<'_>, dt: f32) {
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
        let waterline = state.poses.named[0].at(state.scene_step[1]);
        let plane_point =
            waterline.position - state.poses.source.position + waterline.up * self.plane.offset;
        let normal = waterline.up * self.plane.normal_z;
        let normal = normal * native_math::inverse_sqrt_refined(normal.length_squared());
        let dt_ratio = dt / state.previous_dt;
        let dt_squared = dt * dt;
        for particle in &mut state.particles {
            let life = particle.sample.age * native_math::reciprocal(particle.lifetime);
            if let Some(fade) = &particle.fade
                && let Some(alpha) = fade.alpha_out(life, 1.0, particle.initial_alpha)
            {
                particle.sample.alpha = alpha;
            }

            advance_position(particle, [0.0, 0.0, GRAVITY], dt_ratio, dt_squared, false);
            let mut next = Vec3::from_array(particle.sample.offset);
            for _ in 0..CONSTRAINT_PASSES {
                let penetration = (next - plane_point).dot(normal) - particle.sample.radius;
                if penetration >= 0.0 {
                    break;
                }
                next -= normal * penetration;
            }
            particle.sample.offset = next.to_array();

            RADIUS_IN.apply(particle, life);
            RADIUS_OUT.apply(particle, life);
            if let Some(Oscillation::Position {
                rate,
                frequency,
                start,
            }) = particle.oscillation
                && (start..1.0).contains(&life)
            {
                let phase = state.time * OSCILLATION_MULTIPLIER + OSCILLATION_PHASE;
                for (axis, offset) in particle.sample.offset.iter_mut().enumerate() {
                    *offset += rate[axis] * dt * oscillation_wave(phase * frequency[axis]);
                }
            }
            if let Some(fade) = &particle.fade
                && let Some(alpha) = fade.alpha_in(life, particle.initial_alpha)
            {
                particle.sample.alpha = alpha;
            }
        }
        state.previous_dt = dt;
    }
}

fn sphere_profile(position: Fields<'_>) -> Result<Bounds, String> {
    validate_sphere(&position, [1.0, 1.0, -1.0], false)?;
    for (key, expected) in [
        ("distance_bias", Vector([1.0, 1.0, -1.0])),
        ("distance_bias_absolute_value", Vector([0.0, 0.0, 1.0])),
        (
            "speed_in_local_coordinate_system_min",
            Vector([0.0, 0.0, LOCAL_SPEED.min]),
        ),
        (
            "speed_in_local_coordinate_system_max",
            Vector([0.0, 0.0, LOCAL_SPEED.max]),
        ),
        ("speed_min", Float(RADIAL_SPEED.min)),
        ("speed_max", Float(RADIAL_SPEED.max)),
    ] {
        position.require(key)?;
        if !position
            .values
            .get(key)
            .is_some_and(|value| super::same_property(value, &expected))
        {
            return Err(format!("{} has unsupported {key}", position.label));
        }
    }
    Bounds::new(
        position.float("distance_min", 0.0..=200.0, 0.0)?,
        position.float("distance_max", 0.0..=200.0, 0.0)?,
        position.label,
    )
}

fn validate_oscillation(oscillation: Fields<'_>) -> Result<(), String> {
    let fields = [
        ("start/end proportional", Bool(true)),
        ("start time min", Float(OSCILLATION_START.min)),
        ("start time max", Float(OSCILLATION_START.max)),
        ("end time min", Float(1.0)),
        ("end time max", Float(1.0)),
        ("proportional 0/1", Bool(false)),
        (
            "oscillation frequency min",
            Vector([OSCILLATION_FREQUENCY.min; 3]),
        ),
        (
            "oscillation frequency max",
            Vector([OSCILLATION_FREQUENCY.max; 3]),
        ),
        ("oscillation rate min", Vector([OSCILLATION_RATE.min; 3])),
        ("oscillation rate max", Vector([OSCILLATION_RATE.max; 3])),
        ("oscillation field", Int(0)),
        ("oscillation multiplier", Float(OSCILLATION_MULTIPLIER)),
        ("oscillation start phase", Float(OSCILLATION_PHASE)),
    ];
    oscillation.validate(&[], &fields)?;
    for (key, _) in fields {
        oscillation.require(key)?;
    }
    Ok(())
}

impl PlanarConstraint {
    fn compile(fields: Fields<'_>) -> Result<Self, String> {
        fields.validate(
            &["plane point", "plane normal"],
            &[
                ("control point number", Int(1)),
                ("global origin", Bool(false)),
                ("global normal", Bool(false)),
            ],
        )?;
        fields.require("control point number")?;
        let offset = fields.vertical("plane point", -256.0..=256.0)?;
        let normal_z = fields.vertical("plane normal", -1.0..=1.0)?;
        if normal_z.abs() != 1.0 {
            return Err("Ambient bubbles require a unit local Z plane normal".into());
        }
        Ok(Self { offset, normal_z })
    }
}

impl RadiusWindow {
    fn validate(&self, fields: Fields<'_>) -> Result<(), String> {
        let parameters = [
            ("start_time", Float(self.life_start)),
            ("end_time", Float(self.life_end)),
            ("radius_start_scale", Float(self.scale_start)),
            ("radius_end_scale", Float(self.scale_end)),
            ("ease_in_and_out", Bool(false)),
            ("scale_bias", Float(0.5)),
        ];
        fields.validate(&[], &parameters)?;
        for (key, _) in parameters {
            fields.require(key)?;
        }
        Ok(())
    }

    fn apply(&self, particle: &mut Particle, life: f32) {
        if (self.life_start..self.life_end).contains(&life) {
            let delta = (self.scale_end - self.scale_start)
                * native_math::reciprocal_refined(self.life_end - self.life_start);
            let scale = (life - self.life_start) * delta + self.scale_start;
            particle.sample.radius = particle.initial_radius * scale;
        }
    }
}
