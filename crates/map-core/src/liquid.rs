use source_formats::keyvalues::Node;
use source_formats::vmf::{Properties, Solid};

pub const WATER_CURRENT_VELOCITY_KEY: &str = "_hammerr_water_current_velocity";
pub const MAX_WATER_CURRENT_SPEED: f64 = 128.0;
pub const MAX_WATER_CURRENT_VALUE_BYTES: usize = 128;
pub const WATER_CURRENT_COMPONENTS: usize = 3;
pub const METERS_PER_HAMMER_UNIT: f32 = 0.0254;

pub fn validate_water_current_velocity(raw: Option<&str>) -> Result<(), String> {
    raw.map(parse_current).transpose().map(|_| ())
}

fn invalid_current() -> String {
    format!(
        "{WATER_CURRENT_VELOCITY_KEY} needs exactly three finite world XYZ velocities in HU/s, magnitude at most {MAX_WATER_CURRENT_SPEED}, and at most {MAX_WATER_CURRENT_VALUE_BYTES} bytes; nonzero values must survive native float and unit conversion"
    )
}

fn magnitude(value: [f64; 3]) -> f64 {
    value[0].hypot(value[1]).hypot(value[2])
}

fn parse_current(raw: &str) -> Result<[f32; 3], String> {
    if raw.len() > MAX_WATER_CURRENT_VALUE_BYTES {
        return Err(invalid_current());
    }
    let mut words = raw.split_ascii_whitespace();
    let mut values = [0.0; WATER_CURRENT_COMPONENTS];
    for value in &mut values {
        let word = words.next().ok_or_else(invalid_current)?;
        *value = finite_decimal(word).ok_or_else(invalid_current)?;
    }
    if words.next().is_some() || magnitude(values) > MAX_WATER_CURRENT_SPEED {
        return Err(invalid_current());
    }
    let canonical = values.map(|value| if value == 0.0 { 0.0 } else { value as f32 });
    if values
        .iter()
        .zip(canonical)
        .any(|(&source, value)| source != 0.0 && value == 0.0)
    {
        return Err(invalid_current());
    }
    validate_current(canonical)?;
    Ok(canonical)
}

pub fn validate_current(value: [f32; 3]) -> Result<(), String> {
    if value.iter().any(|value| !value.is_finite())
        || magnitude(value.map(f64::from)) > MAX_WATER_CURRENT_SPEED
        || value
            .iter()
            .any(|&component| component != 0.0 && component * METERS_PER_HAMMER_UNIT == 0.0)
    {
        return Err(invalid_current());
    }
    Ok(())
}

pub const WATER_DAMPING_KEY: &str = "_hammerr_water_damping";
pub const MAX_WATER_DAMPING: f64 = 0.01;
pub const DEFAULT_WATER_DAMPING: f32 = 0.01;
pub const MAX_WATER_DAMPING_VALUE_BYTES: usize = 32;

pub fn validate_water_damping(raw: Option<&str>) -> Result<(), String> {
    raw.map(parse_damping).transpose().map(|_| ())
}

fn invalid_damping() -> String {
    format!(
        "{WATER_DAMPING_KEY} needs one finite dimensionless pressure coefficient from 0 to {MAX_WATER_DAMPING} and at most {MAX_WATER_DAMPING_VALUE_BYTES} ASCII bytes; nonzero values must survive native float conversion"
    )
}

fn parse_damping(raw: &str) -> Result<f32, String> {
    if raw.len() > MAX_WATER_DAMPING_VALUE_BYTES || !raw.is_ascii() {
        return Err(invalid_damping());
    }
    let mut words = raw.split_ascii_whitespace();
    let value =
        finite_decimal(words.next().ok_or_else(invalid_damping)?).ok_or_else(invalid_damping)?;
    if words.next().is_some() || !(0.0..=MAX_WATER_DAMPING).contains(&value) {
        return Err(invalid_damping());
    }
    let canonical = if value == 0.0 { 0.0 } else { value as f32 };
    if value != 0.0 && canonical == 0.0 {
        return Err(invalid_damping());
    }
    validate_damping(canonical)?;
    Ok(canonical)
}

pub fn validate_damping(value: f32) -> Result<(), String> {
    if !value.is_finite() || !(0.0..=DEFAULT_WATER_DAMPING).contains(&value) {
        return Err(invalid_damping());
    }
    Ok(())
}

fn finite_decimal(word: &str) -> Option<f64> {
    let value = word.parse::<f64>().ok()?;
    let significand = word.split(['e', 'E']).next().unwrap_or(word);
    if !value.is_finite()
        || (value == 0.0 && significand.bytes().any(|byte| matches!(byte, b'1'..=b'9')))
    {
        return None;
    }
    Some(value)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Overrides {
    pub current: Option<[f32; 3]>,
    pub damping: Option<f32>,
}

impl Overrides {
    pub fn read(fields: &Properties, blocks: &[Node]) -> Result<Self, String> {
        validate_blocks(blocks)?;
        Ok(Self {
            current: fields
                .unique(WATER_CURRENT_VELOCITY_KEY)?
                .map(parse_current)
                .transpose()?,
            damping: fields
                .unique(WATER_DAMPING_KEY)?
                .map(parse_damping)
                .transpose()?,
        })
    }

    pub fn from_solid(solid: &Solid) -> Result<Self, String> {
        Self::read(&solid.extra_properties, &solid.extra)
            .map_err(|error| format!("solid:{}: {error}", solid.id))
    }

    pub fn is_empty(self) -> bool {
        self.current.is_none() && self.damping.is_none()
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum LiquidField {
    Current,
    Damping,
}

impl LiquidField {
    pub const ALL: [Self; 2] = [Self::Current, Self::Damping];

    pub fn key(self) -> &'static str {
        match self {
            Self::Current => WATER_CURRENT_VELOCITY_KEY,
            Self::Damping => WATER_DAMPING_KEY,
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|field| field.key().eq_ignore_ascii_case(key))
    }

    pub fn default_value(self) -> String {
        match self {
            Self::Current => "0 0 0".into(),
            Self::Damping => DEFAULT_WATER_DAMPING.to_string(),
        }
    }

    pub fn validate(self, value: Option<&str>) -> Result<(), String> {
        match self {
            Self::Current => validate_water_current_velocity(value),
            Self::Damping => validate_water_damping(value),
        }
    }
}

pub fn validate_brush_metadata(solid: &Solid, world: bool) -> Result<(), String> {
    if !solid.extra.is_empty()
        || solid
            .extra_properties
            .iter()
            .any(|(key, _)| !world || LiquidField::from_key(key).is_none())
    {
        return Err(format!("Brush {} has unsupported metadata", solid.id));
    }
    Overrides::from_solid(solid)?;
    Ok(())
}

pub fn validate_blocks(blocks: &[Node]) -> Result<(), String> {
    for block in blocks {
        if LiquidField::from_key(&block.key).is_some() {
            return Err(format!("{} must be a value, not a block", block.key));
        }
    }
    Ok(())
}
