use source_formats::vmf::Connection;

use crate::{Document, EditError, Transaction};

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

pub fn targets(document: &Document, source: u32, target: &str) -> Vec<u32> {
    if target == "!self" {
        return document
            .entity(source)
            .filter(|entity| !entity.hidden)
            .map(|_| vec![source])
            .unwrap_or_default();
    }
    if target.is_empty() || target.starts_with('!') {
        return Vec::new();
    }
    matching_targets(document, target).collect()
}

fn matching_targets<'a>(document: &'a Document, target: &'a str) -> impl Iterator<Item = u32> + 'a {
    document
        .vmf()
        .entities
        .iter()
        .filter(|entity| !entity.hidden)
        .filter(move |entity| {
            let name = entity.properties.get("targetname").unwrap_or_default();
            name_matches(name, target)
        })
        .map(|entity| entity.id)
}

pub fn targets_bounded(
    document: &Document,
    source: u32,
    target: &str,
    limit: usize,
) -> Result<Vec<u32>, String> {
    let targets = if target == "!self" {
        targets(document, source, target)
    } else if target.is_empty() || target.starts_with('!') {
        Vec::new()
    } else {
        matching_targets(document, target)
            .take(limit.saturating_add(1))
            .collect()
    };
    if targets.len() > limit {
        return Err(format!(
            "Connection target matches exceed the remaining limit of {limit}"
        ));
    }
    Ok(targets)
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

// Installed CSS NameMatchesComplex compares raw bytes, including non-letter ±0x20 pairs.
pub fn event_name_matches(name: &str, query: &str) -> bool {
    let name = name.as_bytes().split(|&byte| byte == 0).next().unwrap();
    let query = query.as_bytes().split(|&byte| byte == 0).next().unwrap();
    let mut index = 0;
    while let (Some(&n), Some(&q)) = (name.get(index), query.get(index)) {
        if n != q
            && !(n <= 0x5a && i32::from(q) == i32::from(n) + 0x20)
            && !(n <= 0x7a && i32::from(q) == i32::from(n) - 0x20)
        {
            break;
        }
        index += 1;
    }
    (index == name.len() && index == query.len()) || query.get(index) == Some(&b'*')
}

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

pub fn incoming(document: &Document, target: u32) -> Vec<(u32, usize)> {
    let Some(target) = document.entity(target).filter(|entity| !entity.hidden) else {
        return Vec::new();
    };
    let target_name = target.properties.get("targetname").unwrap_or_default();
    document
        .vmf()
        .entities
        .iter()
        .filter(|entity| !entity.hidden)
        .flat_map(|entity| {
            entity.connections.iter().flatten().enumerate().filter_map(
                move |(index, connection)| {
                    let name = connection.fields().next().unwrap_or_default();
                    (if name == "!self" {
                        entity.id == target.id
                    } else {
                        name_matches(target_name, name)
                    })
                    .then_some((entity.id, index))
                },
            )
        })
        .collect()
}
