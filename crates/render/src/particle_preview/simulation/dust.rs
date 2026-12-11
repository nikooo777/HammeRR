use std::ops::RangeInclusive;

use glam::Vec3;
use source_formats::particle::Property::{Bool, Float, Int, Vector};

use super::{
    Bounds, ColorRandom, Emission, Fade, Fields, MAX_SPRITE_ANIMATION_RATE, Particle, Program,
    Sample, Simulation, Timeline, alpha_bounds, fade_out_bounds, has_initializer_order, operators,
    validate_renderer,
};

const INITIALIZERS: [&str; 7] = [
    "Lifetime Random",
    "Radius Random",
    "Sequence Random",
    "Rotation Random",
    "Color Random",
    "Alpha Random",
    "Position Within Sphere Random",
];

const MAX_SEQUENCE: i32 = 63;
const FADE_OUT_RANDOM_OFFSET: u32 = 3 * super::OPERATOR_RANDOM_STRIDE;

#[derive(Debug)]
pub(super) struct Dust {
    sequence_min: u8,
    sequence_max: u8,
    radial_speed: Bounds,
    fade_out: Bounds,
    gravity: f32,
    log_drag: f32,
}

impl Dust {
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
        let animation_rate =
            renderer.float("animation rate", 0.0..=MAX_SPRITE_ANIMATION_RATE, 0.1)?;
        let fit_lifetime = matches!(
            renderer.values.get("animation_fit_lifetime"),
            Some(Bool(true))
        );
        validate_renderer(&renderer, 0, animation_rate, fit_lifetime, false)?;
        let emission = Emission::compile(program, None, false)?;
        if !matches!(emission, Emission::Instantaneous { count: 1 }) {
            return Err("Dust particle preview requires one instantaneous particle".into());
        }

        let ([lifetime, radius, sequence, rotation, color, alpha, position], []) =
            operators(program, "initializers", INITIALIZERS, [])?;
        lifetime.validate(
            &["lifetime_min", "lifetime_max"],
            &[("lifetime_random_exponent", Float(1.0))],
        )?;
        lifetime.require("lifetime_min")?;
        lifetime.require("lifetime_max")?;
        let lifetime = Bounds::new(
            lifetime.float("lifetime_min", 0.05..=5.0, 1.0)?,
            lifetime.float("lifetime_max", 0.05..=5.0, 1.0)?,
            lifetime.label,
        )?;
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
        sequence.validate(&["sequence_min", "sequence_max"], &[])?;
        sequence.require("sequence_min")?;
        sequence.require("sequence_max")?;
        let sequence_min = sequence.integer("sequence_min", 0..=MAX_SEQUENCE, 0)?;
        let sequence_max = sequence.integer("sequence_max", sequence_min..=MAX_SEQUENCE, 0)?;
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
        let color = ColorRandom::compile(color, None)?;
        let alpha = alpha_bounds(alpha)?;
        position.validate(
            &["distance_min", "distance_max", "speed_min", "speed_max"],
            &[
                ("control_point_number", Int(0)),
                ("create in model", Int(0)),
                ("bias in local system", Bool(false)),
                ("distance_bias", Vector([1.0; 3])),
                ("distance_bias_absolute_value", Vector([0.0; 3])),
                ("speed_in_local_coordinate_system_min", Vector([0.0; 3])),
                ("speed_in_local_coordinate_system_max", Vector([0.0; 3])),
                (
                    "randomly distribute to highest supplied control point",
                    Bool(false),
                ),
                ("randomly distribution growth time", Float(0.0)),
                ("speed_random_exponent", Float(1.0)),
            ],
        )?;
        let distance = Bounds::new(
            position.float("distance_min", 0.0..=32.0, 0.0)?,
            position.float("distance_max", 0.0..=32.0, 0.0)?,
            position.label,
        )?;
        let radial_speed = Bounds::new(
            position.float("speed_min", 0.0..=128.0, 0.0)?,
            position.float("speed_max", 0.0..=128.0, 0.0)?,
            position.label,
        )?;
        let ([movement, scale, decay, fade_out], []) = operators(
            program,
            "operators",
            [
                "Movement Basic",
                "Radius Scale",
                "Lifespan Decay",
                "Alpha Fade Out Random",
            ],
            [],
        )?;
        movement.validate(&["drag", "gravity"], &[("max constraint passes", Int(3))])?;
        let gravity = movement.vertical("gravity", -128.0..=128.0)?;
        let drag = movement.float("drag", 0.0..=0.5, 0.0)?;
        let radius_scale = super::RadiusScale::compile(scale, radius.max, 0.0..=1.0, 8.0)?;
        decay.validate(&[], &[])?;
        let fade_out = fade_out_bounds(fade_out, true)?;

        Ok(Simulation {
            material,
            emission,
            max_draw_distance_squared,
            capacity,
            lifetime,
            alpha,
            radius,
            distance,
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
            dust: Some(Self {
                sequence_min: sequence_min as u8,
                sequence_max: sequence_max as u8,
                radial_speed,
                fade_out,
                gravity,
                log_drag: (1.0 - drag).ln(),
            }),
        })
    }

    pub(super) fn movement(&self) -> (f32, f32) {
        (self.gravity, self.log_drag)
    }

    pub(super) fn sequences(&self) -> RangeInclusive<u8> {
        self.sequence_min..=self.sequence_max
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
        let sequence_span = f32::from(self.sequence_max + 1 - self.sequence_min);
        let sequence = self.sequence_min + (sequence_span * random.next()) as u8;
        let rotation = random.rotation();
        let color = simulation.sample_color(random, state.poses.tint.rgb());
        let alpha = simulation.alpha.at(random.next());
        let (offset, direction) = random.sphere(simulation.distance, false, false, 1.0);
        let radial_speed = if self.radial_speed.max > 0.0 {
            self.radial_speed.at(random.next())
        } else {
            0.0
        };
        let source = state.poses.source;
        let pose = source.at_birth(born, [step_start, state.time], state.scene_step);
        let offset = pose.position - source.position + Vec3::from_array(offset);
        let velocity = Vec3::from_array(direction) * radial_speed;
        let fade_out = self
            .fade_out
            .at(random.for_operator(state.spawned, FADE_OUT_RANDOM_OFFSET));
        state.particles.push(Particle {
            sample: Sample {
                offset: offset.to_array(),
                age: 0.0,
                radius,
                alpha,
                rotation,
                yaw: 0.0,
                color,
                sequence,
            },
            previous_offset: (offset - velocity * state.previous_dt).to_array(),
            born,
            lifetime,
            initial_radius: radius,
            initial_alpha: alpha,
            fade: Some(Fade {
                fade_in: 0.0,
                fade_out,
            }),
            oscillation: None,
        });
        state.spawned += 1;
    }
}
