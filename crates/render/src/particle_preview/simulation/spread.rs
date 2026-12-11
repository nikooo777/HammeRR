use glam::Vec3;
use source_formats::particle::Property::{Bool, Float, Int, Vector};

use super::noise::VelocityNoise;
use super::{
    BirthControlPoints, Bounds, ColorRandom, EMBER_DRAG, Emission, Fields, Fire, Oscillation,
    Particle, Program, Random, RandomFades, STEP, Sample, Simulation, SpriteProfile, Timeline,
    WorldOffset, fade_out_bounds, operators, validate_continuous, validate_random_force,
    validate_renderer,
};

pub(super) const AUTHORED_CAPACITY: i32 = 1000;
const GROWTH_TIME: f32 = 0.5;
const MAX_EMISSION_RATE: f32 = 10.0;
const MAX_JITTER: f32 = 38.0;
const MAX_Z_OFFSET: f32 = 48.0;
const MAX_HORIZONTAL_SPEED: f32 = 24.0;
const MAX_VERTICAL_SPEED: f32 = 40.0;
const HIERARCHY_INITIALIZER: &str = "Position In CP Hierarchy";

#[derive(Clone, Copy, Debug)]
pub(super) struct Spread {
    rate: f32,
    jitter: f32,
    offset: WorldOffset,
    velocity: VelocityNoise,
}

impl Spread {
    pub(super) fn matches(program: &Program) -> bool {
        program
            .functions
            .get("initializers")
            .is_some_and(|initializers| {
                initializers
                    .iter()
                    .any(|initializer| initializer.name == HIERARCHY_INITIALIZER)
            })
    }

    pub(super) fn compile(
        program: &Program,
        renderer: Fields<'_>,
        material: String,
        capacity: usize,
        max_draw_distance_squared: f32,
    ) -> Result<Simulation, String> {
        validate_renderer(&renderer, 0, 0.1, false, false)?;
        let ([emitter], []) = operators(program, "emitters", ["emit_continuously"], [])?;
        validate_continuous(&emitter, true)?;
        let rate = emitter.float("emission_rate", 0.0..=MAX_EMISSION_RATE, 100.0)?;
        if rate == 0.0 {
            return Err("Ember spread requires a positive continuous emission rate".into());
        }
        emitter.float("emission_duration", 0.0..=0.0, 0.0)?;

        let ([color, lifetime, radius, world_offset, hierarchy, noise], []) = operators(
            program,
            "initializers",
            [
                "Color Random",
                "Lifetime Random",
                "Radius Random",
                "Position Modify Offset Random",
                HIERARCHY_INITIALIZER,
                "Velocity Noise",
            ],
            [],
        )?;
        let profile = SpriteProfile::Embers;
        let color = ColorRandom::compile_spread(color)?;
        let lifetime = exact_bounds(
            lifetime,
            ["lifetime_min", "lifetime_max", "lifetime_random_exponent"],
            Bounds { min: 0.5, max: 2.0 },
            0.0,
        )?;
        let radius = exact_bounds(
            radius,
            ["radius_min", "radius_max", "radius_random_exponent"],
            Bounds { min: 1.0, max: 3.0 },
            1.0,
        )?;
        let spread = Self {
            rate,
            jitter: compile_hierarchy(hierarchy)?,
            offset: compile_offset(world_offset)?,
            velocity: compile_velocity(noise)?,
        };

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
        movement.validate(
            &["gravity"],
            &[
                ("drag", Float(EMBER_DRAG)),
                ("max constraint passes", Int(3)),
            ],
        )?;
        movement.require("drag")?;
        let gravity = movement.vertical("gravity", 0.0..=30.0)?;
        decay.validate(&[], &[])?;
        let fade_out = fade_out_bounds(fade_out, true)?;
        let fades = RandomFades::compile(fade_in, fade_out, Some(profile), false)?;
        Oscillation::validate_alpha(&oscillator)?;
        validate_random_force(program)?;
        let zero = Bounds { min: 0.0, max: 0.0 };
        Ok(Simulation {
            material,
            emission: spread.emission(0),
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
                animation: None,
                radial_speed: zero,
                local_z_speed: zero,
                gravity,
                log_drag: (1.0 - EMBER_DRAG).ln(),
            }),
            world_offset: None,
            ember_alpha_oscillation: true,
            splash: None,
            spread: Some(spread),
            dust: None,
            impact: None,
            vista_smoke: None,
            bubble: None,
        })
    }

    pub(super) fn emission(self, highest: usize) -> Emission {
        Emission::Continuous {
            rate: self.rate * highest.max(1) as f32,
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
        for (index, point) in std::iter::once(source).chain(state.poses.named).enumerate() {
            points.positions[index] = point
                .at_birth(born, [step_start, state.time], state.scene_step)
                .position;
            points.parents[index] = point.parent;
        }
        let random = &mut state.random;
        let color = simulation.sample_color(random, state.poses.tint.rgb());
        let lifetime = simulation.lifetime.at(random.next());
        let radius = simulation.radius.at(random.next());
        let alpha = simulation.alpha.min;
        let position = hierarchy_position(
            &points,
            state.poses.named.len(),
            state.time,
            born,
            self.jitter,
            random,
        );
        let offset = random.world_offset(self.offset.min, self.offset.max);
        let position = position + Vec3::from_array(offset);
        let velocity = self.velocity.velocity(position, born);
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
                sequence: 0,
            },
            previous_offset: previous.to_array(),
            born,
            lifetime,
            initial_radius: radius,
            initial_alpha: alpha,
            initial_color: [0.0; 3],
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
    bounds: Bounds,
    default: f32,
) -> Result<Bounds, String> {
    fields.validate(&[min_key, max_key], &[(exponent_key, Float(1.0))])?;
    fields.float(min_key, bounds.min..=bounds.min, default)?;
    fields.float(max_key, bounds.max..=bounds.max, default)?;
    Ok(bounds)
}

fn compile_hierarchy(hierarchy: Fields<'_>) -> Result<f32, String> {
    hierarchy.validate(
        &["maximum distance"],
        &[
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
    for key in [
        "growth time",
        "use highest supplied end point",
        "distance_bias_absolute_value",
    ] {
        hierarchy.require(key)?;
    }
    hierarchy.float("maximum distance", 0.0..=MAX_JITTER, 0.0)
}

fn compile_offset(offset: Fields<'_>) -> Result<WorldOffset, String> {
    offset.validate(
        &["offset min", "offset max"],
        &[
            ("control_point_number", Int(0)),
            ("offset in local space 0/1", Bool(false)),
            ("offset proportional to radius 0/1", Bool(false)),
        ],
    )?;
    let z = Bounds::new(
        offset.vertical("offset min", 0.0..=MAX_Z_OFFSET)?,
        offset.vertical("offset max", 0.0..=MAX_Z_OFFSET)?,
        offset.label,
    )?;
    Ok(WorldOffset {
        min: [0.0, 0.0, z.min],
        max: [0.0, 0.0, z.max],
    })
}

fn compile_velocity(noise: Fields<'_>) -> Result<VelocityNoise, String> {
    let velocity = VelocityNoise {
        min: velocity_endpoint(&noise, "output minimum", [0.0; 3])?,
        max: velocity_endpoint(&noise, "output maximum", [1.0; 3])?,
        time_scale: noise.float("time noise coordinate scale", 1.0..=1.0, 1.0)?,
        spatial_scale: noise.float("spatial noise coordinate scale", 0.01..=1.0, 0.01)?,
    };
    velocity.validate_world(&noise)?;
    if velocity
        .min
        .iter()
        .zip(velocity.max)
        .any(|(&min, max)| min > max)
    {
        return Err(
            "Ember spread velocity noise maximum must be at least the minimum on every axis".into(),
        );
    }
    Ok(velocity)
}

fn velocity_endpoint(noise: &Fields<'_>, key: &str, default: [f32; 3]) -> Result<[f32; 3], String> {
    let vector = match noise.values.get(key) {
        Some(Vector(vector)) => *vector,
        None => default,
        _ => return Err(format!("{} requires a vector {key}", noise.label)),
    };
    let horizontal = -MAX_HORIZONTAL_SPEED..=MAX_HORIZONTAL_SPEED;
    let vertical = 0.0..=MAX_VERTICAL_SPEED;
    if !horizontal.contains(&vector[0])
        || !horizontal.contains(&vector[1])
        || !vertical.contains(&vector[2])
        || vector.iter().any(|value| value.is_subnormal())
    {
        return Err(format!(
            "{} requires {key} within ±{MAX_HORIZONTAL_SPEED} on X/Y and 0–{MAX_VERTICAL_SPEED} on Z",
            noise.label,
        ));
    }
    Ok(vector)
}
