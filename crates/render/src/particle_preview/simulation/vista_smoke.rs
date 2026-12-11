use std::ops::RangeInclusive;

use glam::Vec3;
use source_formats::particle::Property::{Float, Int, Vector};

use super::dust::{FadeAndDecay, Twist, TwistAxis, position_bounds};
use super::{
    Bounds, ColorRandom, Emission, Fields, MAX_PARTICLES, MAX_SECONDS, Particle, Program,
    RadiusScale, Sample, Simulation, Timeline, WorldOffset, advance_position, alpha_bounds,
    has_initializer_order, native_math, noise, operators, quantize_color,
    validate_renderer_with_secondary, validate_sphere, validate_world_offset,
};

pub(super) const BOUNDS_PADDING: ([f32; 3], [f32; 3]) =
    ([-200.0, -200.0, 0.0], [200.0, 200.0, 1600.0]);
const INITIALIZERS: [&str; 8] = [
    "Lifetime Random",
    "Radius Random",
    "Rotation Random",
    "Alpha Random",
    "Position Modify Offset Random",
    "Position Within Sphere Random",
    "Sequence Random",
    "Color Random",
];
const MAX_SCALED_RADIUS: f32 = 1024.0;

#[derive(Debug)]
pub(super) struct VistaSmoke {
    rates: [f32; 2],
    sequence_max: u8,
    offset: WorldOffset,
    fade: FadeAndDecay,
    twist: Twist,
    color_noise: ColorNoise,
    gravity: f32,
    log_drag: f32,
}

impl VistaSmoke {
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
        let rates = [
            renderer.float("animation rate", 0.001..=8.0, 0.0)?,
            renderer.float("second sequence animation rate", 0.001..=8.0, 0.0)?,
        ];
        renderer.require("animation rate")?;
        renderer.require("second sequence animation rate")?;
        validate_renderer_with_secondary(&renderer, 0, rates[0], false, false, rates[1])?;
        let emission = Emission::compile(program, None, false)?;
        if !matches!(emission, Emission::Continuous { duration: 0.0, .. }) {
            return Err("Vista smoke requires continuous emission".into());
        }
        let (
            [
                lifetime,
                radius,
                rotation,
                alpha,
                offset,
                position,
                sequence,
                color,
            ],
            [],
        ) = operators(program, "initializers", INITIALIZERS, [])?;
        lifetime.validate(
            &["lifetime_min", "lifetime_max"],
            &[("lifetime_random_exponent", Float(1.0))],
        )?;
        lifetime.require("lifetime_min")?;
        lifetime.require("lifetime_max")?;
        let lifetime = Bounds::new(
            lifetime.float("lifetime_min", 0.05..=MAX_SECONDS, 1.0)?,
            lifetime.float("lifetime_max", 0.05..=MAX_SECONDS, 1.0)?,
            lifetime.label,
        )?;
        let peak = emission.pre_decay_peak(lifetime);
        if peak > capacity || peak > MAX_PARTICLES {
            return Err("Vista smoke exceeds its active particle budget".into());
        }
        radius.validate(
            &["radius_min", "radius_max"],
            &[("radius_random_exponent", Float(1.0))],
        )?;
        radius.require("radius_min")?;
        radius.require("radius_max")?;
        let radius = Bounds::new(
            radius.float("radius_min", 0.01..=64.0, 1.0)?,
            radius.float("radius_max", 0.01..=64.0, 1.0)?,
            radius.label,
        )?;
        rotation.validate(
            &[],
            &[
                ("rotation_initial", Float(0.0)),
                ("rotation_offset_min", Float(0.0)),
                ("rotation_offset_max", Float(360.0)),
                ("rotation_random_exponent", Float(1.0)),
            ],
        )?;
        rotation.require("rotation_offset_max")?;
        let alpha = alpha_bounds(alpha)?;
        let world_offset = position_bounds(&offset, "offset min", "offset max")?;
        validate_world_offset(offset, world_offset.min, world_offset.max)?;
        validate_sphere(&position, [1.0; 3], false)?;
        for key in ["distance_min", "distance_max", "speed_min", "speed_max"] {
            position.float(key, 0.0..=0.0, 0.0)?;
        }
        for key in [
            "speed_in_local_coordinate_system_min",
            "speed_in_local_coordinate_system_max",
        ] {
            position.vertical(key, 0.0..=0.0)?;
        }
        if !matches!(
            position.values.get("distance_bias_absolute_value"),
            None | Some(Vector([0.0, 0.0, 0.0]))
        ) {
            return Err("Vista smoke requires signed sphere coordinates".into());
        }
        sequence.validate(&["sequence_max"], &[("sequence_min", Int(0))])?;
        sequence.require("sequence_max")?;
        let sequence_max = sequence.integer("sequence_max", 0..=3, 0)? as u8;
        let color = ColorRandom::compile(color, None)?;
        if color.tint != 0.0 {
            return Err("Vista smoke initial color requires zero scene tint".into());
        }

        let ([fade, movement, scale, color_noise], []) = operators(
            program,
            "operators",
            [
                "Alpha Fade and Decay",
                "Movement Basic",
                "Radius Scale",
                "Noise Vector",
            ],
            [],
        )?;
        let fade = FadeAndDecay::compile(fade)?;
        movement.validate(&["drag", "gravity"], &[("max constraint passes", Int(3))])?;
        let gravity = movement.vertical("gravity", -128.0..=128.0)?;
        let drag = movement.float("drag", 0.0..=0.5, 0.0)?;
        let radius_scale =
            RadiusScale::compile_bounded(scale, radius.max, 1.0..=2.0, 16.0, MAX_SCALED_RADIUS)?;
        let color_noise = ColorNoise::compile(color_noise)?;
        let ([twist], []) = operators(program, "forces", ["twist around axis"], [])?;
        let twist = Twist::compile(twist, TwistAxis::Z)?;
        let zero = Bounds { min: 0.0, max: 0.0 };
        Ok(Simulation {
            material,
            emission,
            max_draw_distance_squared,
            capacity,
            lifetime,
            alpha,
            radius,
            distance: zero,
            positive_z: false,
            radius_scale: Some(radius_scale),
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
            bubble: None,
            impact: None,
            vista_smoke: Some(Self {
                rates,
                sequence_max,
                offset: world_offset,
                fade,
                twist,
                color_noise,
                gravity,
                log_drag: (1.0 - drag).ln(),
            }),
        })
    }

    pub(super) fn rates(&self) -> [f32; 2] {
        self.rates
    }

    pub(super) fn sequences(&self) -> RangeInclusive<u8> {
        0..=self.sequence_max
    }

    pub(super) fn spawn(
        &self,
        simulation: &Simulation,
        state: &mut Timeline<'_>,
        born: f32,
        step_start: f32,
    ) {
        let random = &mut state.random;
        let lifetime = simulation.lifetime.at(random.next());
        let radius = simulation.radius.at(random.next());
        let rotation = random.rotation();
        let alpha = simulation.alpha.at(random.next());
        // The zero-radius sphere still draws once and requests all three local speeds.
        random.skip(4);
        let sequence = (f32::from(self.sequence_max + 1) * random.next()) as u8;
        let initial_color = simulation.sample_color_rgb(random, [1.0; 3]);
        // Position Modify Offset Random is an override and runs in the second pass.
        let delta = Vec3::from_array(random.world_offset(self.offset.min, self.offset.max));
        let source = state.poses.source;
        let pose = source.at_birth(born, [step_start, state.time], state.scene_step);
        let offset = (pose.position - source.position + delta).to_array();
        state.particles.push(Particle {
            sample: Sample {
                offset,
                age: 0.0,
                radius,
                alpha,
                rotation,
                yaw: 0.0,
                color: quantize_color(initial_color),
                sequence,
            },
            previous_offset: offset,
            born,
            lifetime,
            initial_radius: radius,
            initial_alpha: alpha,
            initial_color,
            fade: None,
            oscillation: None,
        });
        state.spawned += 1;
    }

    pub(super) fn step(&self, simulation: &Simulation, state: &mut Timeline<'_>, dt: f32) {
        let time = state.time;
        state.particles.retain_mut(|particle| {
            particle.sample.age = time - particle.born;
            if particle.sample.age >= particle.lifetime {
                return false;
            }
            self.fade.apply(particle);
            true
        });

        let dt_ratio = (dt / state.previous_dt) * (dt * 29.999998 * self.log_drag).exp();
        let dt_squared = dt * dt;
        let source = state.poses.source;
        let force_origin = source.at(state.scene_step[1]).position - source.position;
        for particle in &mut state.particles {
            let offset = Vec3::from_array(particle.sample.offset) - force_origin;
            let mut acceleration = [0.0, 0.0, self.gravity];
            self.twist.accumulate(offset, &mut acceleration);
            advance_position(particle, acceleration, dt_ratio, dt_squared, true);
            let life = particle.sample.age * native_math::reciprocal(particle.lifetime);
            if let Some(scale) = &simulation.radius_scale {
                scale.apply(particle, life);
            }
            particle.sample.color = self
                .color_noise
                .sample(source.position + Vec3::from_array(particle.sample.offset));
        }
        state.previous_dt = dt;
    }
}

#[derive(Debug)]
struct ColorNoise {
    spatial_scale: f32,
    center: [f32; 3],
    amplitude: [f32; 3],
}

impl ColorNoise {
    fn compile(noise: Fields<'_>) -> Result<Self, String> {
        noise.validate(
            &["noise coordinate scale", "output minimum", "output maximum"],
            &[("output field", Int(6))],
        )?;
        noise.require("output field")?;
        let spatial_scale = noise.float("noise coordinate scale", 0.001..=1.0, 0.0)?;
        let bounds = position_bounds(&noise, "output minimum", "output maximum")?;
        if bounds
            .min
            .iter()
            .chain(&bounds.max)
            .any(|value| !(0.0..=1.0).contains(value))
        {
            return Err("Vista smoke Noise Vector outputs must be bounded color values".into());
        }
        let amplitude = std::array::from_fn(|i| (bounds.max[i] - bounds.min[i]) * 0.5);
        let center = std::array::from_fn(|i| bounds.min[i] + amplitude[i]);
        Ok(Self {
            spatial_scale,
            center,
            amplitude,
        })
    }

    fn sample(&self, position: Vec3) -> [u8; 3] {
        let red = position * self.spatial_scale;
        let green = red + noise::CHANNEL_Y;
        let blue = green + noise::CHANNEL_Z;
        let values = [red, green, blue].map(noise::at);
        quantize_color(std::array::from_fn(|i| {
            values[i] * self.amplitude[i] + self.center[i]
        }))
    }
}
