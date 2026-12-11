use std::ops::RangeInclusive;

use glam::Vec3;
use source_formats::particle::Property::{Bool, Color, Float, Int, Vector};

use super::CardKind;
use super::{
    Bounds, ColorRandom, Emission, Fade, Fields, MAX_SPRITE_ANIMATION_RATE, MIN_PADDING, Particle,
    Program, Sample, Simulation, Timeline, WATER_MAX_PADDING, WorldOffset, advance_position,
    alpha_bounds, fade_out_bounds, has_initializer_order, native_math, operators, quantize_color,
    validate_renderer, validate_world_offset,
};

const DUST_INITIALIZERS: [&str; 7] = [
    "Lifetime Random",
    "Radius Random",
    "Sequence Random",
    "Rotation Random",
    "Color Random",
    "Alpha Random",
    "Position Within Sphere Random",
];
const SMOKE_INITIALIZERS: [&str; 8] = [
    "Lifetime Random",
    "Radius Random",
    "Color Random",
    "Sequence Random",
    "Rotation Random",
    "Alpha Random",
    "Position Within Sphere Random",
    "Position Modify Offset Random",
];
const BOX_SMOKE_INITIALIZERS: [&str; 7] = [
    "Lifetime Random",
    "Radius Random",
    "Color Random",
    "Sequence Random",
    "Rotation Random",
    "Alpha Random",
    "Position Within Box Random",
];

const MAX_SEQUENCE: i32 = 63;
const FADE_OUT_RANDOM_OFFSET: u32 = 3 * super::OPERATOR_RANDOM_STRIDE;

#[derive(Debug)]
pub(super) struct Dust {
    sequence_min: u8,
    sequence_max: u8,
    radial_speed: Bounds,
    dynamics: Dynamics,
    gravity: [f32; 3],
    log_drag: f32,
}

#[derive(Debug)]
enum Dynamics {
    Instantaneous(Bounds),
    Continuous(Smoke),
}

#[derive(Debug)]
struct Smoke {
    spawn: SmokeSpawn,
    alpha: FadeAndDecay,
    color: [f32; 3],
    color_start: f32,
    color_scale: f32,
    roll_speed: f32,
    twist_z: Twist,
    twist_x: Option<Twist>,
}

#[derive(Debug)]
enum SmokeSpawn {
    Sphere {
        local_z: [f32; 2],
        offset: WorldOffset,
    },
    Box(WorldOffset),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum TwistAxis {
    Z,
    X,
}

#[derive(Debug)]
pub(super) struct Twist {
    axis: TwistAxis,
    amount: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Dust,
    Smoke,
    BoxSmoke,
}

impl Kind {
    pub(super) fn classify(program: &Program) -> Option<Self> {
        if has_initializer_order(program, &DUST_INITIALIZERS, &[]) {
            Some(Self::Dust)
        } else if has_initializer_order(program, &SMOKE_INITIALIZERS, &[]) {
            Some(Self::Smoke)
        } else if has_initializer_order(program, &BOX_SMOKE_INITIALIZERS, &[]) {
            Some(Self::BoxSmoke)
        } else {
            None
        }
    }

    pub(super) fn bounds_padding(self) -> ([f32; 3], [f32; 3]) {
        match self {
            Self::Dust => (MIN_PADDING, WATER_MAX_PADDING),
            Self::Smoke => ([-32.0, -32.0, -10.0], [32.0, 32.0, 200.0]),
            Self::BoxSmoke => (MIN_PADDING, [10.0, 10.0, 500.0]),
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
        let animation_rate =
            renderer.float("animation rate", 0.0..=MAX_SPRITE_ANIMATION_RATE, 0.1)?;
        let fit_lifetime = matches!(
            renderer.values.get("animation_fit_lifetime"),
            Some(Bool(true))
        );
        validate_renderer(&renderer, 0, animation_rate, fit_lifetime, false)?;
        let emission = Emission::compile(program, None, false)?;
        if self != Self::Dust && !matches!(emission, Emission::Continuous { duration: 0.0, .. }) {
            return Err("Smoke particle preview requires continuous emission".into());
        }
        let (lifetime, radius, sequence, rotation, color, alpha, position, offset) = match self {
            Self::Dust => {
                if !matches!(emission, Emission::Instantaneous { count: 1 }) {
                    return Err("Dust particle preview requires one instantaneous particle".into());
                }
                let ([lifetime, radius, sequence, rotation, color, alpha, position], []) =
                    operators(program, "initializers", DUST_INITIALIZERS, [])?;
                (
                    lifetime, radius, sequence, rotation, color, alpha, position, None,
                )
            }
            Self::Smoke => {
                let (
                    [
                        lifetime,
                        radius,
                        color,
                        sequence,
                        rotation,
                        alpha,
                        position,
                        offset,
                    ],
                    [],
                ) = operators(program, "initializers", SMOKE_INITIALIZERS, [])?;
                (
                    lifetime,
                    radius,
                    sequence,
                    rotation,
                    color,
                    alpha,
                    position,
                    Some(offset),
                )
            }
            Self::BoxSmoke => {
                let ([lifetime, radius, color, sequence, rotation, alpha, position], []) =
                    operators(program, "initializers", BOX_SMOKE_INITIALIZERS, [])?;
                (
                    lifetime, radius, sequence, rotation, color, alpha, position, None,
                )
            }
        };
        lifetime.validate(
            &["lifetime_min", "lifetime_max"],
            &[("lifetime_random_exponent", Float(1.0))],
        )?;
        lifetime.require("lifetime_min")?;
        lifetime.require("lifetime_max")?;
        let maximum_lifetime = if self == Self::BoxSmoke {
            super::MAX_SECONDS
        } else {
            5.0
        };
        let lifetime = Bounds::new(
            lifetime.float("lifetime_min", 0.05..=maximum_lifetime, 1.0)?,
            lifetime.float("lifetime_max", 0.05..=maximum_lifetime, 1.0)?,
            lifetime.label,
        )?;
        radius.validate(
            &["radius_min", "radius_max"],
            &[("radius_random_exponent", Float(1.0))],
        )?;
        radius.require("radius_min")?;
        radius.require("radius_max")?;
        let radius_min = radius.float("radius_min", 0.01..=64.0, 1.0)?;
        let radius_max = radius.float("radius_max", 0.01..=64.0, 1.0)?;
        let radius = if self == Self::BoxSmoke {
            Bounds {
                min: radius_min,
                max: radius_max,
            }
        } else {
            Bounds::new(radius_min, radius_max, radius.label)?
        };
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
        let (distance, radial_speed, spawn) = if self == Self::BoxSmoke {
            position.validate(&["min", "max"], &[("control point number", Int(0))])?;
            let region = position_bounds(&position, "min", "max")?;
            let zero = Bounds { min: 0.0, max: 0.0 };
            (zero, zero, Some(SmokeSpawn::Box(region)))
        } else {
            let (distance, radial_speed, local_z) = sphere_spawn(position, self)?;
            let spawn = offset
                .map(|fields| -> Result<SmokeSpawn, String> {
                    let offset = position_bounds(&fields, "offset min", "offset max")?;
                    validate_world_offset(fields, offset.min, offset.max)?;
                    Ok(SmokeSpawn::Sphere { local_z, offset })
                })
                .transpose()?;
            (distance, radial_speed, spawn)
        };
        let (movement, scale, dynamics) = if let Some(spawn) = spawn {
            let ([fade, movement, scale, roll, color], []) = operators(
                program,
                "operators",
                [
                    "Alpha Fade and Decay",
                    "Movement Basic",
                    "Radius Scale",
                    "Rotation Spin Roll",
                    "Color Fade",
                ],
                [],
            )?;
            let ([twist_z], [twist_x]) = operators(
                program,
                "forces",
                ["twist around axis"],
                ["twist around axis"],
            )?;
            let twist_z = Twist::compile(twist_z, TwistAxis::Z)?;
            let twist_x = twist_x
                .map(|fields| Twist::compile(fields, TwistAxis::X))
                .transpose()?;
            (
                movement,
                scale,
                Dynamics::Continuous(Smoke::compile(spawn, fade, roll, color, twist_z, twist_x)?),
            )
        } else {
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
            decay.validate(&[], &[])?;
            (
                movement,
                scale,
                Dynamics::Instantaneous(fade_out_bounds(fade_out, true)?),
            )
        };
        movement.validate(&["drag", "gravity"], &[("max constraint passes", Int(3))])?;
        let gravity = if self == Self::BoxSmoke {
            match movement.values.get("gravity") {
                None => [0.0; 3],
                Some(Vector(gravity))
                    if gravity.iter().all(|&value| {
                        (-128.0..=128.0).contains(&value) && !value.is_subnormal()
                    }) =>
                {
                    *gravity
                }
                _ => {
                    return Err(
                        "Smoke gravity requires finite XYZ components within 128 units".into(),
                    );
                }
            }
        } else {
            [0.0, 0.0, movement.vertical("gravity", -128.0..=128.0)?]
        };
        let drag = movement.float("drag", 0.0..=0.5, 0.0)?;
        let maximum_radius = radius.min.max(radius.max);
        let radius_scale = if self == Self::BoxSmoke {
            super::RadiusScale::compile(scale, maximum_radius, 1.0..=2.0, 16.0)?
        } else {
            super::RadiusScale::compile_water(scale, emission, maximum_radius, false)?
        };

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
            impact: None,
            vista_smoke: None,
            bubble: None,
            dust: Some(Dust {
                sequence_min: sequence_min as u8,
                sequence_max: sequence_max as u8,
                radial_speed,
                dynamics,
                gravity,
                log_drag: (1.0 - drag).ln(),
            }),
        })
    }
}

impl Dust {
    fn kind(&self) -> Kind {
        match &self.dynamics {
            Dynamics::Instantaneous(_) => Kind::Dust,
            Dynamics::Continuous(Smoke {
                spawn: SmokeSpawn::Box(_),
                ..
            }) => Kind::BoxSmoke,
            Dynamics::Continuous(_) => Kind::Smoke,
        }
    }

    pub(super) fn bounds_padding(&self) -> ([f32; 3], [f32; 3]) {
        self.kind().bounds_padding()
    }

    pub(super) fn sprite_card_kind(&self) -> CardKind {
        match self.kind() {
            Kind::Dust => CardKind::Dust,
            Kind::Smoke | Kind::BoxSmoke => CardKind::Smoke,
        }
    }

    pub(super) fn uses_launch_orientation(&self) -> bool {
        matches!(
            &self.dynamics,
            Dynamics::Continuous(Smoke { spawn: SmokeSpawn::Sphere { local_z, .. }, .. })
                if *local_z != [0.0; 2]
        )
    }

    pub(super) fn movement(&self) -> (f32, f32) {
        (self.gravity[2], self.log_drag)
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
        let light = state.poses.tint.rgb();
        let smoke = match &self.dynamics {
            Dynamics::Instantaneous(_) => None,
            Dynamics::Continuous(smoke) => Some(smoke),
        };
        let early_color = smoke.map(|_| simulation.sample_color_rgb(random, light));
        let sequence_span = f32::from(self.sequence_max + 1 - self.sequence_min);
        let sequence = self.sequence_min + (sequence_span * random.next()) as u8;
        let rotation = random.rotation();
        let initial_color =
            early_color.unwrap_or_else(|| simulation.sample_color_rgb(random, light));
        let alpha = simulation.alpha.at(random.next());
        let source = state.poses.source;
        let pose = source.at_birth(born, [step_start, state.time], state.scene_step);
        let origin = pose.position - source.position;
        let smoke_spawn = smoke.map(|smoke| &smoke.spawn);
        let (offset, previous_offset) = if let Some(SmokeSpawn::Box(region)) = smoke_spawn {
            let position = origin + Vec3::from_array(random.world_offset(region.min, region.max));
            (position, position)
        } else {
            let (offset, direction) = random.sphere(simulation.distance, false, false, 1.0);
            let radial_speed = if self.radial_speed.max > 0.0 {
                self.radial_speed.at(random.next())
            } else {
                0.0
            };
            let mut offset = origin + Vec3::from_array(offset);
            let mut velocity = Vec3::from_array(direction) * radial_speed;
            if let Some(SmokeSpawn::Sphere { local_z, .. }) = smoke_spawn {
                random.skip(2);
                let [first, last] = *local_z;
                velocity += pose.up * ((last - first) * random.next() + first);
            }
            let mut previous_offset = offset - velocity * state.previous_dt;
            if let Some(SmokeSpawn::Sphere {
                offset: world_offset,
                ..
            }) = smoke_spawn
            {
                let delta =
                    Vec3::from_array(random.world_offset(world_offset.min, world_offset.max));
                offset += delta;
                previous_offset += delta;
            }
            (offset, previous_offset)
        };
        let fade = match self.dynamics {
            Dynamics::Instantaneous(fade_out) => Some(Fade {
                fade_in: 0.0,
                fade_out: fade_out.at(random.for_operator(state.spawned, FADE_OUT_RANDOM_OFFSET)),
            }),
            Dynamics::Continuous(_) => None,
        };
        state.particles.push(Particle {
            sample: Sample {
                offset: offset.to_array(),
                age: 0.0,
                radius,
                alpha,
                rotation,
                yaw: 0.0,
                color: quantize_color(initial_color),
                sequence,
            },
            previous_offset: previous_offset.to_array(),
            born,
            lifetime,
            initial_radius: radius,
            initial_alpha: alpha,
            initial_color,
            fade,
            oscillation: None,
        });
        state.spawned += 1;
    }

    pub(super) fn step_smoke(
        &self,
        simulation: &Simulation,
        state: &mut Timeline<'_>,
        dt: f32,
    ) -> bool {
        let Dynamics::Continuous(smoke) = &self.dynamics else {
            return false;
        };
        let time = state.time;
        state.particles.retain_mut(|particle| {
            particle.sample.age = time - particle.born;
            if particle.sample.age >= particle.lifetime {
                return false;
            }
            smoke.alpha.apply(particle);
            true
        });
        let dt_ratio = (dt / state.previous_dt) * (dt * 29.999998 * self.log_drag).exp();
        let dt_squared = dt * dt;
        let source = state.poses.source;
        let force_origin = source.at(state.scene_step[1]).position - source.position;
        for particle in &mut state.particles {
            let offset = Vec3::from_array(particle.sample.offset) - force_origin;
            let mut acceleration = self.gravity;
            smoke.twist_z.accumulate(offset, &mut acceleration);
            if let Some(twist) = &smoke.twist_x {
                twist.accumulate(offset, &mut acceleration);
            }
            advance_position(particle, acceleration, dt_ratio, dt_squared, true);
            let life = particle.sample.age * native_math::reciprocal(particle.lifetime);
            if let Some(scale) = &simulation.radius_scale {
                scale.apply(particle, life);
            }
            particle.sample.rotation += smoke.roll_speed * dt;
            if particle.sample.rotation >= std::f32::consts::TAU {
                particle.sample.rotation -= std::f32::consts::TAU;
            }
            smoke.fade_color(particle);
        }
        state.previous_dt = dt;
        true
    }
}

fn sphere_spawn(position: Fields<'_>, kind: Kind) -> Result<(Bounds, Bounds, [f32; 2]), String> {
    position.validate(
        &[
            "distance_min",
            "distance_max",
            "speed_min",
            "speed_max",
            "speed_in_local_coordinate_system_min",
            "speed_in_local_coordinate_system_max",
        ],
        &[
            ("control_point_number", Int(0)),
            ("create in model", Int(0)),
            ("bias in local system", Bool(false)),
            ("distance_bias", Vector([1.0; 3])),
            ("distance_bias_absolute_value", Vector([0.0; 3])),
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
    let local_speed_range = if kind == Kind::Smoke {
        -64.0..=64.0
    } else {
        0.0..=0.0
    };
    let local_z = [
        position.vertical(
            "speed_in_local_coordinate_system_min",
            local_speed_range.clone(),
        )?,
        position.vertical("speed_in_local_coordinate_system_max", local_speed_range)?,
    ];
    Ok((distance, radial_speed, local_z))
}

pub(super) fn position_bounds(
    fields: &Fields<'_>,
    min_key: &str,
    max_key: &str,
) -> Result<WorldOffset, String> {
    let (Some(Vector(min)), Some(Vector(max))) =
        (fields.values.get(min_key), fields.values.get(max_key))
    else {
        return Err(format!(
            "{} requires vectors for both endpoints",
            fields.label
        ));
    };
    if min
        .iter()
        .zip(max)
        .any(|(&min, &max)| !(-128.0..=128.0).contains(&min) || !(min..=128.0).contains(&max))
    {
        return Err(format!(
            "{} requires ordered components within 128 units",
            fields.label
        ));
    }
    Ok(WorldOffset {
        min: *min,
        max: *max,
    })
}

impl Smoke {
    fn compile(
        spawn: SmokeSpawn,
        fade: Fields<'_>,
        roll: Fields<'_>,
        color: Fields<'_>,
        twist_z: Twist,
        twist_x: Option<Twist>,
    ) -> Result<Self, String> {
        let alpha = FadeAndDecay::compile(fade)?;

        roll.validate(
            &["spin_rate_degrees", "spin_rate_min"],
            &[("spin_stop_time", Float(0.0))],
        )?;
        roll.require("spin_rate_degrees")?;
        roll.require("spin_rate_min")?;
        let roll_rate = roll.integer("spin_rate_degrees", 0..=16, 0)?;
        roll.integer("spin_rate_min", roll_rate..=roll_rate, roll_rate)?;
        let roll_radians = (roll_rate as f32).to_radians();
        let roll_speed = (roll_radians + roll_radians) * std::f32::consts::PI;

        color.validate(
            &["color_fade", "fade_start_time", "fade_end_time"],
            &[("ease_in_and_out", Bool(false))],
        )?;
        color.require("ease_in_and_out")?;
        let Some(Color([red, green, blue, _])) = color.values.get("color_fade") else {
            return Err("Smoke Color Fade requires an authored color".into());
        };
        let color_start = color.float("fade_start_time", 0.0..=0.99, 0.0)?;
        let color_end = color.float("fade_end_time", (color_start + 0.005)..=1.0, 1.0)?;
        let color = [*red, *green, *blue].map(|channel| f32::from(channel) * super::NORMALIZE_BYTE);

        Ok(Self {
            spawn,
            alpha,
            color,
            color_start,
            color_scale: 1.0 / (color_end - color_start),
            roll_speed,
            twist_z,
            twist_x,
        })
    }

    fn fade_color(&self, particle: &mut Particle) {
        let life = particle.sample.age * native_math::reciprocal_refined(particle.lifetime);
        let t = ((life - self.color_start) * self.color_scale).clamp(0.0, 1.0);
        particle.sample.color = quantize_color(std::array::from_fn(|channel| {
            let initial = particle.initial_color[channel];
            (self.color[channel] - initial) * t + initial
        }));
    }
}

impl Twist {
    pub(super) fn compile(fields: Fields<'_>, axis: TwistAxis) -> Result<Self, String> {
        let direction = match axis {
            TwistAxis::Z => [0.0, 0.0, 1.0],
            TwistAxis::X => [1.0, 0.0, 0.0],
        };
        fields.validate(
            &["amount of force"],
            &[
                ("twist axis", Vector(direction)),
                ("object local space axis 0/1", Bool(false)),
            ],
        )?;
        fields.require("amount of force")?;
        fields.require("twist axis")?;
        Ok(Self {
            axis,
            amount: fields.float("amount of force", -64.0..=64.0, 0.0)?,
        })
    }

    pub(super) fn accumulate(&self, offset: Vec3, acceleration: &mut [f32; 3]) {
        let [x, y, z] = offset.to_array();
        let distance_squared = x * x + y * y + z * z;
        if distance_squared <= f32::EPSILON {
            return;
        }
        let axis = native_math::inverse_sqrt_refined(1.0);
        let estimate = native_math::inverse_sqrt_estimate(distance_squared);
        let scale = estimate * 0.5 * (3.0 - distance_squared * estimate * estimate);
        let angle_scale = match self.axis {
            TwistAxis::Z => 1.0 - axis * scale * z,
            TwistAxis::X => 1.0 - axis * x * scale,
        };
        let x = x * scale * angle_scale;
        let y = y * scale * angle_scale;
        let z = angle_scale * scale * z;
        let weighted_length = y * y + x * x + z * z;
        if weighted_length <= f32::EPSILON {
            return;
        }
        let estimate = native_math::inverse_sqrt_estimate(weighted_length);
        let scale = (3.0 - weighted_length * estimate * estimate) * estimate * 0.5;
        match self.axis {
            TwistAxis::Z => {
                acceleration[0] += (axis * y * scale) * self.amount;
                acceleration[1] += (0.0 - axis * x * scale) * self.amount;
            }
            TwistAxis::X => {
                acceleration[1] += (scale * z * axis) * self.amount;
                acceleration[2] += (0.0 - y * scale * axis) * self.amount;
            }
        }
    }
}

#[derive(Debug)]
pub(super) struct FadeAndDecay {
    alpha_in: Bounds,
    alpha_out: Bounds,
    start_alpha: f32,
    end_alpha: f32,
}

impl FadeAndDecay {
    pub(super) fn compile(fade: Fields<'_>) -> Result<Self, String> {
        fade.validate(
            &[
                "end_fade_in_time",
                "start_fade_out_time",
                "start_alpha",
                "end_alpha",
            ],
            &[
                ("start_fade_in_time", Float(0.0)),
                ("end_fade_out_time", Float(1.0)),
            ],
        )?;
        let alpha_in = Bounds {
            min: 0.0,
            max: fade.float("end_fade_in_time", 0.0..=0.98, 0.5)?,
        };
        let alpha_out = Bounds {
            min: fade.float("start_fade_out_time", alpha_in.max..=0.99, 0.5)?,
            max: 1.0,
        };
        let start_alpha = fade.float("start_alpha", 0.0..=1.0, 1.0)?;
        let end_alpha = fade.float("end_alpha", 0.0..=1.0, 0.0)?;
        Ok(Self {
            alpha_in,
            alpha_out,
            start_alpha,
            end_alpha,
        })
    }

    pub(super) fn apply(&self, particle: &mut Particle) {
        let life = particle.sample.age * native_math::reciprocal(particle.lifetime);
        let initial_alpha = particle.initial_alpha;
        if (self.alpha_in.min..self.alpha_in.max).contains(&life) {
            let rate = native_math::reciprocal(self.alpha_in.max - self.alpha_in.min);
            let t = ((life - self.alpha_in.min) * rate).clamp(0.0, 1.0);
            let start_alpha = self.start_alpha * initial_alpha;
            particle.sample.alpha =
                (initial_alpha - start_alpha) * (3.0 - t * 2.0) * t * t + start_alpha;
        } else if (self.alpha_out.min..self.alpha_out.max).contains(&life) {
            let rate = native_math::reciprocal(self.alpha_out.max - self.alpha_out.min);
            let t = ((life - self.alpha_out.min) * rate).clamp(0.0, 1.0);
            particle.sample.alpha =
                t * t * (self.end_alpha - 1.0) * initial_alpha * (3.0 - t * 2.0) + initial_alpha;
        }
    }
}
