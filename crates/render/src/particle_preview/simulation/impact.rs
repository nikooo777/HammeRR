use std::ops::RangeInclusive;

use source_formats::particle::Property::{Float, Int, Vector};
use source_formats::vtf::ParticleAnimatedAtlas;

use super::dust::FadeAndDecay;
use super::{
    Bounds, ColorRandom, Emission, Fields, MAX_SPRITE_ANIMATION_RATE, Particle, Program, Random,
    SIMD_LANES, Sample, Simulation, SpriteRate, Timeline, advance_position, alpha_bounds,
    has_initializer_order, native_math, operators, quantize_color, validate_renderer,
    validate_sphere,
};

const RANDOM_LIFETIME_INITIALIZERS: [&str; 7] = [
    "Position Within Sphere Random",
    "Sequence Random",
    "Rotation Random",
    "Color Random",
    "Alpha Random",
    "Radius Random",
    "Lifetime Random",
];
const SEQUENCE_LIFETIME_INITIALIZERS: [&str; 8] = [
    "Position Within Sphere Random",
    "Color Random",
    "Radius Random",
    "Sequence Random",
    "Rotation Random",
    "Alpha Random",
    "lifetime from sequence",
    "Rotation Yaw Flip Random",
];
const MIN_SEQUENCE_FPS: f32 = 4.0;
const MAX_SEQUENCE_FPS: f32 = 120.0;
const MAX_IMPACT_PARTICLES: usize = 64;
const MAX_SEQUENCE: i32 = 63;
const MIN_BLOCK_BURST: usize = 16;
const MAX_SPHERE_DRAWS: usize = 128;
const RANDOM_BLOCKS: usize = 55;
const RANDOM_OFFSET: usize = 23;
const RANDOM_SEED_FACTOR: u32 = 3_141_592_621;

#[derive(Debug)]
pub(super) struct Impact {
    animation_rate: SpriteRate,
    sequence_lifetime: Option<SequenceLifetime>,
    sequence_min: u8,
    sequence_max: u8,
    radial_speed: Bounds,
    local_forward_speed: Bounds,
    local_up_speed: Bounds,
    gravity: f32,
    log_drag: f32,
    fade: FadeAndDecay,
}

#[derive(Debug)]
struct SequenceLifetime {
    fps: f32,
    yaw_flip_probability: f32,
    seconds: Box<[f32]>,
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    RandomLifetime,
    SequenceLifetime,
}

impl Kind {
    pub(super) fn classify(program: &Program) -> Option<Self> {
        if has_initializer_order(program, &RANDOM_LIFETIME_INITIALIZERS, &[]) {
            Some(Self::RandomLifetime)
        } else if has_initializer_order(program, &SEQUENCE_LIFETIME_INITIALIZERS, &[]) {
            Some(Self::SequenceLifetime)
        } else {
            None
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
        if capacity > MAX_IMPACT_PARTICLES {
            return Err(format!(
                "Impact droplet definition requires at most {MAX_IMPACT_PARTICLES} particles"
            ));
        }
        let uses_sequence_lifetime = matches!(self, Self::SequenceLifetime);
        let animation_rate = if uses_sequence_lifetime {
            renderer.require("animation rate")?;
            renderer.require("use animation rate as fps")?;
            renderer.float("animation rate", MIN_SEQUENCE_FPS..=MAX_SEQUENCE_FPS, 30.0)?
        } else {
            renderer.float("animation rate", 0.0..=MAX_SPRITE_ANIMATION_RATE, 0.1)?
        };
        validate_renderer(&renderer, 0, animation_rate, false, uses_sequence_lifetime)?;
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

        let (position, sequence, rotation, color, alpha, radius, lifetime, yaw_flip) = match self {
            Self::RandomLifetime => {
                let ([position, sequence, rotation, color, alpha, radius, lifetime], []) =
                    operators(program, "initializers", RANDOM_LIFETIME_INITIALIZERS, [])?;
                (
                    position, sequence, rotation, color, alpha, radius, lifetime, None,
                )
            }
            Self::SequenceLifetime => {
                let (
                    [
                        position,
                        color,
                        radius,
                        sequence,
                        rotation,
                        alpha,
                        lifetime,
                        yaw_flip,
                    ],
                    [],
                ) = operators(program, "initializers", SEQUENCE_LIFETIME_INITIALIZERS, [])?;
                (
                    position,
                    sequence,
                    rotation,
                    color,
                    alpha,
                    radius,
                    lifetime,
                    Some(yaw_flip),
                )
            }
        };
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
            radius.float("radius_min", 0.01..=32.0, 1.0)?,
            radius.float("radius_max", 0.01..=32.0, 1.0)?,
            radius.label,
        )?;
        let (lifetime, sequence_lifetime) = if let Some(yaw_flip) = yaw_flip {
            lifetime.validate(&["frames per second"], &[])?;
            lifetime.require("frames per second")?;
            let fps = lifetime.float(
                "frames per second",
                MIN_SEQUENCE_FPS..=MAX_SEQUENCE_FPS,
                30.0,
            )?;
            yaw_flip.validate(&["flip percentage"], &[])?;
            yaw_flip.require("flip percentage")?;
            let yaw_flip_probability = yaw_flip.float("flip percentage", 0.0..=1.0, 0.5)?;
            (
                zero,
                Some(SequenceLifetime {
                    fps,
                    yaw_flip_probability,
                    seconds: Box::default(),
                }),
            )
        } else {
            lifetime.validate(
                &["lifetime_min", "lifetime_max"],
                &[("lifetime_random_exponent", Float(1.0))],
            )?;
            let lifetime = Bounds::new(
                lifetime.float("lifetime_min", 0.05..=5.0, 1.0)?,
                lifetime.float("lifetime_max", 0.05..=5.0, 1.0)?,
                lifetime.label,
            )?;
            (lifetime, None)
        };
        let (movement, fade) = if uses_sequence_lifetime {
            let ([fade, movement], []) = operators(
                program,
                "operators",
                ["Alpha Fade and Decay", "Movement Basic"],
                [],
            )?;
            (movement, fade)
        } else {
            let ([movement, fade], []) = operators(
                program,
                "operators",
                ["Movement Basic", "Alpha Fade and Decay"],
                [],
            )?;
            (movement, fade)
        };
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
            vista_smoke: None,
            impact: Some(Impact {
                animation_rate: if uses_sequence_lifetime {
                    SpriteRate::FramesPerSecond(animation_rate)
                } else {
                    SpriteRate::CyclesPerSecond(animation_rate)
                },
                sequence_lifetime,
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
}

impl Impact {
    pub(super) fn animation_rate(&self) -> SpriteRate {
        self.animation_rate
    }

    pub(super) fn sequences(&self) -> RangeInclusive<u8> {
        self.sequence_min..=self.sequence_max
    }

    pub(super) fn bind_sequence_lifetimes(
        &mut self,
        atlas: Option<&ParticleAnimatedAtlas>,
    ) -> Result<(), String> {
        let sequences = self.sequences();
        let Some(lifetime) = &mut self.sequence_lifetime else {
            return Ok(());
        };
        let atlas = atlas.ok_or("Impact droplet lifetime requires a mounted particle sheet")?;
        lifetime.seconds = sequences
            .map(|sequence| {
                atlas
                    .sequence(sequence)
                    .map(|sheet| f32::from(sheet.frame_count()) / lifetime.fps)
                    .ok_or_else(|| {
                        format!("Impact droplet sheet has no lifetime for sequence {sequence}")
                    })
            })
            .collect::<Result<_, _>>()?;
        Ok(())
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.sequence_lifetime
            .as_ref()
            .map_or(0, |lifetime| size_of_val(lifetime.seconds.as_ref()))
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
        let fade_first = self.sequence_lifetime.is_some();
        if fade_first {
            self.fade_and_decay(state);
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
        if !fade_first {
            self.fade_and_decay(state);
        }
        Ok(())
    }

    fn fade_and_decay(&self, state: &mut Timeline<'_>) {
        let time = state.time;
        state.particles.retain_mut(|particle| {
            particle.sample.age = time - particle.born;
            if particle.sample.age >= particle.lifetime {
                return false;
            }
            self.fade.apply(particle);
            true
        });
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
        let mut births = InitializerDraws {
            blocks,
            tail,
            block_random,
            scalar_random,
        };
        let apply_color = |particle: &mut Particle, fraction| {
            particle.initial_color = color.sample(fraction, [1.0; 3]);
            particle.sample.color = quantize_color(particle.initial_color);
        };
        let apply_radius = |particle: &mut Particle, fraction| {
            particle.initial_radius = simulation.radius.at(fraction);
            particle.sample.radius = particle.initial_radius;
        };
        let uses_sequence_lifetime = self.sequence_lifetime.is_some();
        if uses_sequence_lifetime {
            births.fill(apply_color);
            births.fill(apply_radius);
        }
        births.sequence(self.sequence_min, self.sequence_max);
        births.fill(|particle, fraction| {
            particle.sample.rotation = fraction * std::f32::consts::TAU;
        });
        if !uses_sequence_lifetime {
            births.fill(apply_color);
        }
        births.fill(|particle, fraction| {
            particle.initial_alpha = simulation.alpha.at(fraction);
            particle.sample.alpha = particle.initial_alpha;
        });
        if let Some(lifetime) = &self.sequence_lifetime {
            for particle in births.blocks.iter_mut().chain(&mut *births.tail) {
                let index = usize::from(particle.sample.sequence - self.sequence_min);
                particle.lifetime = *lifetime
                    .seconds
                    .get(index)
                    .ok_or("Impact droplet sheet lifetime is missing")?;
            }
            for particle in births.blocks.iter_mut().chain(&mut *births.tail) {
                if births.scalar_random.next() < lifetime.yaw_flip_probability {
                    particle.sample.yaw += std::f32::consts::PI;
                }
            }
        } else {
            births.fill(apply_radius);
            births.fill(|particle, fraction| {
                particle.lifetime = simulation.lifetime.at(fraction);
            });
        }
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

struct InitializerDraws<'a> {
    blocks: &'a mut [Particle],
    tail: &'a mut [Particle],
    block_random: BlockRandom,
    scalar_random: &'a mut Random,
}

impl InitializerDraws<'_> {
    fn fill(&mut self, mut apply: impl FnMut(&mut Particle, f32)) {
        for block in self.blocks.as_chunks_mut::<SIMD_LANES>().0 {
            for (particle, fraction) in block.iter_mut().zip(self.block_random.next()) {
                apply(particle, fraction);
            }
        }
        for particle in &mut *self.tail {
            apply(particle, self.scalar_random.next());
        }
    }

    fn sequence(&mut self, min: u8, max: u8) {
        let span = f32::from(max - min);
        let first = f32::from(min);
        for block in self.blocks.as_chunks_mut::<SIMD_LANES>().0 {
            for (particle, fraction) in block.iter_mut().zip(self.block_random.next()) {
                particle.sample.sequence = (first + span * fraction) as u8;
            }
        }
        for particle in &mut *self.tail {
            particle.sample.sequence = min + ((span + 1.0) * self.scalar_random.next()) as u8;
        }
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
