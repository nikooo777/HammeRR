use glam::Vec3;
use source_formats::particle::Property::{Bool, Float, Int, Vector};

use super::noise::VelocityNoise;
use super::{
    BirthControlPoints, Bounds, ColorRandom, EMBER_DRAG, Emission, Fields, Fire, Oscillation,
    Particle, Program, Property, Random, RandomFades, STEP, Sample, Simulation, SpriteProfile,
    Timeline, WorldOffset, fade_out_bounds, operators, validate_continuous, validate_random_force,
    validate_renderer, validate_world_offset,
};

pub(super) const AUTHORED_CAPACITY: i32 = 1000;
const MATERIAL: &str = "materials/particle/particle_glow_05_additive.vmt";
const GROWTH_TIME: f32 = 0.5;

#[derive(Clone, Copy, Debug)]
pub(super) enum Spread {
    Small,
    Medium,
}

struct Parameters {
    rate: f32,
    gravity: f32,
    jitter: f32,
    offset: WorldOffset,
    velocity: VelocityNoise,
}

impl Spread {
    pub(super) fn classify(name: &str) -> Option<Self> {
        match name {
            "env_embers_small_spread" => Some(Self::Small),
            "env_embers_medium_spread" => Some(Self::Medium),
            _ => None,
        }
    }

    fn parameters(self) -> Parameters {
        match self {
            Self::Small => Parameters {
                rate: 8.0,
                gravity: 20.0,
                jitter: 9.0,
                offset: WorldOffset {
                    min: [0.0, 0.0, 16.0],
                    max: [0.0, 0.0, 24.0],
                },
                velocity: VelocityNoise {
                    min: [-16.0, -16.0, 17.0],
                    max: [16.0, 16.0, 24.0],
                    spatial_scale: 1.0,
                    time_scale: 1.0,
                },
            },
            Self::Medium => Parameters {
                rate: 10.0,
                gravity: 30.0,
                jitter: 38.0,
                offset: WorldOffset {
                    min: [0.0, 0.0, 32.0],
                    max: [0.0, 0.0, 48.0],
                },
                velocity: VelocityNoise {
                    min: [-24.0, -24.0, 24.0],
                    max: [24.0, 24.0, 40.0],
                    spatial_scale: 0.01,
                    time_scale: 1.0,
                },
            },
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
        if material != MATERIAL {
            return Err("Ember spread requires the stock additive glow material".into());
        }
        validate_renderer(&renderer, 0, 0.1, false, false)?;
        let Parameters {
            rate,
            gravity,
            jitter,
            offset,
            velocity,
        } = self.parameters();
        let ([emitter], []) = operators(program, "emitters", ["emit_continuously"], [])?;
        validate_continuous(&emitter, true)?;
        emitter.float("emission_rate", rate..=rate, 100.0)?;
        emitter.float("emission_duration", 0.0..=0.0, 0.0)?;

        let ([color, lifetime, radius, world_offset, hierarchy, noise], []) = operators(
            program,
            "initializers",
            [
                "Color Random",
                "Lifetime Random",
                "Radius Random",
                "Position Modify Offset Random",
                "Position In CP Hierarchy",
                "Velocity Noise",
            ],
            [],
        )?;
        let profile = SpriteProfile::Embers;
        let color = ColorRandom::compile(color, Some(profile))?;
        let lifetime = exact_bounds(
            lifetime,
            ["lifetime_min", "lifetime_max", "lifetime_random_exponent"],
            0.5,
            2.0,
        )?;
        let radius = exact_bounds(
            radius,
            ["radius_min", "radius_max", "radius_random_exponent"],
            1.0,
            3.0,
        )?;
        validate_world_offset(world_offset, offset.min, offset.max)?;
        exact(
            &hierarchy,
            &[
                ("maximum distance", Float(jitter)),
                ("bulge", Float(0.0)),
                ("start control point number", Int(0)),
                ("end control point number", Int(1)),
                (
                    "bulge control 0=random 1=orientation of start pnt 2=orientation of end point",
                    Int(0),
                ),
                ("mid point position", Float(0.5)),
                ("growth time", Float(GROWTH_TIME)),
                ("use highest supplied end point", Bool(true)),
                ("distance_bias", Vector([1.0; 3])),
                ("distance_bias_absolute_value", Vector([0.0, 0.0, 1.0])),
            ],
        )?;
        velocity.validate(noise)?;

        let ([movement, fade_in, decay, fade_out, oscillator], []) = operators(
            program,
            "operators",
            [
                "Movement Basic",
                "Alpha Fade In Random",
                "Lifespan Decay",
                "Alpha Fade Out Random",
                "Oscillate Scalar",
            ],
            [],
        )?;
        exact(
            &movement,
            &[
                ("gravity", Vector([0.0, 0.0, gravity])),
                ("drag", Float(EMBER_DRAG)),
                ("max constraint passes", Int(3)),
            ],
        )?;
        decay.validate(&[], &[])?;
        let fade_out = fade_out_bounds(fade_out, true)?;
        let fades = RandomFades::compile(fade_in, fade_out, Some(profile), false)?;
        Oscillation::validate_alpha(&oscillator)?;
        validate_random_force(program)?;
        let zero = Bounds { min: 0.0, max: 0.0 };
        Ok(Simulation {
            material,
            emission: self.emission(0),
            max_draw_distance_squared,
            capacity,
            lifetime,
            alpha: Bounds { min: 1.0, max: 1.0 },
            radius,
            distance: zero,
            positive_z: true,
            radius_scale: None,
            color: Some(color),
            random_rotation: false,
            rotate_before_position: false,
            random_fades: Some(fades),
            fire: Some(Fire {
                profile,
                radial_speed: zero,
                local_z_speed: zero,
                gravity,
                log_drag: (1.0 - EMBER_DRAG).ln(),
            }),
            world_offset: None,
            ember_alpha_oscillation: true,
            splash: None,
            spread: Some(self),
        })
    }

    pub(super) fn emission(self, highest: usize) -> Emission {
        Emission::Continuous {
            rate: self.parameters().rate * highest.max(1) as f32,
            duration: 0.0,
        }
    }

    pub(super) fn maximum_live(self, highest: usize, lifetime: Bounds) -> usize {
        self.emission(highest).pre_decay_peak(Bounds {
            min: lifetime.min,
            max: lifetime.max + 2.0 * STEP,
        })
    }

    pub(super) fn spawn(
        self,
        simulation: &Simulation,
        state: &mut Timeline<'_>,
        born: f32,
        step_start: f32,
    ) {
        let source = state.poses.source;
        let mut points = BirthControlPoints {
            positions: [Vec3::ZERO; super::MAX_NAMED_CONTROL_POINTS + 1],
            parents: [0; super::MAX_NAMED_CONTROL_POINTS + 1],
        };
        for (index, point) in std::iter::once(source)
            .chain(state.poses.named.iter().copied())
            .enumerate()
        {
            points.positions[index] = point.at_birth(born, step_start, state.time).position;
            points.parents[index] = point.parent;
        }
        let random = &mut state.random;
        let color = simulation.sample_color(random);
        let lifetime = simulation.lifetime.at(random.next());
        let radius = simulation.radius.at(random.next());
        let alpha = simulation.alpha.min;
        let parameters = self.parameters();
        let position = hierarchy_position(
            &points,
            state.poses.named.len(),
            state.time,
            born,
            parameters.jitter,
            random,
        );
        let offset = random.world_offset(parameters.offset.min, parameters.offset.max);
        let position = position + Vec3::from_array(offset);
        let velocity = parameters.velocity.velocity(position, born);
        let offset = position - source.position;
        let previous = offset - velocity * state.previous_dt;
        let sequence = state.spawned;
        let fade = simulation
            .random_fades
            .as_ref()
            .map(|fades| fades.sample(random, sequence, [1, 3]));
        state.particles.push(Particle {
            sample: Sample {
                offset: offset.to_array(),
                age: 0.0,
                radius,
                alpha,
                rotation: 0.0,
                yaw: 0.0,
                color,
            },
            previous_offset: previous.to_array(),
            born,
            lifetime,
            initial_radius: radius,
            initial_alpha: alpha,
            fade,
            oscillation: Some(Oscillation::alpha_sample(random, sequence)),
        });
        state.spawned += 1;
    }
}

fn hierarchy_position(
    points: &BirthControlPoints,
    highest: usize,
    time: f32,
    born: f32,
    distance: f32,
    random: &mut Random,
) -> Vec3 {
    let (upper, end_scale) = if time > GROWTH_TIME || highest == 0 {
        (highest, 1.0)
    } else {
        let progress = (born / GROWTH_TIME).clamp(0.0, 1.0);
        let extent = 1.0 + (highest as f32 - 1.0) * progress;
        (extent as usize, extent / highest as f32 * progress)
    };
    let lower = upper.min(1);
    let end = lower + ((upper - lower + 1) as f32 * random.next()) as usize;
    let start_pos = points.positions[usize::from(points.parents[end])];
    let end_pos = points.positions[end];
    let mid_pos = start_pos + (end_pos - start_pos) * 0.5;
    let t = random.next();
    let lower = start_pos + (mid_pos - start_pos) * t;
    // The growth initializer scales the world endpoint after constructing the midpoint.
    let point = ((end_pos * end_scale - mid_pos) * t + (mid_pos - lower)) * t + lower;
    let [x, y, z] =
        std::array::from_fn(|axis| (2.0 * distance) * random.at(axis as u32) - distance);
    random.skip(1);
    point + Vec3::new(x, y, z.abs())
}

fn exact_bounds(
    fields: Fields<'_>,
    [min_key, max_key, exponent_key]: [&str; 3],
    min: f32,
    max: f32,
) -> Result<Bounds, String> {
    exact(
        &fields,
        &[
            (min_key, Float(min)),
            (max_key, Float(max)),
            (exponent_key, Float(1.0)),
        ],
    )?;
    Ok(Bounds { min, max })
}

fn exact(fields: &Fields<'_>, values: &[(&str, Property)]) -> Result<(), String> {
    fields.validate(&[], values)?;
    for &(key, _) in values {
        fields.require(key)?;
    }
    Ok(())
}
