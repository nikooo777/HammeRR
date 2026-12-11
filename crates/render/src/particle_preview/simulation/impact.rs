use std::ops::RangeInclusive;

use source_formats::particle::Property::{Float, Int, Vector};

use super::dust::FadeAndDecay;
use super::{
    Bounds, ColorRandom, Emission, Fields, MAX_SPRITE_ANIMATION_RATE, Particle, Program, Random,
    SIMD_LANES, Sample, Simulation, Timeline, advance_position, alpha_bounds,
    has_initializer_order, native_math, operators, quantize_color, validate_renderer,
    validate_sphere,
};

const INITIALIZERS: [&str; 7] = [
    "Position Within Sphere Random",
    "Sequence Random",
    "Rotation Random",
    "Color Random",
    "Alpha Random",
    "Radius Random",
    "Lifetime Random",
];
const MOTION_OPERATORS: [&str; 2] = ["Movement Basic", "Alpha Fade and Decay"];
const MAX_IMPACT_PARTICLES: usize = 64;
const MAX_SEQUENCE: i32 = 63;
const MIN_BLOCK_BURST: usize = 16;
const MAX_SPHERE_DRAWS: usize = 128;
const RANDOM_BLOCKS: usize = 55;
const RANDOM_OFFSET: usize = 23;
const RANDOM_SEED_FACTOR: u32 = 3_141_592_621;

#[derive(Debug)]
pub(super) struct Impact {
    animation_rate: f32,
    sequence_min: u8,
    sequence_max: u8,
    radial_speed: Bounds,
    local_forward_speed: Bounds,
    local_up_speed: Bounds,
    gravity: f32,
    log_drag: f32,
    fade: FadeAndDecay,
}

impl Impact {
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
        if capacity > MAX_IMPACT_PARTICLES {
            return Err(format!(
                "Impact droplet definition requires at most {MAX_IMPACT_PARTICLES} particles"
            ));
        }
        let animation_rate =
            renderer.float("animation rate", 0.0..=MAX_SPRITE_ANIMATION_RATE, 0.1)?;
        validate_renderer(&renderer, 0, animation_rate, false, false)?;
        let ([emitter], []) = operators(program, "emitters", ["emit_instantaneously"], [])?;
        emitter.validate(
            &["num_to_emit"],
            &[
                ("emission_start_time", Float(0.0)),
                ("num_to_emit_minimum", Int(-1)),
                ("maximum emission per frame", Int(100)),
                ("emission count scale control point", Int(-1)),
                ("emission count scale control point field", Int(0)),
            ],
        )?;
        emitter.require("num_to_emit")?;
        let count = emitter.integer("num_to_emit", 1..=capacity as i32, 1)? as usize;

        let ([position, sequence, rotation, color, alpha, radius, lifetime], []) =
            operators(program, "initializers", INITIALIZERS, [])?;
        validate_sphere(&position, [1.0; 3], false)?;
        let zero = Bounds { min: 0.0, max: 0.0 };
        position.float("distance_min", 0.0..=0.0, 0.0)?;
        position.float("distance_max", 0.0..=0.0, 0.0)?;
        if !matches!(
            position.values.get("distance_bias_absolute_value"),
            None | Some(Vector([0.0, 0.0, 0.0]))
        ) {
            return Err("Impact droplet sphere requires signed direction on all axes".into());
        }
        let radial_speed = Bounds::new(
            position.float("speed_min", 0.0..=512.0, 0.0)?,
            position.float("speed_max", 0.0..=512.0, 0.0)?,
            position.label,
        )?;
        if radial_speed.max == 0.0 {
            return Err("Impact droplet sphere requires positive maximum radial speed".into());
        }
        let [min_forward, min_up] =
            horizontal_and_vertical_speed(&position, "speed_in_local_coordinate_system_min")?;
        let [max_forward, max_up] =
            horizontal_and_vertical_speed(&position, "speed_in_local_coordinate_system_max")?;
        let local_forward_speed = Bounds::new(min_forward, max_forward, position.label)?;
        let local_up_speed = Bounds::new(min_up, max_up, position.label)?;

        sequence.validate(&["sequence_min", "sequence_max"], &[])?;
        sequence.require("sequence_min")?;
        sequence.require("sequence_max")?;
        let sequence_min = sequence.integer("sequence_min", 0..=MAX_SEQUENCE, 0)? as u8;
        let sequence_max =
            sequence.integer("sequence_max", i32::from(sequence_min)..=MAX_SEQUENCE, 0)? as u8;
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
        if color.tint != 0.0 {
            return Err("Impact droplet Color Random requires zero scene tint".into());
        }
        let alpha = alpha_bounds(alpha)?;
        radius.validate(
            &["radius_min", "radius_max"],
            &[("radius_random_exponent", Float(1.0))],
        )?;
        let radius = Bounds::new(
            radius.float("radius_min", 0.01..=16.0, 1.0)?,
            radius.float("radius_max", 0.01..=16.0, 1.0)?,
            radius.label,
        )?;
        lifetime.validate(
            &["lifetime_min", "lifetime_max"],
            &[("lifetime_random_exponent", Float(1.0))],
        )?;
        let lifetime = Bounds::new(
            lifetime.float("lifetime_min", 0.05..=5.0, 1.0)?,
            lifetime.float("lifetime_max", 0.05..=5.0, 1.0)?,
            lifetime.label,
        )?;
        let ([movement, fade], []) = operators(program, "operators", MOTION_OPERATORS, [])?;
        movement.validate(&["drag", "gravity"], &[("max constraint passes", Int(3))])?;
        let gravity = movement.vertical("gravity", -1024.0..=1024.0)?;
        let drag = movement.float("drag", 0.0..=0.5, 0.0)?;
        let fade = FadeAndDecay::compile(fade)?;

        Ok(Simulation {
            material,
            emission: Emission::Instantaneous { count },
            max_draw_distance_squared,
            capacity,
            lifetime,
            alpha,
            radius,
            distance: zero,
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
            bubble: None,
            impact: Some(Self {
                animation_rate,
                sequence_min,
                sequence_max,
                radial_speed,
                local_forward_speed,
                local_up_speed,
                gravity,
                log_drag: (1.0 - drag).ln(),
                fade,
            }),
        })
    }

    pub(super) fn animation_rate(&self) -> f32 {
        self.animation_rate
    }

    pub(super) fn sequences(&self) -> RangeInclusive<u8> {
        self.sequence_min..=self.sequence_max
    }

    pub(super) fn step(
        &self,
        simulation: &Simulation,
        state: &mut Timeline<'_>,
        dt: f32,
    ) -> Result<(), String> {
        if state.spawned == 0 {
            self.spawn(simulation, state)?;
        }
        let dt_ratio = (dt / state.previous_dt) * (dt * 29.999998 * self.log_drag).exp();
        let dt_squared = dt * dt;
        for particle in &mut state.particles {
            advance_position(
                particle,
                [0.0, 0.0, self.gravity],
                dt_ratio,
                dt_squared,
                false,
            );
        }
        state.previous_dt = dt;
        let time = state.time;
        state.particles.retain_mut(|particle| {
            particle.sample.age = time - particle.born;
            if particle.sample.age >= particle.lifetime {
                return false;
            }
            self.fade.apply(particle);
            true
        });
        Ok(())
    }

    fn spawn(&self, simulation: &Simulation, state: &mut Timeline<'_>) -> Result<(), String> {
        let Emission::Instantaneous { count } = state.emission else {
            return Err("Impact droplet preview requires a single burst".into());
        };
        let origin = state.poses.source.position.to_array();
        let color = simulation
            .color
            .as_ref()
            .ok_or("Impact droplet color is missing")?;
        let mut block_random = BlockRandom::new(state.random.seed);
        let block_count = if count < MIN_BLOCK_BURST {
            0
        } else {
            count / SIMD_LANES * SIMD_LANES
        };
        let particles = &mut state.particles;
        particles.resize_with(count, || Particle {
            sample: Sample {
                offset: origin,
                age: 0.0,
                radius: 0.0,
                alpha: 0.0,
                rotation: 0.0,
                yaw: 0.0,
                color: [0; 3],
                sequence: 0,
            },
            previous_offset: origin,
            born: 0.0,
            lifetime: 0.0,
            initial_radius: 0.0,
            initial_alpha: 0.0,
            initial_color: [0.0; 3],
            fade: None,
            oscillation: None,
        });
        let (blocks, tail) = particles.split_at_mut(block_count);
        let scalar_random = &mut state.random;
        self.initialize_positions(
            blocks,
            tail,
            &mut block_random,
            scalar_random,
            state.previous_dt,
        )?;

        // Native initialization runs one operator over the full burst before the next operator.
        let span = f32::from(self.sequence_max - self.sequence_min);
        let first_sequence = f32::from(self.sequence_min);
        for block in blocks.as_chunks_mut::<SIMD_LANES>().0 {
            for (particle, fraction) in block.iter_mut().zip(block_random.next()) {
                particle.sample.sequence = (first_sequence + span * fraction) as u8;
            }
        }
        for particle in &mut *tail {
            particle.sample.sequence =
                self.sequence_min + ((span + 1.0) * scalar_random.next()) as u8;
        }
        for_particles(
            blocks,
            tail,
            &mut block_random,
            scalar_random,
            |particle, fraction| {
                particle.sample.rotation = fraction * std::f32::consts::TAU;
            },
        );
        for_particles(
            blocks,
            tail,
            &mut block_random,
            scalar_random,
            |particle, fraction| {
                particle.initial_color = color.sample(fraction, [1.0; 3]);
                particle.sample.color = quantize_color(particle.initial_color);
            },
        );
        for_particles(
            blocks,
            tail,
            &mut block_random,
            scalar_random,
            |particle, fraction| {
                particle.initial_alpha = simulation.alpha.at(fraction);
                particle.sample.alpha = particle.initial_alpha;
            },
        );
        for_particles(
            blocks,
            tail,
            &mut block_random,
            scalar_random,
            |particle, fraction| {
                particle.initial_radius = simulation.radius.at(fraction);
                particle.sample.radius = particle.initial_radius;
            },
        );
        for_particles(
            blocks,
            tail,
            &mut block_random,
            scalar_random,
            |particle, fraction| {
                particle.lifetime = simulation.lifetime.at(fraction);
            },
        );
        state.spawned = count as u32;
        Ok(())
    }

    fn initialize_positions(
        &self,
        blocks: &mut [Particle],
        tail: &mut [Particle],
        block_random: &mut BlockRandom,
        scalar_random: &mut Random,
        previous_dt: f32,
    ) -> Result<(), String> {
        // A zero Source angle basis has +X forward and +Z up; local Y must be zero.
        for block in blocks.as_chunks_mut::<SIMD_LANES>().0 {
            let directions = block_random.sphere_directions()?;
            let radial = block_random
                .next()
                .map(|fraction| self.radial_speed.at(fraction));
            let forward = block_random
                .next()
                .map(|fraction| self.local_forward_speed.at(fraction));
            block_random.next();
            let up = block_random
                .next()
                .map(|fraction| self.local_up_speed.at(fraction));
            for (lane, particle) in block.iter_mut().enumerate() {
                let [x, y, z] = directions[lane];
                let [px, py, pz] = particle.sample.offset;
                particle.previous_offset = [
                    px - (forward[lane] + x * radial[lane]) * previous_dt,
                    py - (y * radial[lane]) * previous_dt,
                    pz - (up[lane] + z * radial[lane]) * previous_dt,
                ];
            }
        }
        let zero = Bounds { min: 0.0, max: 0.0 };
        for particle in tail {
            let (_, [x, y, z]) = scalar_random.sphere(zero, false, false, 1.0);
            let radial = self.radial_speed.at(scalar_random.next());
            let forward = self.local_forward_speed.at(scalar_random.next());
            scalar_random.skip(1);
            let up = self.local_up_speed.at(scalar_random.next());
            let [px, py, pz] = particle.sample.offset;
            particle.previous_offset = [
                (-x * radial - forward) * previous_dt + px,
                (-y * radial) * previous_dt + py,
                (-z * radial - up) * previous_dt + pz,
            ];
        }
        Ok(())
    }
}

fn horizontal_and_vertical_speed(position: &Fields<'_>, key: &str) -> Result<[f32; 2], String> {
    match position.values.get(key) {
        Some(Vector([x, 0.0, z]))
            if [*x, *z]
                .into_iter()
                .all(|value| (-512.0..=512.0).contains(&value) && !value.is_subnormal()) =>
        {
            Ok([*x, *z])
        }
        None => Ok([0.0; 2]),
        _ => Err(format!(
            "{} requires local X/Z {key} within 512 units per second",
            position.label
        )),
    }
}

fn for_particles(
    blocks: &mut [Particle],
    tail: &mut [Particle],
    block_random: &mut BlockRandom,
    scalar_random: &mut Random,
    mut apply: impl FnMut(&mut Particle, f32),
) {
    for block in blocks.as_chunks_mut::<SIMD_LANES>().0 {
        for (particle, fraction) in block.iter_mut().zip(block_random.next()) {
            apply(particle, fraction);
        }
    }
    for particle in tail {
        apply(particle, scalar_random.next());
    }
}

struct BlockRandom {
    ring: [[f32; SIMD_LANES]; RANDOM_BLOCKS],
    first: usize,
    second: usize,
}

impl BlockRandom {
    fn new(mut seed: u32) -> Self {
        let ring = std::array::from_fn(|_| {
            std::array::from_fn(|_| {
                let value = (seed >> 16) as f32 * (1.0 / 65_536.0);
                seed = seed.wrapping_add(1).wrapping_mul(RANDOM_SEED_FACTOR);
                value
            })
        });
        Self {
            ring,
            first: RANDOM_OFFSET,
            second: RANDOM_BLOCKS - 1,
        }
    }

    fn next(&mut self) -> [f32; SIMD_LANES] {
        let first = self.ring[self.first];
        let second = self.ring[self.second];
        let values = std::array::from_fn(|lane| {
            let sum = first[lane] + second[lane];
            sum - if sum >= 1.0 { 1.0 } else { 0.0 }
        });
        self.ring[self.second] = values;
        self.first = (self.first + RANDOM_BLOCKS - 1) % RANDOM_BLOCKS;
        self.second = (self.second + RANDOM_BLOCKS - 1) % RANDOM_BLOCKS;
        values
    }

    fn sphere_directions(&mut self) -> Result<[[f32; 3]; SIMD_LANES], String> {
        let mut vectors = [[0.0; 3]; SIMD_LANES];
        let mut lengths = [0.0; SIMD_LANES];
        let mut redraw = [true; SIMD_LANES];
        for draw in 0..MAX_SPHERE_DRAWS {
            let x = self.next();
            let y = self.next();
            let z = self.next();
            for lane in 0..SIMD_LANES {
                if redraw[lane] {
                    let [x, y, z] = [x[lane], y[lane], z[lane]].map(|value| value * 2.0 - 1.0);
                    vectors[lane] = [x, y, z];
                    lengths[lane] = x * x + y * y + z * z;
                }
                redraw[lane] = lengths[lane] > 1.0 || draw != 0 && lengths[lane] == 1.0;
            }
            if !redraw.into_iter().any(|active| active) {
                if lengths.contains(&0.0) {
                    return Err("Impact droplet sphere seed produced a zero direction".into());
                }
                for (vector, length) in vectors.iter_mut().zip(lengths) {
                    let estimate = native_math::inverse_sqrt_estimate(length);
                    *vector = vector.map(|value| value * estimate);
                }
                return Ok(vectors);
            }
        }
        Err("Impact droplet sphere seed exceeded the rejection draw limit".into())
    }
}
