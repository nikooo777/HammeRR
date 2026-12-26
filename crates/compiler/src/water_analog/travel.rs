use std::collections::{BTreeMap, BTreeSet};

use glam::{DVec3, Vec3};
use map_core::{connections, query::source_angle_basis, references::Findable};
use source_formats::vmf::{Connection, Entity, Vmf};

use super::{Carrier, MAX_FIELD_BYTES, WaterBox, component, error, stationary_bounds};
use crate::{Control, Report, map::Map};

const MAX_INPUT_TARGETS: usize = 16_000_000;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Travel {
    Fixed,
    Linear {
        closed: Vec3,
        open: Vec3,
        distance: f32,
    },
}

fn position(raw: &str, key: &str) -> Result<f32, String> {
    if raw.len() <= MAX_FIELD_BYTES
        && raw.is_ascii()
        && let Ok(value) = component(raw.trim_ascii())
        && (0.0..=1.0).contains(&value)
    {
        return Ok(value as f32);
    }
    Err(format!("{key} requires a position from 0 to 1"))
}

fn positive(raw: &str, key: &str) -> Result<f32, String> {
    if raw.len() <= MAX_FIELD_BYTES
        && raw.is_ascii()
        && let Ok(value) = raw.trim_ascii().parse::<f32>()
        && value.is_normal()
        && value > 0.0
    {
        return Ok(value);
    }
    Err(format!("{key} requires a finite, positive native value"))
}

fn check_speed(distance: f32, speed: &str) -> Result<(), String> {
    if !(distance / positive(speed, "speed")?).is_normal() {
        return Err("Water speed and distance must give a finite positive travel time".into());
    }
    Ok(())
}

fn direction(raw: &str) -> Result<Vec3, String> {
    let invalid = "movedir requires pitch, yaw and roll in degrees";
    if raw.len() >= MAX_FIELD_BYTES || !raw.is_ascii() {
        return Err(invalid.into());
    }
    let mut words = raw.split_ascii_whitespace();
    let mut angles = DVec3::ZERO;
    for axis in 0..3 {
        angles[axis] = component(words.next().ok_or(invalid)?)
            .map_err(|message| format!("movedir: {message}"))?;
    }
    if words.next().is_some() {
        return Err(invalid.into());
    }
    Ok(source_angle_basis(angles).x_axis.as_vec3())
}

impl Travel {
    pub(crate) fn read(entity: &Entity, kind: WaterBox) -> Result<Self, String> {
        let fields = &entity.properties;
        let start = fields
            .unique(kind.position_key)?
            .map(|raw| position(raw, kind.position_key))
            .transpose()?
            .unwrap_or(0.0);
        let motion = (
            fields.unique("movedir")?,
            fields.unique("movedistance")?,
            fields.unique("speed")?,
        );
        if motion == (None, None, None) && start == 0.0 {
            return Ok(Self::Fixed);
        }
        if kind.classname != WaterBox::ANALOG.classname {
            return Err(
                "Use func_water_analog for motion. Keep func_water stationary with spawnpos 0"
                    .into(),
            );
        }
        let (Some(angles), Some(distance), Some(speed)) = motion else {
            return Err("Moving water needs movedir, movedistance and speed together".into());
        };
        let distance = positive(distance, "movedistance")?;
        check_speed(distance, speed)?;
        let delta = direction(angles)? * distance;
        let origin = entity
            .origin()
            .ok_or("Moving water requires an explicit origin")?
            .as_vec3();
        let closed = origin - delta * start;
        let open = closed + delta;
        if !crate::map::within_compile_bounds(closed.as_dvec3())
            || !crate::map::within_compile_bounds(open.as_dvec3())
            || closed == open
        {
            return Err(
                "Water travel must produce distinct endpoints within the map limits".into(),
            );
        }
        Ok(Self::Linear {
            closed,
            open,
            distance,
        })
    }

    pub(crate) fn bounds(
        self,
        origin: DVec3,
        mins: DVec3,
        maxs: DVec3,
    ) -> Result<(DVec3, DVec3), String> {
        let (mut low, mut high) = stationary_bounds(origin, mins, maxs)?;
        if let Self::Linear {
            closed,
            open,
            distance,
        } = self
        {
            for endpoint in [closed, open] {
                let (a, b) = stationary_bounds(endpoint.as_dvec3(), mins, maxs)?;
                low = low.min(a);
                high = high.max(b);
            }
            // Native AngleVectors and endpoint arithmetic operate on floats.
            let margin = DVec3::splat(f64::from(16.0 * f32::EPSILON * distance));
            low -= margin;
            high += margin;
            if !crate::map::within_compile_bounds(low) || !crate::map::within_compile_bounds(high) {
                return Err("Water travel extends beyond the map limits".into());
            }
        }
        Ok((low, high))
    }

    fn check_input(self, input: &str, parameter: &str) -> Result<(), String> {
        let Self::Linear { distance, .. } = self else {
            return Err(format!(
                "{input} needs a moving func_water_analog. Set movedir, movedistance and speed"
            ));
        };
        if input.eq_ignore_ascii_case("SetPosition") {
            position(parameter, input)?;
        } else if input.eq_ignore_ascii_case("SetSpeed") {
            check_speed(distance, parameter)?;
        }
        Ok(())
    }
}

fn check_link(
    map: &Map,
    carrier: Carrier,
    source: &Entity,
    link: &Connection,
    input: &str,
    report: &mut Report,
) -> bool {
    let legacy = map.entities[carrier.entity].classname == WaterBox::DOOR.classname;
    if !legacy && door_input(input) {
        return true;
    }
    if let Err(reason) = connections::parse(link).and_then(|spec| {
        spec.validate(connections::separator(link))?;
        if legacy {
            return Err(format!(
                "Remove {input}. Keep func_water stationary or use func_water_analog with Open, Close or SetPosition"
            ));
        }
        carrier.travel.check_input(input, &spec.parameter)
    }) {
        report.diagnostics.push(error(
            map,
            carrier,
            format!("entity:{} {}: {reason}", source.id, link.output),
        ));
        return false;
    }
    true
}

fn door_input(input: &str) -> bool {
    input.eq_ignore_ascii_case("Toggle") || input.eq_ignore_ascii_case("SetToggleState")
}

pub(crate) fn check_inputs(
    map: &Map,
    vmf: &Vmf,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    if map.water_analogs.is_empty() {
        return Ok(());
    }
    let by_id: BTreeMap<_, _> = map
        .water_analogs
        .values()
        .map(|&carrier| (map.entities[carrier.entity].id, carrier))
        .collect();
    let relays: BTreeMap<_, _> = vmf
        .entities
        .iter()
        .filter(|e| {
            !e.hidden
                && e.classname()
                    .is_some_and(|c| c.eq_ignore_ascii_case("logic_relay"))
        })
        .map(|e| (e.id, e))
        .collect();
    let mut findable = None;
    let mut budget = MAX_INPUT_TARGETS;
    let mut visit = |count| {
        budget = budget
            .checked_sub(count)
            .ok_or("Water input validation exceeds the target lookup limit")?;
        Ok::<_, String>(())
    };
    let mut pending = Vec::new();
    for origin in vmf.entities.iter().filter(|e| !e.hidden) {
        control.checkpoint()?;
        let activator = by_id.get(&origin.id).copied();
        let mut visited = BTreeSet::new();
        pending.push(origin);
        while let Some(source) = pending.pop() {
            let forwarded = source.id != origin.id;
            for link in source.connections.iter().flatten() {
                control.checkpoint()?;
                if forwarded {
                    visit(1)?;
                    if !link.output.eq_ignore_ascii_case("OnTrigger") {
                        continue;
                    }
                }
                let mut fields = link.fields();
                let (Some(target), Some(input)) = (fields.next(), fields.next()) else {
                    continue;
                };
                // Endpoint events use the water box as activator. Trigger relays preserve it.
                let trigger = activator.is_some()
                    && !relays.is_empty()
                    && input.eq_ignore_ascii_case("Trigger");
                if !trigger
                    && !door_input(input)
                    && !["Open", "Close", "SetPosition", "SetSpeed"]
                        .iter()
                        .any(|key| key.eq_ignore_ascii_case(input))
                {
                    continue;
                }
                if target.starts_with('!') {
                    if !trigger
                        && let Some(carrier) = activator
                        && (target.eq_ignore_ascii_case("!activator")
                            || (!forwarded
                                && (target.eq_ignore_ascii_case("!self")
                                    || target.eq_ignore_ascii_case("!caller"))))
                        && !check_link(map, carrier, source, link, input, report)
                    {
                        return Ok(());
                    }
                    continue;
                }
                if forwarded && !trigger {
                    continue;
                }
                let index = findable.get_or_insert_with(|| Findable::in_vmf(vmf));
                let reached = index.by_output(target)?;
                visit(index.count(&reached))?;
                for recipient in index.targets(&reached) {
                    if trigger {
                        if let Some(&relay) = relays.get(&recipient.id)
                            && visited.insert(recipient.id)
                        {
                            pending.push(relay);
                        }
                    } else if let Some(&carrier) = by_id.get(&recipient.id)
                        && !check_link(map, carrier, source, link, input, report)
                    {
                        return Ok(());
                    }
                }
            }
        }
    }
    Ok(())
}
