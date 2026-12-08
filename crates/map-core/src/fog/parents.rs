use std::collections::{BTreeMap, BTreeSet};

use source_formats::vmf::{Entity, Vmf};

use super::profile::{bounded, parse_fixed_parent_controller};
use super::{ParsedController, number_property, parse_controller, property, raw_property};

pub const MAX_PARENT_DEPTH: usize = 16;
pub const MAX_PARENT_ENTITIES: usize = 65_536;
const MAX_PROPERTIES: usize = 1_048_576;
const MAX_NAMES: usize = 65_536;
const MAX_NAME_BYTES: usize = 256;
const MAX_TOTAL_NAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_FRAME_PROPERTIES: usize = 256;
const MAX_FRAME_BYTES: usize = 64 * 1024;
const MAX_NAME_MATCH_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Target<'a> {
    Unique(&'a Entity),
    Ambiguous,
    World,
}

pub struct ParentContext<'a> {
    names: Vec<(&'a str, Target<'a>)>,
    ids: BTreeMap<u32, Target<'a>>,
}

fn identifier<'a>(entity: &'a Entity, key: &str) -> Result<Option<&'a str>, String> {
    let value = raw_property(entity, key)?;
    if value.is_some_and(|raw| raw != raw.trim())
        || value.is_some_and(|raw| raw.len() > MAX_NAME_BYTES || raw.chars().any(char::is_control))
    {
        return Err(format!(
            "{key} needs an exact identifier within {MAX_NAME_BYTES} bytes without control or surrounding whitespace"
        ));
    }
    Ok(value)
}

pub fn requires_parent_context(entity: &Entity) -> Result<bool, String> {
    let use_angles = property(entity, "use_angles")?.map_or(Ok(false), |raw| {
        raw.parse::<i32>()
            .map(|value| value != 0)
            .map_err(|_| "use_angles must be an integer boolean")
    })?;
    if !use_angles {
        return Ok(false);
    }
    fixed_parent_binding(entity).map(|binding| binding.is_some())
}

pub fn fixed_parent_binding(entity: &Entity) -> Result<Option<&str>, String> {
    if entity.properties.iter().any(|(key, _)| {
        key.split_once('#').is_some_and(|(base, _)| {
            base.eq_ignore_ascii_case("parentname") || base.eq_ignore_ascii_case("parentattachment")
        })
    }) {
        return Err("Fixed parent bindings require unsuffixed parent properties".into());
    }
    if property(entity, "parentattachment")?.is_some_and(|value| !value.is_empty() && value != "0")
    {
        return Err(
            "Fixed parent bindings do not support separate parentattachment metadata".into(),
        );
    }
    Ok(identifier(entity, "parentname")?.filter(|name| !name.is_empty()))
}

fn pose(entity: &Entity) -> Result<(), String> {
    if entity.properties.0.len() > MAX_FRAME_PROPERTIES {
        return Err("Fixed parent frame exceeds 256 properties".into());
    }
    let bytes = entity
        .properties
        .iter()
        .try_fold(0usize, |total, (key, value)| {
            total.checked_add(key.len())?.checked_add(value.len())
        })
        .ok_or("Fixed parent property size overflow")?;
    if bytes > MAX_FRAME_BYTES {
        return Err("Fixed parent frame exceeds 64 KiB of properties".into());
    }
    for (key, _) in entity.properties.iter() {
        if let Some((base, _)) = key.split_once('#')
            && [
                "classname",
                "targetname",
                "origin",
                "angles",
                "angle",
                "spawnflags",
            ]
            .iter()
            .any(|key| base.eq_ignore_ascii_case(key))
        {
            return Err(format!(
                "Fixed parent frames require an unsuffixed {base} property"
            ));
        }
    }
    if let Some(origin) = property(entity, "origin")? {
        if origin.len() > MAX_NAME_BYTES {
            return Err("Fixed parent origin exceeds 256 bytes".into());
        }
        crate::measurements::origin_from_entity(entity)?;
    }
    let angles = property(entity, "angles")?;
    let angle = property(entity, "angle")?;
    if angles
        .into_iter()
        .chain(angle)
        .any(|raw| raw.len() > MAX_NAME_BYTES)
    {
        return Err("Fixed parent orientation exceeds 256 bytes".into());
    }
    if angles.is_some() && number_property(entity, "angle", Some(0.0))? != 0.0 {
        return Err("Fixed parent orientation has conflicting angles and angle fields".into());
    }
    let angles = crate::query::point_entity_angles(entity)
        .ok_or("Fixed parent frame needs finite initial angles")?;
    for component in angles.as_vec3().to_array() {
        bounded(component, "Fixed parent angles")?;
    }
    Ok(())
}

impl<'a> ParentContext<'a> {
    pub fn new(vmf: &'a Vmf) -> Result<Self, String> {
        if vmf.entities.len() > MAX_PARENT_ENTITIES {
            return Err("Fixed parent context exceeds 65536 entities".into());
        }
        let mut names = Vec::new();
        let mut ids = BTreeMap::new();
        let mut properties = 0usize;
        let mut count = 0usize;
        let mut bytes = 0usize;
        for (id, fields, target) in
            std::iter::once((vmf.world.id, &vmf.world.properties, Target::World)).chain(
                vmf.entities
                    .iter()
                    .map(|entity| (entity.id, &entity.properties, Target::Unique(entity))),
            )
        {
            ids.entry(id)
                .and_modify(|target| *target = Target::Ambiguous)
                .or_insert(target);
            properties = properties
                .checked_add(fields.0.len())
                .filter(|count| *count <= MAX_PROPERTIES)
                .ok_or("Fixed parent context exceeds its property scan limit")?;
            for (key, name) in fields.iter() {
                let (base, candidate) = key
                    .split_once('#')
                    .map_or((key, target), |(base, _)| (base, Target::Ambiguous));
                if !base.eq_ignore_ascii_case("targetname") {
                    continue;
                }
                count += 1;
                if count > MAX_NAMES {
                    return Err("Fixed parent context exceeds 65536 targetname entries".into());
                }
                bytes = bytes
                    .checked_add(name.len())
                    .filter(|bytes| *bytes <= MAX_TOTAL_NAME_BYTES)
                    .ok_or("Fixed parent name storage exceeds 16 MiB")?;
                names.push((name, candidate));
            }
        }
        Ok(Self { names, ids })
    }

    pub fn fixed_parent_chain(&self, entity: &Entity) -> Result<Vec<u32>, String> {
        if !matches!(self.ids.get(&entity.id), Some(Target::Unique(source)) if std::ptr::eq(*source, entity))
        {
            return Err("Source entity is missing or duplicated in its parent context".into());
        }
        pose(entity)?;
        let mut visited = BTreeSet::from([entity.id]);
        let mut chain = Vec::new();
        let mut current = entity;
        let mut remaining = MAX_NAME_MATCH_BYTES;
        while let Some(binding) = fixed_parent_binding(current)? {
            if chain.len() == MAX_PARENT_DEPTH {
                return Err(format!(
                    "Fixed parent chain exceeds {MAX_PARENT_DEPTH} parents"
                ));
            }
            if binding.contains(',') {
                return Err("Fixed parent chains do not support model attachments".into());
            }
            if binding.contains(['*', '?', '!']) {
                return Err("parentname requires one exact authored targetname".into());
            }
            let mut matched = None;
            for &(stored, candidate) in &self.names {
                if crate::connections::bounded_event_name_matches(stored, binding, &mut remaining)?
                {
                    if matched.is_some() {
                        return Err("parentname matches multiple native targetname entries".into());
                    }
                    matched = Some(candidate);
                }
            }
            let parent = match matched.ok_or("parentname has no authored target")? {
                Target::Unique(parent) => parent,
                Target::World => {
                    return Err("Worldspawn cannot be a fixed info_target parent".into());
                }
                Target::Ambiguous => {
                    return Err("parentname matches ambiguous source entries".into());
                }
            };
            pose(parent)?;
            if !visited.insert(parent.id) {
                return Err("Fixed parent chain contains a cycle".into());
            }
            if !matches!(self.ids.get(&parent.id), Some(Target::Unique(_))) {
                return Err("Fixed parent entity ID is duplicated".into());
            }
            identifier(parent, "targetname")?;
            if parent.hidden || !parent.solids.is_empty() {
                return Err("Fixed parents must be visible point entities".into());
            }
            if !identifier(parent, "classname")?
                .is_some_and(|class| class.eq_ignore_ascii_case("info_target"))
            {
                return Err(
                    "Fixed parent chains require ordinary info_target point entities".into(),
                );
            }
            let flags = property(parent, "spawnflags")?
                .unwrap_or("0")
                .parse::<u32>()
                .map_err(|_| "Fixed info_target spawnflags must be an unsigned integer")?;
            if flags & !1 != 0 {
                return Err("Fixed info_target parent admits only transmission spawnflag 1".into());
            }
            chain.push(parent.id);
            current = parent;
        }
        Ok(chain)
    }

    pub fn parse_controller(&self, entity: &Entity) -> Result<ParsedController, String> {
        if !requires_parent_context(entity)? {
            return parse_controller(entity);
        }
        let chain = self.fixed_parent_chain(entity)?;
        let mut parsed = parse_fixed_parent_controller(entity)?;
        parsed.parent_chain = chain;
        Ok(parsed)
    }
}

pub fn parse_controller_in(vmf: &Vmf, entity: &Entity) -> Result<ParsedController, String> {
    if !requires_parent_context(entity)? {
        return parse_controller(entity);
    }
    ParentContext::new(vmf)?.parse_controller(entity)
}
