use std::collections::VecDeque;
use std::sync::Arc;

use map_core::instance_order::NestedCounts;

use super::*;
use crate::DiagnosticCode;

pub(super) fn component(name: &str) -> Result<(), String> {
    let local = name.strip_prefix('@').unwrap_or(name);
    if name.len() > MAX_LIGHTING_ORIGIN_NAME_BYTES || !local.split('-').all(valid_component) {
        return Err(format!(
            "Local instance names require at most {MAX_LIGHTING_ORIGIN_NAME_BYTES} bytes of nonempty ASCII letter, digit or underscore components joined by hyphens"
        ));
    }
    Ok(())
}

pub fn validate_fixup_name(name: &str) -> Result<(), &'static str> {
    if name.len() <= MAX_FIELD_BYTES && valid_component(name) {
        Ok(())
    } else {
        Err("Use ASCII letters, digits or underscores for Fix Up Name")
    }
}

fn valid_component(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

pub(super) fn charge(work: &mut usize, amount: usize, control: &Control) -> Result<(), String> {
    control.checkpoint()?;
    *work = work
        .checked_add(amount)
        .filter(|value| *value <= MAX_GEOMETRY_WORK)
        .ok_or("Instance names exceed the shared geometry-work limit")?;
    Ok(())
}

pub(super) fn check_point(entity: &Entity) -> Result<(), String> {
    if entity.properties.get("origin").is_none() {
        return Err("Child lighting origin requires canonical property origin".into());
    }
    crate::lighting_origins::point(entity)
        .map(|_| ())
        .map_err(|_| "Child lighting origin exceeds finite Source compile bounds".into())
}

pub(super) fn admit(entity: &Entity) -> Result<(), String> {
    if !entity.solids.is_empty()
        || !entity.extra.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
    {
        return Err(
            "Child lighting origins cannot have brushes, connections or opaque blocks".into(),
        );
    }
    let fields = [
        "classname",
        "origin",
        "targetname",
        "angles",
        "angle",
        "target",
        "parentname",
        "name",
        "globalname",
        "killtarget",
    ];
    let mut seen = 0_u16;
    for (key, value) in entity.properties.iter() {
        field(key)?;
        field(value)?;
        let index = fields
            .iter()
            .position(|field| field.eq_ignore_ascii_case(key))
            .ok_or_else(|| format!("Child lighting origin property {key} is unsupported"))?;
        if key != fields[index] {
            return Err(format!(
                "Child lighting origin requires canonical property {}",
                fields[index]
            ));
        }
        let bit = 1 << index;
        if seen & bit != 0 {
            return Err(format!("Child lighting origin repeats property {key}"));
        }
        seen |= bit;
        match key {
            "classname" | "origin" => {}
            "targetname" => component(value)?,
            "angles" => {
                vector(entity, "angles")?;
            }
            "angle" => {
                if !value.parse::<f64>().is_ok_and(f64::is_finite) {
                    return Err("Child lighting origin angle must be finite".into());
                }
            }
            _ if value.is_empty() => {}
            _ => return Err(format!("Child lighting origin requires empty {key}")),
        }
    }
    if entity.properties.get("classname") != Some("info_lighting") {
        return Err("Child lighting origin requires canonical classname info_lighting".into());
    }
    component(entity.properties.get("targetname").unwrap_or(""))?;
    check_point(entity)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Fixup {
    Prefix,
    Postfix,
    None,
}

pub(super) fn fixup(entity: &Entity) -> Result<Fixup, String> {
    match entity.properties.get("fixup_style").map(str::trim) {
        None | Some("0") => Ok(Fixup::Prefix),
        Some("1") => Ok(Fixup::Postfix),
        Some("2") => Ok(Fixup::None),
        _ => Err("Instance fixup_style must be 0, 1 or 2".into()),
    }
}

struct Scope {
    style: Fixup,
    name: Result<String, &'static str>,
    inherit: bool,
    child: Arc<ordering::ScopePlan>,
}

/// Instances that the build cannot use, and why.
pub(super) type Unusable = BTreeMap<u32, Diagnostic>;

const UNKNOWN_NUMBER: &str = "An earlier unselected branch determines this nested automatic name. Collapse all or set an explicit Fix Up Name";

#[derive(Default)]
pub(super) struct Plan {
    scopes: BTreeMap<Vec<u32>, Scope>,
    pub counts: BTreeMap<u32, NestedCounts>,
    registry: Registry,
}

enum Visit {
    Placement(Vec<u32>),
    Reserved(u32, NestedCounts),
    Unknown,
}

fn enqueue(queue: &mut VecDeque<Visit>, path: &[u32], plan: &ordering::ScopePlan) {
    for &(id, saved) in &plan.name_slots {
        if let Some(counts) = saved {
            queue.push_back(Visit::Reserved(1, counts));
        } else {
            let mut child = path.to_vec();
            child.push(id);
            queue.push_back(Visit::Placement(child));
        }
    }
}

impl Plan {
    pub fn capture(
        &mut self,
        entity: &Entity,
        path: Vec<u32>,
        child: Arc<ordering::ScopePlan>,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), String> {
        let style = fixup(entity)?;
        let target = entity
            .properties
            .get("targetname")
            .filter(|name| !name.is_empty());
        let raw = target
            .or_else(|| entity.properties.get("name"))
            .unwrap_or("");
        let name = if entity.properties.iter().any(|(key, _)| {
            ["targetname", "name", "fixup_style"]
                .iter()
                .any(|field| key.eq_ignore_ascii_case(field) && key != *field)
        }) {
            Err(
                "Named instance branches require canonical targetname, name and fixup_style properties",
            )
        } else if style == Fixup::None || raw.is_empty() {
            Ok(String::new())
        } else {
            charge(work, raw.len(), control)?;
            validate_fixup_name(raw).map(|()| raw.to_owned())
        };
        charge(work, path.len() + 1 + child.name_slots.len(), control)?;
        let counts = self.counts.entry(path[0]).or_default();
        if path.len() > 1 {
            counts[path.len() - 2] += 1;
        }
        for &(_, saved) in &child.name_slots {
            if let Some(widths) = saved {
                for (count, add) in counts
                    .iter_mut()
                    .skip(path.len() - 1)
                    .zip(std::iter::once(1).chain(widths))
                {
                    *count = count
                        .checked_add(add)
                        .ok_or("Nested placement count overflow")?;
                }
            }
        }
        let scope = Scope {
            style,
            name,
            inherit: target.is_some(),
            child,
        };
        if self.scopes.insert(path, scope).is_some() {
            return Err("Repeated instance placement path".into());
        }
        Ok(())
    }

    /// Gives automatic names their numbers. Every instance must be known by now.
    pub fn number(&mut self, order: &ordering::ScopePlan, control: &Control) -> Result<(), String> {
        // VBSP appends child references to its entity queue. A collapsed slot reserves its old positions.
        let mut queue = VecDeque::new();
        enqueue(&mut queue, &[], order);
        let mut ordinal = Some(0u64);
        while let Some(visit) = queue.pop_front() {
            control.checkpoint()?;
            match visit {
                Visit::Unknown => ordinal = None,
                Visit::Reserved(n, mut counts) => {
                    ordinal = ordinal.map(|i| i + u64::from(n));
                    let next = counts[0];
                    if next != 0 {
                        counts.rotate_left(1);
                        counts[MAX_EXPANSION_DEPTH - 2] = 0;
                        queue.push_back(Visit::Reserved(next, counts));
                    }
                }
                Visit::Placement(path) => {
                    ordinal = ordinal.map(|i| i + 1);
                    let Some(scope) = self.scopes.get_mut(&path) else {
                        if path.len() != 1 {
                            return Err("Missing nested instance placement".into());
                        }
                        queue.push_back(Visit::Unknown);
                        continue;
                    };
                    if scope.style != Fixup::None
                        && matches!(&scope.name, Ok(name) if name.is_empty())
                    {
                        scope.name = ordinal
                            .map(|i| format!("InstanceAuto{i}"))
                            .ok_or(UNKNOWN_NUMBER);
                    }
                    enqueue(&mut queue, &path, &scope.child);
                }
            }
        }
        Ok(())
    }

    pub fn forget(&mut self, root: u32) {
        self.scopes.retain(|path, _| path[0] != root);
        self.counts.remove(&root);
    }

    pub fn new(parent: &Vmf, control: &Control) -> Result<Self, String> {
        Ok(Self {
            registry: Registry::new(parent, control)?,
            ..Self::default()
        })
    }

    /// The names of the instance that was placed last are used now.
    pub fn keep_placed(&mut self) {
        let placed = std::mem::take(&mut self.registry.placed);
        self.registry.generated.extend(placed.into_keys());
    }

    /// Others can use the names of an instance that is left out. It still counts
    /// for automatic names.
    pub fn drop_placed(&mut self) {
        self.registry.placed.clear();
    }

    /// Gives an entity of an instance the name that it has in the game.
    pub fn apply(
        &mut self,
        entity: &mut Entity,
        kind: entities::Kind,
        graph: &runtime::Graph<'_>,
        occurrence: &OccurrencePath,
        work: &mut usize,
        control: &Control,
    ) -> Result<Vec<usize>, NameError> {
        let path = occurrence
            .steps()
            .map(|step| step.helper)
            .collect::<Vec<_>>();
        let raw = entity
            .properties
            .unique("targetname")?
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        if let Some(name) = &raw {
            component(name)?;
        }
        let scope = |value: &str, work: &mut usize| {
            if value.starts_with('!') {
                return Ok(value.to_owned());
            }
            if let Some(prefix) = value.strip_suffix('*') {
                if !prefix.starts_with('@')
                    && self
                        .scopes
                        .get(&path)
                        .is_some_and(|scope| scope.style == Fixup::Postfix)
                {
                    return Err("An instance wildcard cannot be isolated with Postfix. Use Prefix or an exact name".into());
                }
                if !prefix.is_empty() {
                    component(prefix)?;
                }
            } else {
                component(value)?;
            }
            self.compose(&path, value, work, control)
        };
        let scoped = graph.remap(entity, scope, work, control)?;
        if let Some(raw) = raw {
            let name = entity
                .properties
                .get("targetname")
                .ok_or("Missing remapped name")?;
            self.registry
                .insert(kind, name, &path, &raw, work, control)?;
        }
        Ok(scoped)
    }

    fn compose(
        &self,
        path: &[u32],
        local: &str,
        work: &mut usize,
        control: &Control,
    ) -> Result<String, NameError> {
        if path.is_empty() || local.starts_with('@') {
            charge(work, local.len(), control)?;
            return Ok(local.to_owned());
        }
        let scope = self
            .scopes
            .get(path)
            .ok_or_else(|| "Missing instance name scope".to_owned())?;
        if scope.style == Fixup::None {
            charge(work, local.len(), control)?;
            return Ok(local.to_owned());
        }
        let unusable = |error: &&str| match *error {
            UNKNOWN_NUMBER => NameError::from(*error),
            error => NameError::unusable(error.to_owned()),
        };
        let raw = scope.name.as_deref().map_err(unusable)?;
        let name = if scope.inherit {
            self.compose(&path[..path.len() - 1], raw, work, control)?
        } else {
            raw.to_owned()
        };
        let length = local.len() + 1 + name.len();
        if length > MAX_LIGHTING_ORIGIN_NAME_BYTES {
            return Err(NameError::unusable(format!(
                "Scoped instance name exceeds {MAX_LIGHTING_ORIGIN_NAME_BYTES} bytes"
            )));
        }
        charge(work, length, control)?;
        Ok(if scope.style == Fixup::Postfix {
            format!("{local}-{name}")
        } else {
            format!("{name}-{local}")
        })
    }
}

#[derive(Default)]
pub(super) struct LocalIndex {
    pub helpers: BTreeMap<String, u32>,
}

impl LocalIndex {
    pub fn new(vmf: &Vmf, work: &mut usize, control: &Control) -> Result<Self, String> {
        let mut result = Self::default();
        let mut folded = BTreeSet::new();
        for helper in vmf.entities.iter().filter(|entity| !entity.hidden) {
            charge(work, 1, control)?;
            if helper.classname() != Some("info_lighting") {
                continue;
            }
            let name = helper.properties.get("targetname").unwrap();
            if result.helpers.len() >= MAX_OBJECTS {
                return Err("Instance lighting-origin index exceeds the object limit".into());
            }
            charge(
                work,
                name.len()
                    .checked_mul(2)
                    .ok_or("Instance name-work overflow")?,
                control,
            )?;
            if !folded.insert(name.to_ascii_lowercase()) {
                return Err(format!(
                    "Child lighting origin {} has a duplicate or case-ambiguous name: {name}",
                    helper.id
                ));
            }
            result.helpers.insert(name.to_owned(), helper.id);
        }
        Ok(result)
    }
}

/// Why an instance cannot be used, and where in it.
#[derive(Debug)]
pub(super) struct NameError {
    reason: String,
    /// The innermost comes first.
    places: Vec<String>,
    /// The build refuses a name, which is not like other problems.
    is_unusable_name: bool,
}

impl From<String> for NameError {
    fn from(reason: String) -> Self {
        Self {
            reason,
            places: Vec::new(),
            is_unusable_name: false,
        }
    }
}

impl From<&str> for NameError {
    fn from(reason: &str) -> Self {
        reason.to_owned().into()
    }
}

/// The reason and the innermost place matter most when not all of it fits. The
/// end of a long path says more than its start.
impl std::fmt::Display for NameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const LEFT_OUT: &str = "… ";
        const SEPARATOR: &str = ": ";
        const MIN_PLACE_BYTES: usize = 32;
        const MAX_PLACES_BYTES: usize = MAX_FIELD_BYTES / 4;
        let places = self
            .places
            .iter()
            .map(|place| place.len() + SEPARATOR.len());
        let places = places.sum::<usize>();
        let room = match places + self.reason.len() <= MAX_FIELD_BYTES {
            true => MAX_FIELD_BYTES,
            false => MAX_FIELD_BYTES - LEFT_OUT.len() - places.min(MAX_PLACES_BYTES),
        };
        let mut text = without_middle(&self.reason, room);
        for place in &self.places {
            let longer = format!("{place}{SEPARATOR}{text}");
            if longer.len() <= MAX_FIELD_BYTES {
                text = longer;
                continue;
            }
            let taken = LEFT_OUT.len() + SEPARATOR.len() + text.len();
            let room = MAX_FIELD_BYTES.saturating_sub(taken);
            if room >= MIN_PLACE_BYTES {
                let start = place.ceil_char_boundary(place.len() - room);
                text = format!("{LEFT_OUT}{}{SEPARATOR}{text}", &place[start..]);
            } else if text.len() + LEFT_OUT.len() <= MAX_FIELD_BYTES {
                text.insert_str(0, LEFT_OUT);
            }
            break;
        }
        formatter.write_str(&text)
    }
}

/// Long names and values stand in the middle of a message.
fn without_middle(text: &str, max_bytes: usize) -> String {
    const LEFT_OUT: &str = "…";
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let kept = (max_bytes - LEFT_OUT.len()) / 2;
    let start = &text[..text.floor_char_boundary(kept)];
    let end = &text[text.ceil_char_boundary(text.len() - kept)..];
    format!("{start}{LEFT_OUT}{end}")
}

impl NameError {
    pub fn unusable(reason: String) -> Self {
        Self {
            is_unusable_name: true,
            ..reason.into()
        }
    }

    pub fn code(&self) -> Option<DiagnosticCode> {
        self.is_unusable_name
            .then_some(DiagnosticCode::InstanceName)
    }

    pub fn within(mut self, place: String) -> Self {
        self.places.push(place);
        self
    }
}

#[derive(Default)]
struct Registry {
    // Runtime aliases are checked on the complete scene alongside parent and output lookups.
    lighting_origins: BTreeSet<String>,
    entities: BTreeSet<String>,
    generated: BTreeSet<String>,
    /// Names of the instance that is being placed.
    placed: BTreeMap<String, (Vec<u32>, String, bool)>,
}

impl Registry {
    pub fn new(parent: &Vmf, control: &Control) -> Result<Self, String> {
        let mut registry = Self::default();
        for entity in parent.entities.iter().filter(|entity| !entity.hidden) {
            control.checkpoint()?;
            let class = entity.classname();
            let is_origin = class.is_some_and(|class| class.eq_ignore_ascii_case("info_lighting"));
            let properties = entity.properties.iter();
            let names = properties.filter(|(key, _)| key.eq_ignore_ascii_case("targetname"));
            for (_, name) in names {
                let name = name.to_ascii_lowercase();
                if is_origin {
                    registry.lighting_origins.insert(name.clone());
                }
                registry.entities.insert(name);
            }
        }
        Ok(registry)
    }

    fn insert(
        &mut self,
        kind: entities::Kind,
        name: &str,
        path: &[u32],
        raw: &str,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), NameError> {
        charge(work, name.len(), control)?;
        let folded = name.to_ascii_lowercase();
        let (root_names, root_kind) = match kind {
            entities::Kind::LightingOrigin => (&self.lighting_origins, "helper"),
            _ => (&self.entities, "entity"),
        };
        let label = kind.label();
        if root_names.contains(&folded) {
            return Err(NameError::unusable(format!(
                "Scoped {label} name collides with a visible root {root_kind}: {name}"
            )));
        }
        let unique = matches!(
            kind,
            entities::Kind::LightingOrigin | entities::Kind::SpotlightTarget
        );
        if self.generated.contains(&folded)
            || self
                .placed
                .get(&folded)
                .is_some_and(|(scope, original, single)| {
                    unique || *single || scope != path || original != raw
                })
        {
            return Err(NameError::unusable(format!(
                "Scoped {label} name collides with another generated name: {name}"
            )));
        }
        self.placed
            .insert(folded, (path.to_vec(), raw.to_owned(), unique));
        Ok(())
    }
}
