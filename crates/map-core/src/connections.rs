use source_formats::vmf::{Connection, Entity};

use crate::references::{self, Destination, Findable, Target, Work};
use crate::{Document, EditError, Transaction, light};

#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub output: String,
    pub target: String,
    pub input: String,
    pub parameter: String,
    pub delay: f32,
    pub times: i32,
}

pub fn runs_script(input: &str) -> bool {
    input.eq_ignore_ascii_case("RunScriptCode") || input.eq_ignore_ascii_case("RunScriptFile")
}

pub fn is_dynamic_input(input: &str) -> bool {
    input.eq_ignore_ascii_case("AddOutput") || runs_script(input)
}

pub fn parse(connection: &Connection) -> Result<Spec, String> {
    let fields: Vec<_> = connection.fields().collect();
    if fields.len() != 5 {
        return Err("Expected target, input, parameter, delay and firing count".into());
    }
    Ok(Spec {
        output: connection.output.clone(),
        target: fields[0].into(),
        input: fields[1].into(),
        parameter: fields[2].into(),
        delay: fields[3].trim().parse().map_err(|_| "Invalid delay")?,
        times: fields[4]
            .trim()
            .parse()
            .map_err(|_| "Invalid firing count")?,
    })
}

impl Spec {
    pub fn validate(&self, separator: char) -> Result<(), String> {
        for (label, value, required) in [
            ("Output", &self.output, true),
            ("Target", &self.target, true),
            ("Input", &self.input, true),
            ("Parameter", &self.parameter, false),
        ] {
            if required && value.trim().is_empty() {
                return Err(format!("{label} is required"));
            }
            if value.contains(separator)
                || value.contains('"')
                || value.chars().any(char::is_control)
            {
                return Err(format!(
                    "{label} cannot contain {separator:?}, quotes or control characters"
                ));
            }
        }
        if !self.delay.is_finite() || self.delay < 0.0 {
            return Err("Delay must be a finite, nonnegative number of seconds".into());
        }
        if self.times != -1 && self.times < 1 {
            return Err("Firing count must be -1 (unlimited) or a positive integer".into());
        }
        Ok(())
    }
}

pub fn separator(connection: &Connection) -> char {
    if connection.value.contains('\u{1b}') {
        '\u{1b}'
    } else {
        ','
    }
}

pub fn set(
    tx: &mut Transaction,
    entity: u32,
    index: Option<usize>,
    spec: &Spec,
) -> Result<usize, EditError> {
    let current = tx
        .document()
        .entity(entity)
        .ok_or(EditError::NotFound(crate::ObjectId::Entity(entity)))?;
    let previous = match index {
        Some(index) => Some(
            current
                .connections
                .as_deref()
                .unwrap_or_default()
                .get(index)
                .ok_or_else(|| EditError::Invalid("Connection no longer exists".into()))?,
        ),
        None => None,
    };
    let separator = previous.map_or(',', separator);
    spec.validate(separator).map_err(EditError::Invalid)?;
    if previous.is_some_and(|connection| parse(connection).as_ref() == Ok(spec)) {
        return Ok(index.unwrap());
    }
    let connection = Connection {
        output: spec.output.clone(),
        value: format!(
            "{}{separator}{}{separator}{}{separator}{}{separator}{}",
            spec.target, spec.input, spec.parameter, spec.delay, spec.times
        ),
    };
    let entity = tx.entity_mut(entity)?;
    let connections = entity.connections.get_or_insert_with(Vec::new);
    if let Some(index) = index {
        connections[index] = connection;
        Ok(index)
    } else {
        let index = connections.len();
        connections.push(connection);
        Ok(index)
    }
}

pub fn delete(tx: &mut Transaction, entity: u32, index: usize) -> Result<(), EditError> {
    let connections = tx
        .entity_mut(entity)?
        .connections
        .as_mut()
        .ok_or_else(|| EditError::Invalid("Connection no longer exists".into()))?;
    if index >= connections.len() {
        return Err(EditError::Invalid("Connection no longer exists".into()));
    }
    connections.remove(index);
    Ok(())
}

/// Who an output to `!self` reaches.
pub fn itself(source: &Entity) -> Option<Target<'_>> {
    let class = light::own_class_in_game(source).filter(|_| !light::is_left_out(source))?;
    Some(Target {
        id: source.id,
        class,
    })
}

pub fn bounded_event_name_matches(
    name: &str,
    query: &str,
    remaining: &mut usize,
) -> Result<bool, String> {
    let work = name
        .len()
        .checked_add(query.len())
        .and_then(|bytes| bytes.checked_add(1))
        .ok_or("Native entity name-matching work overflow")?;
    *remaining = remaining
        .checked_sub(work)
        .ok_or("Native entity name matching exceeds its work limit")?;
    Ok(event_name_matches(name, query))
}

/// The bytes of a name that the game takes for this byte of a link, in order.
/// Installed CSS NameMatchesComplex compares raw bytes, including non-letter ±0x20 pairs.
pub(crate) fn bytes_taken_for(query: u8) -> impl Iterator<Item = u8> {
    let lower = query.checked_sub(0x20).filter(|&byte| byte <= 0x5a);
    let upper = query.checked_add(0x20).filter(|&byte| byte <= 0x7a);
    [lower, Some(query), upper].into_iter().flatten()
}

/// The game reads names and links up to a zero byte.
pub(crate) fn until_zero(text: &str) -> &str {
    text.split('\0').next().unwrap_or_default()
}

/// Nothing finds an entity without a name, not even a `*`.
pub fn event_name_matches(name: &str, query: &str) -> bool {
    let name = until_zero(name).as_bytes();
    if name.is_empty() {
        return false;
    }
    let query = until_zero(query).as_bytes();
    let mut index = 0;
    while let (Some(&n), Some(&q)) = (name.get(index), query.get(index)) {
        if !bytes_taken_for(q).any(|byte| byte == n) {
            break;
        }
        index += 1;
    }
    (index == name.len() && index == query.len()) || query.get(index) == Some(&b'*')
}

/// Whether a link with this target finds the name in the game.
pub fn link_finds(name: &str, target: &str) -> bool {
    !target.is_empty() && !target.starts_with('!') && event_name_matches(name, target)
}

pub fn native_name_key(name: &str) -> Vec<u8> {
    name.bytes()
        .map(|byte| if byte <= 0x7a { byte & 0x1f } else { byte })
        .collect()
}

/// Whether the target spells the name, up to a `*`.
pub fn name_matches(name: &str, target: &str) -> bool {
    if name.is_empty() || target.is_empty() || target.starts_with('!') {
        return false;
    }
    match target.split_once('*') {
        Some((prefix, _)) => name
            .get(..prefix.len())
            .is_some_and(|name| name.eq_ignore_ascii_case(prefix)),
        None => name.eq_ignore_ascii_case(target),
    }
}

pub fn incoming(
    document: &Document,
    findable: &Findable<'_>,
    target: u32,
) -> Result<Vec<(u32, usize)>, String> {
    let Some(target) = document.entity(target).filter(|entity| !entity.hidden) else {
        return Ok(Vec::new());
    };
    let destination = Destination::of(target);
    let mut work = Work::new();
    let mut found = Vec::new();
    for entity in document
        .vmf()
        .entities
        .iter()
        .filter(|entity| !entity.hidden)
    {
        for (index, connection) in entity.connections.iter().flatten().enumerate() {
            let name = connection.fields().next().unwrap_or_default();
            let leads_here = if name == "!self" {
                entity.id == target.id && destination.is_in_game()
            } else {
                let reached = destination.is_reached(findable, name, &mut work);
                reached.map_err(|_| references::TOO_MANY_INCOMING)?
            };
            if leads_here {
                found.push((entity.id, index));
            }
        }
    }
    Ok(found)
}
