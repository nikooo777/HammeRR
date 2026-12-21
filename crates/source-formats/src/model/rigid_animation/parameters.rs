use std::{collections::BTreeMap, io};

use super::{MDL_HEADER_BYTES, Reader, Table, invalid, validate_name};

const MAX_PARAMETERS: usize = 24;
const PARAMETER_BYTES: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub struct PoseParameter {
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub initial: f32,
    pub value: f32,
    pub keys: Vec<f32>,
}

pub(super) struct Parameters {
    table: Table,
    requested: BTreeMap<String, f64>,
    used: BTreeMap<usize, ActiveParameter>,
}

struct ActiveParameter {
    info: PoseParameter,
    sampled: f32,
}

impl Parameters {
    pub(super) fn new(reader: &Reader<'_>, values: &BTreeMap<String, f64>) -> io::Result<Self> {
        let table = reader.table(0, 300, 304, PARAMETER_BYTES, MAX_PARAMETERS)?;
        if table.len != 0 && table.start < MDL_HEADER_BYTES {
            return Err(invalid("Pose parameter table overlaps the MDL header"));
        }
        if values.len() > MAX_PARAMETERS {
            return Err(invalid(&format!(
                "Animation accepts at most {MAX_PARAMETERS} pose parameters"
            )));
        }
        let mut requested = BTreeMap::new();
        for (name, &value) in values {
            validate_name(name, "pose parameter")?;
            if !value.is_finite() {
                return Err(invalid(&format!("Pose parameter {name} must be finite")));
            }
            if requested.insert(name.to_ascii_lowercase(), value).is_some() {
                return Err(invalid(&format!("Duplicate pose parameter {name}")));
            }
        }
        Ok(Self {
            table,
            requested,
            used: BTreeMap::new(),
        })
    }

    pub(super) fn sample(
        &mut self,
        reader: &Reader<'_>,
        id: usize,
        keys: &[f32],
    ) -> io::Result<f32> {
        if let Some(active) = self.used.get_mut(&id) {
            return Ok(active.sample(keys));
        }
        let pose = self.table.at(id)?;
        let name_offset = reader.relative(pose, 0)?;
        if name_offset < MDL_HEADER_BYTES {
            return Err(invalid("Pose parameter name overlaps the MDL header"));
        }
        let name = reader.string(name_offset)?;
        validate_name(&name, "pose parameter")?;
        if self
            .used
            .values()
            .any(|active| active.info.name.eq_ignore_ascii_case(&name))
        {
            return Err(invalid(&format!("Ambiguous pose parameter {name}")));
        }
        let requested = self.requested.remove(&name.to_ascii_lowercase());
        let mut active = ActiveParameter::read(reader, pose, name, requested)?;
        let sampled = active.sample(keys);
        self.used.insert(id, active);
        Ok(sampled)
    }

    pub(super) fn finish(self) -> io::Result<Vec<PoseParameter>> {
        if let Some((name, _)) = self.requested.first_key_value() {
            return Err(invalid(&format!(
                "Unknown or unused pose parameter {name} for this animation"
            )));
        }
        Ok(self
            .used
            .into_values()
            .map(|active| {
                let mut info = active.info;
                info.keys.retain(|key| (info.min..=info.max).contains(key));
                info.keys.sort_unstable_by(f32::total_cmp);
                info.keys.dedup();
                info
            })
            .collect())
    }
}

impl ActiveParameter {
    fn read(
        reader: &Reader<'_>,
        pose: usize,
        name: String,
        requested: Option<f64>,
    ) -> io::Result<Self> {
        let min = reader.float(pose + 8)?;
        let max = reader.float(pose + 12)?;
        let period = reader.float(pose + 16)?;
        let flags = reader.int(pose + 4)?;
        let span = max - min;
        if span <= 0.0 || !span.is_finite() || !matches!((flags, period), (0, 0.0) | (1, 360.0)) {
            return Err(invalid(
                "Animation needs an increasing pose range with no wrap or a full turn",
            ));
        }
        let wrap = |value: f32| {
            if period == 0.0 {
                value
            } else {
                let shift = period - ((min + max) * 0.5 + period * 0.5);
                value - period * ((value + shift) / period).floor()
            }
        };
        if let Some(value) = requested
            && !(f64::from(min)..=f64::from(max)).contains(&value)
        {
            return Err(invalid(&format!(
                "Pose parameter {name} must be in {min}..={max}"
            )));
        }
        let initial = wrap(0.0).clamp(min, max);
        let value = requested.map_or(initial, |value| value as f32);
        let normalized = if requested.is_some() {
            let setting = (wrap(value) - min) / span;
            if !(0.0..=1.0).contains(&setting) {
                return Err(invalid(&format!(
                    "Pose parameter {name} must be in {min}..={max}"
                )));
            }
            setting
        } else {
            ((wrap(0.0) - min) / span).clamp(0.0, 1.0)
        };
        let sampled = wrap(normalized) * span + min;
        if !sampled.is_finite() {
            return Err(invalid(&format!("Pose parameter {name} is not finite")));
        }
        Ok(Self {
            info: PoseParameter {
                name,
                min,
                max,
                initial,
                value,
                keys: Vec::new(),
            },
            sampled,
        })
    }

    fn sample(&mut self, keys: &[f32]) -> f32 {
        self.info.keys.extend_from_slice(keys);
        self.sampled
    }
}
