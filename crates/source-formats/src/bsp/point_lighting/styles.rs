use std::{io, str::FromStr};

use crate::keyvalues::{FlatBlock, FlatBlockLimits, parse_flat_blocks_controlled};

use super::super::{Bsp, LUMP_COUNT, WorldLight, invalid, lump};
use super::dynamic::{self, Receiver, SettledDetailLights};

const STYLE_COUNT: usize = 64;
const FIRST_SWITCHABLE_STYLE: i32 = 32;
const BLACK_STYLE: usize = 63;
const START_DARK: i64 = 1;
const DEFAULT_STYLE_UNITS: u16 = 256;
const UNITS_PER_LETTER: u16 = 22;
pub(super) const NORMAL_STYLE_UNITS: u16 = (b'm' - b'a') as u16 * UNITS_PER_LETTER;
pub(super) const MAX_STYLE_UNITS: u16 = (b'z' - b'a') as u16 * UNITS_PER_LETTER;
pub(super) const STYLE_UNIT_SCALE: f32 = 1.0 / NORMAL_STYLE_UNITS as f32;

const TICKS_PER_SECOND: f32 = 10.0;
const TICK_UPPER_BOUND: f32 = 2_147_483_648.0;
const MAX_PATTERN_BYTES: usize = 64;
const MAX_ENTITY_KEY_BYTES: usize = 2047;
const ENTITY_LIMITS: FlatBlockLimits = FlatBlockLimits {
    max_bytes: 16 * 1024 * 1024,
    max_blocks: 65_536,
    max_pairs: 262_144,
};

const STOCK_PATTERNS: [&[u8]; 13] = [
    b"m",
    b"mmnmmommommnonmmonqnmmo",
    b"abcdefghijklmnopqrstuvwxyzyxwvutsrqponmlkjihgfedcba",
    b"mmmmmaaaaammmmmaaaaaabcdefgabcdefg",
    b"mamamamamama",
    b"jklmnopqrstuvwxyzyxwvutsrqponmlkj",
    b"nmonqnmomnmomomno",
    b"mmmaaaabcdefgmmmmaaaammmaamm",
    b"mmmaaammmaaammmabcdefaaaammmmabcdefmmmaaaa",
    b"aaaaaaaazzzzzzzz",
    b"mmamammmmammamamaaamammma",
    b"abcdefghijklmnopqrrqponmlkjihgfedcba",
    b"mmnnmmnnnmmnn",
];

#[derive(Clone, Debug)]
pub struct AuthoredLightStyles {
    overrides: [Option<Box<[u8]>>; STYLE_COUNT],
    dynamic_lights: Vec<WorldLight>,
}

impl Default for AuthoredLightStyles {
    fn default() -> Self {
        Self {
            overrides: std::array::from_fn(|_| None),
            dynamic_lights: Vec::new(),
        }
    }
}

impl AuthoredLightStyles {
    pub fn from_bsp_controlled(
        bsp: &Bsp,
        settled_dynamic_lights: bool,
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        let entities = read_bsp_entities(bsp, checkpoint)?;
        let mut styles = Self::read_patterns(&entities[1..], checkpoint)?;
        if settled_dynamic_lights {
            styles.dynamic_lights =
                dynamic::read_entities(&entities[1..], Receiver::PointOnly, checkpoint)?;
        }
        Ok(styles)
    }

    pub fn from_bsp_for_details_controlled(
        bsp: &Bsp,
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<(Self, io::Result<SettledDetailLights>)> {
        let entities = read_bsp_entities(bsp, checkpoint)?;
        let styles = Self::read_patterns(&entities[1..], checkpoint)?;
        let lights = dynamic::read_entities(&entities[1..], Receiver::Detail, checkpoint)
            .and_then(SettledDetailLights::new);
        Ok((styles, lights))
    }

    fn read_patterns(
        entities: &[FlatBlock],
        checkpoint: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut styles = Self::default();
        for (index, entity) in entities.iter().enumerate() {
            checkpoint()?;
            styles.add_entity(entity).map_err(|error| {
                invalid(format!(
                    "Authored light styles, entity {}: {error}",
                    index + 1
                ))
            })?;
        }
        Ok(styles)
    }

    pub fn add_entity(&mut self, entity: &FlatBlock) -> io::Result<()> {
        let Some((style, pattern)) = spawn_pattern(entity)? else {
            return Ok(());
        };
        if let Some(previous) = &self.overrides[style] {
            if previous.as_ref() != pattern {
                return Err(invalid(format!(
                    "Authored light style {style} has conflicting map-start patterns",
                )));
            }
        } else {
            self.overrides[style] = Some(pattern.into());
        }
        Ok(())
    }

    fn pattern(&self, style: usize) -> Option<&[u8]> {
        self.overrides[style].as_deref().or_else(|| {
            if style == BLACK_STYLE {
                Some(b"a".as_slice())
            } else {
                STOCK_PATTERNS.get(style).copied()
            }
        })
    }

    pub fn peak_gain(&self, style: u8) -> io::Result<f32> {
        if usize::from(style) >= STYLE_COUNT {
            return Err(invalid("Light style must be from 0 to 63"));
        }
        let units = self
            .pattern(usize::from(style))
            .and_then(|pattern| pattern.iter().copied().max())
            .map_or(DEFAULT_STYLE_UNITS, letter_units);
        Ok(f32::from(units) * STYLE_UNIT_SCALE)
    }

    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + self
                .overrides
                .iter()
                .flatten()
                .map(|pattern| pattern.len())
                .sum::<usize>()
            + self.dynamic_lights.capacity() * size_of::<WorldLight>()
    }

    pub(super) fn take_dynamic_lights(&mut self) -> Vec<WorldLight> {
        std::mem::take(&mut self.dynamic_lights)
    }

    pub fn values_at(&self, seconds: f32) -> io::Result<[u16; STYLE_COUNT]> {
        let tick = seconds * TICKS_PER_SECOND;
        if !(0.0..TICK_UPPER_BOUND).contains(&tick) {
            return Err(invalid(
                "Authored light style time is outside the map-start clock range",
            ));
        }
        let tick = tick as usize;
        Ok(std::array::from_fn(|style| {
            self.pattern(style).map_or(DEFAULT_STYLE_UNITS, |pattern| {
                letter_units(pattern[tick % pattern.len()])
            })
        }))
    }

    pub fn gains_at(&self, seconds: f32) -> io::Result<[f32; STYLE_COUNT]> {
        self.values_at(seconds)
            .map(|values| values.map(|units| f32::from(units) * STYLE_UNIT_SCALE))
    }
}

fn letter_units(letter: u8) -> u16 {
    u16::from(letter - b'a') * UNITS_PER_LETTER
}

fn read_bsp_entities(
    bsp: &Bsp,
    checkpoint: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<Vec<FlatBlock>> {
    checkpoint()?;
    if bsp.lumps.len() != LUMP_COUNT {
        return Err(invalid(
            "Authored light styles require a complete BSP lump table",
        ));
    }
    let entities = bsp.lump(lump::ENTITIES);
    if entities.version != 0
        || entities.fourcc != [0; 4]
        || entities.data.len() > ENTITY_LIMITS.max_bytes
        || bsp.is_compressed(lump::ENTITIES)
    {
        return Err(invalid(
            "Authored light styles require bounded, uncompressed BSP entities",
        ));
    }
    let entities = parse_flat_blocks_controlled(bsp.entities()?, ENTITY_LIMITS, checkpoint)?;
    let Some(world) = entities.first() else {
        return Err(invalid(
            "Authored light styles require a leading worldspawn",
        ));
    };
    if !field(world, "classname")?.is_some_and(is_worldspawn) {
        return Err(invalid(
            "Authored light styles require a leading worldspawn",
        ));
    }
    Ok(entities)
}

fn spawn_pattern(entity: &FlatBlock) -> io::Result<Option<(usize, &[u8])>> {
    let Some(classname) = field(entity, "classname")? else {
        return Ok(None);
    };
    if is_worldspawn(classname) {
        return Err(invalid("The BSP contains multiple worldspawn entities"));
    }
    if !["light", "light_spot", "light_glspot", "light_environment"]
        .iter()
        .any(|name| classname.eq_ignore_ascii_case(name))
        || field(entity, "targetname")?.is_none_or(str::is_empty)
    {
        return Ok(None);
    }
    let style: i32 = integer(entity, "style")?;
    if style < FIRST_SWITCHABLE_STYLE {
        return Ok(None);
    }
    if style >= STYLE_COUNT as i32 {
        return Err(invalid("Stored named light style must be from 32 to 63"));
    }
    let flags: i64 = integer(entity, "spawnflags")?;
    if !(i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&flags) {
        return Err(invalid("Light spawnflags must fit a 32-bit mask"));
    }
    let custom = field(entity, "pattern")?.unwrap_or_default();
    if custom.len() > MAX_PATTERN_BYTES || !custom.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return Err(invalid(
            "Light pattern must contain at most 64 lowercase ASCII letters",
        ));
    }
    let default: i32 = integer(entity, "defaultstyle")?;
    let stock = usize::try_from(default)
        .ok()
        .and_then(|index| STOCK_PATTERNS.get(index))
        .copied()
        .unwrap_or(STOCK_PATTERNS[0]);
    let pattern = if flags & START_DARK != 0 {
        b"a"
    } else if custom.is_empty() {
        stock
    } else {
        custom.as_bytes()
    };
    Ok(Some((style as usize, pattern)))
}

fn is_worldspawn(classname: &str) -> bool {
    classname.eq_ignore_ascii_case("worldspawn")
}

pub(super) fn integer<T: FromStr>(entity: &FlatBlock, name: &str) -> io::Result<T> {
    field(entity, name)?
        .map(str::trim_ascii)
        .filter(|value| !value.is_empty())
        .unwrap_or("0")
        .parse()
        .map_err(|_| invalid(format!("Light {name} must be an integer")))
}

pub(super) fn field<'a>(entity: &'a FlatBlock, name: &str) -> io::Result<Option<&'a str>> {
    let mut result = None;
    for (key, value) in entity {
        if key.len() > MAX_ENTITY_KEY_BYTES {
            return Err(invalid(
                "Compiled entity keys may contain at most 2047 bytes",
            ));
        }
        let trimmed = key.trim_end_matches(' ');
        let base = trimmed.split_once('#').map_or(trimmed, |(base, _)| base);
        if base.eq_ignore_ascii_case(name)
            && (base.len() != key.len() || result.replace(value.as_str()).is_some())
        {
            return Err(invalid(format!(
                "Compiled entity has ambiguous light-style field {name}"
            )));
        }
    }
    Ok(result)
}
