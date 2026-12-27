use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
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
pub const MAX_NAME_MATCH_BYTES: usize = 128 * 1024 * 1024;
const EF_NODRAW: i32 = 0x20;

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

type ParentValidator<'a> =
    dyn FnMut(&Entity, &Entity, Option<&str>, bool) -> Result<(), String> + 'a;

fn identifier<'a>(entity: &'a Entity, key: &str) -> Result<Option<&'a str>, String> {
    let value = raw_property(entity, key)?;
    if let Some(raw) = value {
        validate_identifier(raw, key)?;
    }
    Ok(value)
}

fn validate_identifier(value: &str, key: &str) -> Result<(), String> {
    if value != value.trim() || value.len() > MAX_NAME_BYTES || value.chars().any(char::is_control)
    {
        return Err(format!(
            "{key} needs an exact identifier within {MAX_NAME_BYTES} bytes without control or surrounding whitespace"
        ));
    }
    Ok(())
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
    fixed_parent_fields(&entity.properties.0)
}

pub fn fixed_parent_fields(fields: &[(String, String)]) -> Result<Option<&str>, String> {
    let mut parent = None;
    let mut attachment = None;
    for (key, value) in fields {
        let base = key
            .split_once('#')
            .map_or(key.as_str(), |(base, _)| base)
            .trim_end_matches(' ');
        let slot = if base.eq_ignore_ascii_case("parentname") {
            &mut parent
        } else if base.eq_ignore_ascii_case("parentattachment") {
            &mut attachment
        } else {
            continue;
        };
        if key != base || slot.replace(value.as_str()).is_some() {
            return Err(format!(
                "Fixed parent bindings require one unaliased {base}"
            ));
        }
    }
    if attachment.is_some_and(|value| !matches!(value.trim(), "" | "0")) {
        return Err(
            "Fixed parent bindings do not support separate parentattachment metadata".into(),
        );
    }
    if let Some(name) = parent {
        validate_identifier(name, "parentname")?;
    }
    Ok(parent.filter(|name| !name.is_empty()))
}

pub fn validate_parent_target(name: &str, key: &str) -> Result<(), String> {
    validate_identifier(name, key)?;
    if name.contains(',') {
        return Err(format!("{key} does not support model attachments"));
    }
    if name.is_empty() || name.contains(['*', '?', '!']) {
        return Err(format!("{key} requires one exact authored targetname"));
    }
    Ok(())
}

fn validate_pose_properties(entity: &Entity) -> Result<(), String> {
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
    Ok(())
}

fn pose(entity: &Entity) -> Result<Option<DVec3>, String> {
    validate_pose_properties(entity)?;
    let origin = if let Some(origin) = property(entity, "origin")? {
        if origin.len() > MAX_NAME_BYTES {
            return Err("Fixed parent origin exceeds 256 bytes".into());
        }
        Some(crate::measurements::origin_from_entity(entity)?)
    } else {
        None
    };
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
    Ok(origin)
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
                if !base
                    .trim_end_matches(' ')
                    .eq_ignore_ascii_case("targetname")
                {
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
                names.push((
                    name,
                    if base.ends_with(' ') {
                        Target::Ambiguous
                    } else {
                        candidate
                    },
                ));
            }
        }
        Ok(Self { names, ids })
    }

    pub fn fixed_parent_chain(&self, entity: &Entity) -> Result<Vec<u32>, String> {
        self.checked_parent_chain(entity, None)
    }

    pub fn parent_chain_with(
        &self,
        entity: &Entity,
        validate_parent: &mut ParentValidator<'_>,
    ) -> Result<Vec<u32>, String> {
        self.checked_parent_chain(entity, Some(validate_parent))
    }

    fn checked_parent_chain(
        &self,
        entity: &Entity,
        validate_parent: Option<&mut ParentValidator<'_>>,
    ) -> Result<Vec<u32>, String> {
        if !matches!(self.ids.get(&entity.id), Some(Target::Unique(source)) if std::ptr::eq(*source, entity))
        {
            return Err("Source entity is missing or duplicated in its parent context".into());
        }
        pose(entity)?;
        let mut remaining = MAX_NAME_MATCH_BYTES;
        self.parent_chain(entity, &mut remaining, validate_parent)
    }

    pub fn client_point_with(
        &self,
        name: &str,
        validate_parent: &mut ParentValidator<'_>,
    ) -> Result<(&'a Entity, DVec3), String> {
        self.checked_client_point(name, Some(validate_parent))
    }

    pub fn fixed_client_point(&self, name: &str) -> Result<(&'a Entity, DVec3), String> {
        self.checked_client_point(name, None)
    }

    pub fn named_entity(&self, name: &str, key: &str) -> Result<&'a Entity, String> {
        let mut remaining = MAX_NAME_MATCH_BYTES;
        self.named_entity_bounded(name, key, &mut remaining)
    }

    fn checked_client_point(
        &self,
        name: &str,
        validate_parent: Option<&mut ParentValidator<'_>>,
    ) -> Result<(&'a Entity, DVec3), String> {
        let mut remaining = MAX_NAME_MATCH_BYTES;
        let target = self.named_entity_bounded(name, "Point binding", &mut remaining)?;
        let (origin, flags) = fixed_point(target, "Point binding")?;
        if flags == 0 {
            return Err("Enable Transmit to client on the named info_target".into());
        }
        if target.properties.iter().any(|(key, _)| {
            key.split_once('#')
                .is_some_and(|(base, _)| base.eq_ignore_ascii_case("effects"))
        }) {
            return Err("Client point bindings require an unsuffixed effects property".into());
        }
        let effects = property(target, "effects")?
            .unwrap_or("0")
            .parse::<i32>()
            .map_err(|_| "Fixed info_target effects must be an integer")?;
        if effects & EF_NODRAW != 0 {
            return Err("Remove EF_NODRAW from the named info_target".into());
        }
        let origin = origin.ok_or("Fixed info_target requires an authored origin")?;
        self.parent_chain(target, &mut remaining, validate_parent)?;
        Ok((target, origin))
    }

    fn parent_chain(
        &self,
        entity: &Entity,
        remaining: &mut usize,
        mut validate_parent: Option<&mut ParentValidator<'_>>,
    ) -> Result<Vec<u32>, String> {
        let mut visited = BTreeSet::from([entity.id]);
        let mut chain = Vec::new();
        let mut current = entity;
        while let Some(binding) = fixed_parent_binding(current)? {
            if chain.len() == MAX_PARENT_DEPTH {
                return Err(format!(
                    "Fixed parent chain exceeds {MAX_PARENT_DEPTH} parents"
                ));
            }
            let (name, attachment) = match binding.split_once(',') {
                Some((name, attachment)) if validate_parent.is_some() => {
                    validate_identifier(attachment, "Parent attachment")?;
                    if attachment.is_empty() || attachment.contains(',') {
                        return Err("parentname needs exactly one attachment name".into());
                    }
                    (name, Some(attachment))
                }
                _ => (binding, None),
            };
            let parent = self.named_entity_bounded(name, "parentname", remaining)?;
            if !visited.insert(parent.id) {
                return Err("Fixed parent chain contains a cycle".into());
            }
            chain.push(parent.id);
            if let Some(check_parent) = validate_parent.as_mut()
                && (attachment.is_some() || !parent.solids.is_empty() || !is_info_target(parent)?)
            {
                if fixed_parent_binding(parent)?.is_some() {
                    return Err("Model and brush parents must be root entities".into());
                }
                if parent.solids.is_empty() {
                    pose(parent)?;
                } else {
                    validate_pose_properties(parent)?;
                }
                check_parent(current, parent, attachment, chain.len() == 1)?;
                break;
            }
            fixed_point(parent, "parentname")?;
            current = parent;
        }
        Ok(chain)
    }

    pub fn named_entity_bounded(
        &self,
        name: &str,
        key: &str,
        remaining: &mut usize,
    ) -> Result<&'a Entity, String> {
        validate_parent_target(name, key)?;
        let mut matched = None;
        for &(stored, candidate) in &self.names {
            if crate::connections::bounded_event_name_matches(stored, name, remaining)?
                && matched.replace(candidate).is_some()
            {
                return Err(format!("{key} matches multiple native targetname entries"));
            }
        }
        let target = match matched.ok_or_else(|| format!("{key} has no authored target"))? {
            Target::Unique(target) => target,
            Target::World => return Err(format!("{key} cannot refer to worldspawn")),
            Target::Ambiguous => return Err(format!("{key} matches ambiguous source entries")),
        };
        if !matches!(self.ids.get(&target.id), Some(Target::Unique(_))) {
            return Err(format!("{key} target entity ID is duplicated"));
        }
        identifier(target, "targetname")?;
        if target.hidden {
            return Err(format!("{key} requires a visible entity"));
        }
        Ok(target)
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

fn is_info_target(entity: &Entity) -> Result<bool, String> {
    Ok(identifier(entity, "classname")?
        .is_some_and(|class| class.eq_ignore_ascii_case("info_target")))
}

fn fixed_point(entity: &Entity, key: &str) -> Result<(Option<DVec3>, u32), String> {
    if !entity.solids.is_empty() {
        return Err(format!("{key} requires a visible point entity"));
    }
    if !is_info_target(entity)? {
        return Err(format!("{key} requires an ordinary fixed info_target"));
    }
    let flags = property(entity, "spawnflags")?
        .unwrap_or("0")
        .parse::<u32>()
        .map_err(|_| "Fixed info_target spawnflags must be an unsigned integer")?;
    if flags & !1 != 0 {
        return Err("Fixed info_target admits only transmission spawnflag 1".into());
    }
    Ok((pose(entity)?, flags))
}

pub fn parse_controller_in(vmf: &Vmf, entity: &Entity) -> Result<ParsedController, String> {
    if !requires_parent_context(entity)? {
        return parse_controller(entity);
    }
    ParentContext::new(vmf)?.parse_controller(entity)
}
