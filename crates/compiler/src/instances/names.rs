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
    counts: BTreeMap<u32, NestedCounts>,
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
        occurrence: &OccurrencePath,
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
        let path = occurrence
            .steps()
            .map(|step| step.helper)
            .collect::<Vec<_>>();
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

    fn number(&mut self, order: &ordering::ScopePlan, control: &Control) -> Result<(), String> {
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

    pub fn keep_only(&mut self, roots: &Unusable) {
        self.scopes.retain(|path, _| roots.contains_key(&path[0]));
        self.counts.retain(|root, _| roots.contains_key(root));
    }

    /// With a place for `unusable` instances, the names of the others are still applied.
    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        &mut self,
        parent: &Vmf,
        expanded: &mut Vmf,
        provenance: &Provenance,
        order: &ordering::ScopePlan,
        mut unusable: Option<&mut Unusable>,
        work: &mut usize,
        control: &Control,
    ) -> Result<BTreeMap<u32, NestedCounts>, Diagnostic> {
        self.number(order, control)
            .map_err(|error| Diagnostic::error(error, None, None))?;
        let mut registry = None;
        for entity in &mut expanded.entities {
            charge(work, 1, control).map_err(|error| Diagnostic::error(error, None, None))?;
            use entities::Kind;
            let Some(kind) = entities::kind(entity) else {
                continue;
            };
            let key = match kind {
                Kind::LightingOrigin | Kind::SpotlightTarget => "targetname",
                Kind::Spot => "target",
                Kind::StaticProp => "lightingorigin",
                _ => continue,
            };
            let Some(raw) = entity.properties.get(key).filter(|raw| !raw.is_empty()) else {
                continue;
            };
            let Some(source) = provenance.get(&format!("entity:{}", entity.id)) else {
                continue;
            };
            let root = source.legacy.0;
            if unusable
                .as_ref()
                .is_some_and(|unusable| unusable.contains_key(&root))
            {
                continue;
            }
            let mut resolve = || -> Result<String, NameError> {
                let path = source
                    .occurrence
                    .steps()
                    .map(|step| step.helper)
                    .collect::<Vec<_>>();
                let name = self.compose(&path, raw, work, control)?;
                charge(work, key.len() + name.len(), control)?;
                if key == "targetname" {
                    if registry.is_none() {
                        registry = Some(Registry::new(parent, work, control)?);
                    }
                    let registry = registry.as_mut().unwrap();
                    if matches!(kind, Kind::SpotlightTarget) {
                        registry.insert_target(&name, root, parent, work, control)?;
                    } else {
                        registry.insert(&name, root, work, control)?;
                    }
                }
                Ok(name)
            };
            let name = match resolve().map_err(|error| {
                let mut diagnostic = Diagnostic::error(
                    format!(
                        "Instance {}: child {} {}: {error}",
                        source.legacy.1,
                        kind.label(),
                        source.legacy.2
                    ),
                    Some(format!("entity:{root}")),
                    entity.origin(),
                );
                diagnostic.code = error.code();
                diagnostic
            }) {
                Ok(name) => name,
                Err(problem) => {
                    let Some(unusable) = &mut unusable else {
                        return Err(problem);
                    };
                    unusable.insert(root, problem);
                    if let Some(registry) = &mut registry {
                        registry.release(root);
                    }
                    continue;
                }
            };
            entity.properties.set(key, name);
        }
        Ok(self.counts.clone())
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
            error => NameError::Unusable(error.to_owned()),
        };
        let raw = scope.name.as_deref().map_err(unusable)?;
        let name = if scope.inherit {
            self.compose(&path[..path.len() - 1], raw, work, control)?
        } else {
            raw.to_owned()
        };
        let length = local.len() + 1 + name.len();
        if length > MAX_LIGHTING_ORIGIN_NAME_BYTES {
            return Err(NameError::Unusable(format!(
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

/// Tells a name that the build refuses from other problems of an instance.
#[derive(Debug)]
pub(super) enum NameError {
    Unusable(String),
    Other(String),
}

impl From<String> for NameError {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl From<&str> for NameError {
    fn from(error: &str) -> Self {
        Self::Other(error.to_owned())
    }
}

impl std::fmt::Display for NameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Unusable(message) | Self::Other(message)) = self;
        formatter.write_str(message)
    }
}

impl NameError {
    pub fn code(&self) -> Option<DiagnosticCode> {
        matches!(self, Self::Unusable(_)).then_some(DiagnosticCode::InstanceName)
    }

    pub fn within(self, place: &str) -> Self {
        match self {
            Self::Unusable(message) => Self::Unusable(format!("{place}: {message}")),
            Self::Other(message) => Self::Other(format!("{place}: {message}")),
        }
    }
}

struct Registry {
    roots: BTreeSet<String>,
    target_roots: Option<BTreeSet<String>>,
    /// With the root instance that has the name.
    generated: BTreeMap<String, u32>,
}

impl Registry {
    pub fn new(vmf: &Vmf, work: &mut usize, control: &Control) -> Result<Self, String> {
        let mut roots = BTreeSet::new();
        for helper in &vmf.entities {
            charge(work, 1, control)?;
            if helper.hidden
                || !helper
                    .classname()
                    .is_some_and(|class| class.eq_ignore_ascii_case("info_lighting"))
            {
                continue;
            }
            for name in helper.properties.get_all("targetname") {
                charge(work, name.len(), control)?;
                roots.insert(name.to_ascii_lowercase());
            }
        }
        Ok(Self {
            roots,
            target_roots: None,
            generated: BTreeMap::new(),
        })
    }

    /// Others can use the names of an instance that is left out.
    pub fn release(&mut self, root: u32) {
        self.generated.retain(|_, holder| *holder != root);
    }

    pub fn insert(
        &mut self,
        name: &str,
        root: u32,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), NameError> {
        charge(work, name.len(), control)?;
        let folded = name.to_ascii_lowercase();
        if self.roots.contains(&folded) {
            return Err(NameError::Unusable(format!(
                "Scoped lighting origin name collides with a visible root helper: {name}"
            )));
        }
        if self.generated.contains_key(&folded) {
            return Err(NameError::Unusable(format!(
                "Scoped lighting origin name collides with another generated helper: {name}"
            )));
        }
        self.generated.insert(folded, root);
        Ok(())
    }

    pub fn insert_target(
        &mut self,
        name: &str,
        root: u32,
        vmf: &Vmf,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), NameError> {
        charge(work, name.len(), control)?;
        if self.generated.contains_key(&name.to_ascii_lowercase()) {
            return Err(NameError::Unusable(format!(
                "Scoped spotlight target name collides with another generated helper: {name}"
            )));
        }
        if self.target_roots.is_none() {
            let mut roots = BTreeSet::new();
            for entity in vmf.entities.iter().filter(|entity| !entity.hidden) {
                charge(work, 1, control)?;
                for (_, name) in entity
                    .properties
                    .iter()
                    .filter(|(key, _)| key.eq_ignore_ascii_case("targetname"))
                {
                    charge(work, name.len(), control)?;
                    roots.insert(name.to_ascii_lowercase());
                }
            }
            self.target_roots = Some(roots);
        }
        if self
            .target_roots
            .as_ref()
            .unwrap()
            .contains(&name.to_ascii_lowercase())
        {
            return Err(NameError::Unusable(format!(
                "Scoped spotlight target name collides with a visible root entity: {name}"
            )));
        }
        self.insert(name, root, work, control)
    }
}
