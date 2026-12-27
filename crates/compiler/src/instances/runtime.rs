use map_core::{connections, references};
use source_formats::fgd::{Catalog, ClassKind};
use source_formats::vmf::format_vec3;

use super::*;

pub fn runtime_class(class: &str) -> bool {
    !class.is_empty()
        && !map_core::light::is_not_compiled_as_entity(class)
        && !matches!(
            class,
            "worldspawn"
                | "func_instance"
                | "func_instance_parms"
                | "func_detail"
                | "func_occluder"
                | "func_viscluster"
                | "env_cubemap"
                | "env_sprite"
                | "light"
                | "light_spot"
                | "light_environment"
                | "env_fog_controller"
                | "info_player_terrorist"
                | "info_player_counterterrorist"
                | "func_water"
                | "func_water_analog"
        )
        && source_formats::entity_resources::ModelUse::prop(class).is_none()
}

pub(super) fn field_bytes(entity: &Entity) -> Option<usize> {
    entity
        .properties
        .iter()
        .chain(
            entity
                .connections
                .iter()
                .flatten()
                .map(|c| (c.output.as_str(), c.value.as_str())),
        )
        .try_fold(0usize, |total, (key, value)| {
            total.checked_add(key.len())?.checked_add(value.len())
        })
}

pub(super) fn point(entity: &Entity) -> Result<BTreeSet<String>, String> {
    if !entity.solids.is_empty() || !entity.extra.is_empty() {
        return Err("Child point entities cannot contain brushes or opaque blocks".into());
    }
    checked_fields(entity, entity.classname().ok_or("Child needs a classname")?)
}

pub(super) fn link_field(key: &str) -> bool {
    matches!(
        key,
        "targetname"
            | "target"
            | "parentname"
            | "parentattachment"
            | "killtarget"
            | "lightingorigin"
            | "damagefilter"
            | "filtername"
            | "vscripts"
            | "thinkfunction"
            | "globalname"
    )
}

pub(super) fn checked_fields(entity: &Entity, class: &str) -> Result<BTreeSet<String>, String> {
    let mut seen = BTreeSet::new();
    for (key, value) in entity.properties.iter() {
        field(key)?;
        field(value)?;
        let lower = key.to_ascii_lowercase();
        if key.is_empty() || key.trim() != key || key.contains('#') {
            return Err(format!("Child {class} has an ambiguous property {key:?}"));
        }
        if !seen.insert(lower.clone()) {
            return Err(format!("Child {class} repeats property {key}"));
        }
        if matches!(lower.as_str(), "classname" | "origin" | "angles" | "angle") && key != lower {
            return Err(format!("Child {class} requires canonical property {lower}"));
        }
        if lower == "hammerid" {
            return Err(format!(
                "Child {class} property {key} is set by the compiler"
            ));
        }
    }
    Ok(seen)
}

pub(super) fn admit(entity: &Entity, catalog: &Catalog) -> Result<(), String> {
    point(entity)?;
    let class = entity.classname().ok_or("Missing runtime classname")?;
    if !runtime_class(class) || class != class.to_ascii_lowercase() {
        return Err(format!(
            "Expected a canonical runtime point classname, got {class}"
        ));
    }
    match catalog.class(class).map(|c| c.kind) {
        Some(ClassKind::Point) => {}
        Some(_) => return Err(format!("{class} is not a point entity")),
        None if !matches!(
            class,
            "logic_script"
                | "info_target"
                | "logic_relay"
                | "logic_timer"
                | "logic_auto"
                | "logic_branch"
                | "logic_case"
                | "math_counter"
                | "move_rope"
                | "keyframe_rope"
        ) =>
        {
            return Err(format!(
                "Load a point definition for {class} to identify instance fields"
            ));
        }
        None => {}
    }
    for (key, value) in entity.properties.iter() {
        let lower = key.to_ascii_lowercase();
        if lower == "model" && value.starts_with('*') {
            return Err("A child cannot reuse a compiled brush model number".into());
        }
        if class == "logic_script"
            && lower.starts_with("group")
            && !references::is_script_group(class, key)
        {
            return Err(format!(
                "CS:S logic_script has no {key} slot. Use Group00 through Group14 or Group16"
            ));
        }
    }
    entities::check_pose(entity, entities::Kind::Runtime)
}

#[derive(Default)]
struct RuntimeGroup<'a> {
    members: Vec<&'a Entity>,
    classes: BTreeSet<&'a str>,
}

pub(super) struct ScopedOutputs<'a> {
    pub indices: &'a BTreeMap<u32, Vec<usize>>,
    pub partial_collapse: bool,
}

#[derive(Default)]
struct RuntimeNames<'a> {
    buckets: BTreeMap<Vec<u8>, Vec<&'a str>>,
    groups: BTreeMap<&'a str, RuntimeGroup<'a>>,
}

impl<'a> RuntimeNames<'a> {
    fn new(scene: &'a Vmf, work: &mut usize, control: &Control) -> Result<Self, String> {
        let mut names = Self::default();
        for entity in &scene.entities {
            names::charge(work, 1, control)?;
            let Some((_, class)) = references::seen_in_game(entity) else {
                continue;
            };
            for name in entity
                .properties
                .get_all("targetname")
                .filter(|name| !name.is_empty())
            {
                names::charge(work, name.len() + class.len(), control)?;
                let group = names.groups.entry(name).or_default();
                if group.members.is_empty() {
                    names
                        .buckets
                        .entry(connections::native_name_key(name))
                        .or_default()
                        .push(name);
                }
                group.members.push(entity);
                group.classes.insert(class);
            }
        }
        Ok(names)
    }

    fn matching(
        &self,
        query: &str,
        work: &mut usize,
        control: &Control,
    ) -> Result<Vec<&'a str>, String> {
        names::charge(work, query.len(), control)?;
        let (prefix, wildcard) = query
            .split_once('*')
            .map_or((query, false), |(prefix, _)| (prefix, true));
        let key = connections::native_name_key(prefix);
        let mut found = Vec::new();
        for (candidate, names) in self.buckets.range(key.clone()..) {
            if !(candidate == &key || wildcard && candidate.starts_with(&key)) {
                break;
            }
            for &name in names {
                control.checkpoint()?;
                let mut remaining = MAX_GEOMETRY_WORK - *work;
                let matches = connections::bounded_event_name_matches(name, query, &mut remaining)?;
                *work = MAX_GEOMETRY_WORK - remaining;
                if matches {
                    found.push(name);
                }
            }
        }
        Ok(found)
    }

    fn unique(
        &self,
        query: &str,
        work: &mut usize,
        control: &Control,
    ) -> Result<Option<&'a Entity>, String> {
        let names = self.matching(query, work, control)?;
        if let [name] = names.as_slice()
            && let [entity] = self.groups[name].members.as_slice()
        {
            return Ok(Some(*entity));
        }
        Ok(None)
    }

    fn conflict(
        &self,
        child: &Entity,
        source: &SourceOrigin,
        provenance: &Provenance,
        scoped: &ScopedOutputs<'_>,
        work: &mut usize,
        control: &Control,
    ) -> Result<Option<String>, String> {
        let Some((name, _)) = references::seen_in_game(child) else {
            return Ok(None);
        };
        if !name.is_empty()
            && let Some(other) = self
                .matching(name, work, control)?
                .into_iter()
                .find(|&other| other != name)
        {
            return Ok(Some(format!(
                "CS:S matches both {name:?} and {other:?}. Choose distinct instance names"
            )));
        }
        let Some(indices) = scoped.indices.get(&child.id) else {
            return Ok(None);
        };
        for &index in indices {
            let link = child
                .connections
                .as_ref()
                .and_then(|links| links.get(index))
                .ok_or("Missing scoped instance output")?;
            let target = link.fields().next().ok_or("Missing scoped output target")?;
            let matches = self.matching(target, work, control)?;
            if !target.contains('*') && matches.as_slice() == [target] {
                continue;
            }
            if scoped.partial_collapse {
                return Ok(Some(format!(
                    "Collapse all visible references together to check {} to {target:?} against every placement",
                    link.output
                )));
            }
            for reached in matches {
                let entity = self.groups[reached].members[0];
                let destination = provenance.get(&format!("entity:{}", entity.id));
                if destination
                    .is_none_or(|other| !Arc::ptr_eq(&source.occurrence, &other.occurrence))
                {
                    return Ok(Some(format!(
                        "Scoped output {} to {target:?} also reaches {reached:?} outside this instance",
                        link.output
                    )));
                }
            }
        }
        Ok(None)
    }
}

pub(super) struct Graph<'a> {
    definitions: &'a Catalog,
    by_name: RuntimeNames<'a>,
    parents: BTreeMap<&'a str, Option<&'a Entity>>,
    parent_ids: BTreeSet<u32>,
    fixed_frames: BTreeSet<u32>,
    classes: BTreeSet<&'a str>,
}

impl<'a> Graph<'a> {
    pub fn new(
        scene: &'a Vmf,
        definitions: &'a Catalog,
        work: &mut usize,
        control: &Control,
    ) -> Result<Self, String> {
        let mut classes = BTreeSet::new();
        let mut parents = BTreeMap::new();
        let mut parent_ids = BTreeSet::new();
        let mut fixed_frames = BTreeSet::new();
        let mut dependents = BTreeMap::<_, Vec<_>>::new();
        let by_name = RuntimeNames::new(scene, work, control)?;
        for entity in scene.entities.iter().filter(|e| !e.hidden) {
            names::charge(work, 1, control)?;
            let Some(class) = entity.classname() else {
                continue;
            };
            classes.insert(class);
            let parent = if let Some(raw) = entity
                .properties
                .get("parentname")
                .filter(|s| !s.is_empty())
            {
                let name = parent(raw)?.0;
                if let std::collections::btree_map::Entry::Vacant(entry) = parents.entry(name) {
                    let destination = by_name.unique(name, work, control)?;
                    if let Some(parent) = destination {
                        parent_ids.insert(parent.id);
                    }
                    entry.insert(destination);
                }
                Some(name)
            } else {
                None
            };
            if crate::map::resets_angles(class) || brush_models::two_way_door(entity)? {
                if let Some(name) = parent {
                    if let Some(parent) = parents[name] {
                        dependents.entry(parent.id).or_default().push(entity.id);
                    }
                } else {
                    fixed_frames.insert(entity.id);
                }
            }
        }
        let mut pending = fixed_frames.iter().copied().collect::<Vec<_>>();
        while let Some(id) = pending.pop() {
            control.checkpoint()?;
            if let Some(children) = dependents.remove(&id) {
                names::charge(work, children.len(), control)?;
                for child in children {
                    if fixed_frames.insert(child) {
                        pending.push(child);
                    }
                }
            }
        }
        Ok(Self {
            definitions,
            classes,
            parents,
            parent_ids,
            fixed_frames,
            by_name,
        })
    }

    pub fn is_parent(&self, entity: &Entity) -> bool {
        self.parent_ids.contains(&entity.id)
    }

    pub fn parent_rotates(&self, raw: &str) -> Result<bool, String> {
        let name = parent(raw)?.0;
        let Some(parent) = self.parents.get(name).copied().flatten() else {
            return Err(format!(
                "Rotated child movement requires one parent named {name:?} in the same instance"
            ));
        };
        let class = parent.classname().unwrap_or_default();
        if map_core::instance_parameters::runtime_brush_class(class).is_some()
            && !crate::brush_model_pose::retains_angles(class)
            && !crate::map::resets_angles(class)
        {
            return Err(format!(
                "Rotated child movement requires a parent with a known orientation. Parent {name:?} is a {class}"
            ));
        }
        Ok(!self.fixed_frames.contains(&parent.id))
    }

    fn by_class(&self, value: &str, work: &mut usize, control: &Control) -> Result<bool, String> {
        let class = self.classes.contains(value.to_ascii_lowercase().as_str())
            || self.definitions.class(value).is_some();
        Ok(class && self.by_name.matching(value, work, control)?.is_empty())
    }

    fn name_parameter(
        &self,
        class: &str,
        spec: &connections::Spec,
        work: &mut usize,
        control: &Control,
    ) -> Result<bool, NameError> {
        if spec.parameter.is_empty() {
            return Ok(false);
        }
        if spec.input.eq_ignore_ascii_case("SetParent")
            || spec.input.eq_ignore_ascii_case("SetTarget")
        {
            return Ok(true);
        }
        let mut typed = None;
        let mut consider = |class: &str, work: &mut usize| -> Result<(), NameError> {
            let Some(definition) = self.definitions.class(class) else {
                return Ok(());
            };
            names::charge(
                work,
                definition.inputs.len().saturating_mul(spec.input.len() + 1),
                control,
            )?;
            let Some(input) = definition
                .inputs
                .iter()
                .find(|input| input.name.eq_ignore_ascii_case(&spec.input))
            else {
                return Ok(());
            };
            let rename = references::reference_kind(&input.kind)
                && !(input.kind == "target_name_or_class"
                    && self.by_class(&spec.parameter, work, control)?);
            if typed
                .replace(rename)
                .is_some_and(|previous| previous != rename)
            {
                return Err(format!(
                    "{} has inconsistent input types for {}",
                    spec.target, spec.input
                )
                .into());
            }
            Ok(())
        };
        if spec.target.eq_ignore_ascii_case("!self") {
            consider(class, work)?;
        } else {
            let names = self.by_name.matching(&spec.target, work, control)?;
            if names.is_empty() {
                consider(&spec.target, work)?;
            }
            let mut seen = BTreeSet::new();
            for name in names {
                let classes = &self.by_name.groups[name].classes;
                names::charge(work, classes.len(), control)?;
                for &class in classes {
                    if seen.insert(class) {
                        consider(class, work)?;
                    }
                }
            }
        }
        Ok(typed == Some(true))
    }

    pub fn remap(
        &self,
        entity: &mut Entity,
        mut scope: impl FnMut(&str, &mut usize) -> Result<String, NameError>,
        work: &mut usize,
        control: &Control,
    ) -> Result<Vec<usize>, NameError> {
        let class = entity
            .classname()
            .ok_or("Child entity needs a classname")?
            .to_owned();
        let definition = self.definitions.class(&class);
        for (key, value) in &mut entity.properties.0 {
            if value.is_empty() {
                continue;
            }
            let lower = key.to_ascii_lowercase();
            if lower == "vscripts" {
                crate::vscripts::files(value)?;
                continue;
            }
            if let Some(definition) = definition {
                names::charge(
                    work,
                    definition.properties.len().saturating_mul(key.len() + 1),
                    control,
                )?;
            }
            let kind = definition
                .and_then(|d| d.property(key))
                .map(|p| p.kind.as_str());
            let builtin = matches!(
                lower.as_str(),
                "targetname"
                    | "parentname"
                    | "target"
                    | "killtarget"
                    | "lightingorigin"
                    | "damagefilter"
                    | "filtername"
                    | "master"
                    | "nextkey"
                    | "chainstodoor"
            ) || references::builtin_target(Some(&class), key).is_some();
            if !builtin
                && !kind.is_some_and(|kind| {
                    matches!(kind, "target_source" | "filterclass")
                        || references::reference_kind(kind)
                })
            {
                continue;
            }
            if kind == Some("target_name_or_class") && self.by_class(value, work, control)? {
                continue;
            }
            let (name, suffix) = if lower == "parentname" {
                parent(value)?
            } else {
                (value.as_str(), "")
            };
            let mut renamed = scope(name, work)?;
            renamed.push_str(suffix);
            field(&renamed)?;
            *value = renamed;
        }
        let mut scoped = Vec::new();
        for (index, connection) in entity.connections.iter_mut().flatten().enumerate() {
            names::charge(
                work,
                1 + connection.output.len() + connection.value.len(),
                control,
            )?;
            let separator = connections::separator(connection);
            field(&connection.output)?;
            field(&connection.value)?;
            let spec = connections::parse(connection)?;
            spec.validate(separator)?;
            if spec.input.eq_ignore_ascii_case("AddOutput") {
                return Err("Child AddOutput cannot safely scope a runtime property or connection. Author the connection directly".into());
            }
            if spec.input.eq_ignore_ascii_case("RunScriptFile") {
                crate::vscripts::file(&spec.parameter)?;
            }
            let target = if self.by_class(&spec.target, work, control)? {
                spec.target.clone()
            } else {
                scope(&spec.target, work)?
            };
            if target != spec.target {
                scoped.push(index);
            }
            let parameter = if self.name_parameter(&class, &spec, work, control)? {
                scope(&spec.parameter, work)?
            } else {
                spec.parameter
            };
            let mut fields = connection.fields().collect::<Vec<_>>();
            fields[0] = &target;
            fields[2] = &parameter;
            let value = fields.join(&separator.to_string());
            field(&value)?;
            connection.value = value;
        }
        Ok(scoped)
    }
}

fn parent(value: &str) -> Result<(&str, &str), String> {
    let Some((name, attachment)) = value.split_once(',') else {
        return Ok((value, ""));
    };
    if name.is_empty() || attachment.trim().is_empty() || attachment.contains(',') {
        return Err("parentname needs a target and one optional attachment".into());
    }
    Ok(value.split_at(name.len()))
}

fn parent_target<'a>(
    entity: &Entity,
    destinations: &RuntimeNames<'a>,
    visiting: &mut BTreeSet<u32>,
    work: &mut usize,
    control: &Control,
) -> Result<Option<&'a Entity>, String> {
    if !visiting.insert(entity.id) {
        return Err(format!("Parent cycle through entity {}", entity.id));
    }
    let Some(raw) = entity
        .properties
        .unique("parentname")?
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let (name, _) = parent(raw)?;
    let target = destinations.unique(name, work, control)?.ok_or_else(|| {
        format!(
            "Parent {name} on entity {} must identify one visible runtime entity",
            entity.id
        )
    })?;
    Ok(Some(target))
}

pub(super) fn check_links(
    vmf: &Vmf,
    provenance: &Provenance,
    scoped: Option<ScopedOutputs<'_>>,
    work: &mut usize,
    control: &Control,
    mut unusable: Option<&mut names::Unusable>,
) -> Result<(), Diagnostic> {
    if provenance.is_empty() {
        return Ok(());
    }
    let general = |message: String| Diagnostic::error(message, None, None);
    let destinations = RuntimeNames::new(vmf, work, control).map_err(general)?;
    let mut checked = BTreeSet::new();
    for child in vmf.entities.iter().filter(|e| !e.hidden) {
        control.checkpoint().map_err(general)?;
        let origin = provenance.get(&format!("entity:{}", child.id));
        let source = if let Some(source) = origin {
            source
        } else {
            let Some(raw) = child
                .properties
                .get("parentname")
                .filter(|raw| !raw.is_empty() && !raw.starts_with('!'))
            else {
                continue;
            };
            let name = raw.split_once(',').map_or(raw, |(name, _)| name);
            let matches = destinations
                .matching(name, work, control)
                .map_err(general)?;
            let Some(source) = matches.into_iter().find_map(|name| {
                let parent = destinations.groups[name].members[0];
                provenance.get(&format!("entity:{}", parent.id))
            }) else {
                continue;
            };
            source
        };
        let (owner, file, original, _) = &source.legacy;
        let problem = |message: String| {
            Diagnostic::error(
                format!("Instance {owner} in {file}, child {original}: {message}"),
                Some(format!("entity:{owner}")),
                child.origin(),
            )
        };
        if unusable
            .as_deref()
            .is_some_and(|bad| bad.contains_key(owner))
        {
            continue;
        }
        if origin.is_some()
            && let Some(scoped) = &scoped
            && let Some(message) = destinations
                .conflict(child, source, provenance, scoped, work, control)
                .map_err(general)?
        {
            let mut error = problem(message);
            error.code = Some(crate::DiagnosticCode::InstanceName);
            let Some(bad) = unusable.as_deref_mut() else {
                return Err(error);
            };
            bad.insert(*owner, error);
            continue;
        }
        if child.properties.get("parentname").is_none_or(str::is_empty) {
            continue;
        }
        let mut current = child;
        let mut visiting = BTreeSet::new();
        while !checked.contains(&current.id) {
            names::charge(work, 1, control).map_err(general)?;
            match parent_target(current, &destinations, &mut visiting, work, control) {
                Ok(Some(parent)) => current = parent,
                Ok(None) => break,
                Err(message) => {
                    let error = problem(message);
                    let Some(bad) = unusable.as_deref_mut() else {
                        return Err(error);
                    };
                    bad.insert(*owner, error);
                    visiting.clear();
                    break;
                }
            }
        }
        checked.extend(visiting);
    }
    Ok(())
}

pub(super) fn transform_fields(
    entity: &mut Entity,
    definitions: &Catalog,
    transform: map_core::edit::Transform,
) -> Result<(), map_core::EditError> {
    use map_core::{EditError, transform::transform_point};
    let Some(class) = entity.classname().and_then(|name| definitions.class(name)) else {
        return Ok(());
    };
    let inherited = class.name.eq_ignore_ascii_case("env_entity_maker")
        && entity
            .properties
            .get("parentname")
            .is_some_and(|name| !name.is_empty())
        && entity.properties.get("PostSpawnInheritAngles") == Some("1");
    for (key, value) in &mut entity.properties.0 {
        if key.eq_ignore_ascii_case("angles")
            || (class.name.eq_ignore_ascii_case("env_viewpunch")
                && key.eq_ignore_ascii_case("punchangle"))
            || (inherited && key.eq_ignore_ascii_case("PostSpawnDirection"))
            || key.eq_ignore_ascii_case("origin")
            || value.is_empty()
        {
            continue;
        }
        let Some(property) = class.property(key) else {
            continue;
        };
        let point = |raw: &str| {
            parse_vec3(raw).filter(|v| v.is_finite()).ok_or_else(|| {
                EditError::Invalid(format!(
                    "{} {key} requires three finite numbers",
                    class.name
                ))
            })
        };
        let position = |raw: &str| {
            let moved = transform_point(point(raw)?, transform)?;
            if moved.abs().max_element() > crate::map::MAX_COMPILE_COORD {
                return Err(EditError::Invalid(format!(
                    "{} {key} exceeds Source compile bounds",
                    class.name
                )));
            }
            Ok(format_vec3(moved))
        };
        *value = match property.kind.as_str() {
            "origin" => position(value)?,
            "axis" => {
                let (start, end) = value.split_once(',').ok_or_else(|| {
                    EditError::Invalid(format!("{} {key} needs two axis endpoints", class.name))
                })?;
                format!("{}, {}", position(start)?, position(end)?)
            }
            "angle" if transform.rotation != DVec3::ZERO => format_vec3(
                map_core::transform::transform_angles(point(value)?, transform)?,
            ),
            _ => continue,
        };
    }
    Ok(())
}
