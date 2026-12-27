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

pub(super) struct Graph<'a> {
    definitions: &'a Catalog,
    by_name: BTreeMap<String, BTreeSet<&'a str>>,
    parents: BTreeSet<String>,
    fixed_frames: BTreeSet<String>,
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
        let mut parents = BTreeSet::new();
        let mut fixed_frames = BTreeSet::new();
        let mut dependents = BTreeMap::<_, Vec<_>>::new();
        let mut by_name = BTreeMap::<_, BTreeSet<_>>::new();
        for entity in scene.entities.iter().filter(|e| !e.hidden) {
            names::charge(work, 1, control)?;
            let Some(class) = entity.classname() else {
                continue;
            };
            classes.insert(class);
            let mut parent_name = None;
            if let Some(raw) = entity
                .properties
                .get("parentname")
                .filter(|s| !s.is_empty())
            {
                names::charge(work, raw.len(), control)?;
                let name = parent(raw)?.0.to_ascii_lowercase();
                parents.insert(name.clone());
                parent_name = Some(name);
            }
            if let Some(name) = entity
                .properties
                .get("targetname")
                .filter(|n| !n.is_empty())
            {
                names::charge(work, name.len(), control)?;
                if crate::map::resets_angles(class) || brush_models::two_way_door(entity)? {
                    if let Some(parent) = parent_name {
                        dependents
                            .entry(parent)
                            .or_default()
                            .push(name.to_ascii_lowercase());
                    } else {
                        fixed_frames.insert(name.to_ascii_lowercase());
                    }
                }
                by_name
                    .entry(name.to_ascii_lowercase())
                    .or_default()
                    .insert(class);
            }
        }
        let mut pending = fixed_frames.iter().cloned().collect::<Vec<_>>();
        while let Some(name) = pending.pop() {
            control.checkpoint()?;
            if let Some(children) = dependents.remove(&name) {
                names::charge(work, children.len(), control)?;
                for child in children {
                    if fixed_frames.insert(child.clone()) {
                        pending.push(child);
                    }
                }
            }
        }
        Ok(Self {
            definitions,
            classes,
            parents,
            fixed_frames,
            by_name,
        })
    }

    pub fn is_parent(&self, entity: &Entity) -> bool {
        entity
            .properties
            .get("targetname")
            .is_some_and(|name| self.parents.contains(&name.to_ascii_lowercase()))
    }

    pub fn parent_rotates(&self, raw: &str) -> Result<bool, String> {
        let name = parent(raw)?.0.to_ascii_lowercase();
        let Some(class) = self
            .by_name
            .get(&name)
            .filter(|classes| classes.len() == 1)
            .and_then(|classes| classes.first())
            .copied()
        else {
            return Err(format!(
                "Rotated child movement requires one parent named {name:?} in the same instance"
            ));
        };
        if map_core::instance_parameters::runtime_brush_class(class).is_some()
            && !crate::brush_model_pose::retains_angles(class)
            && !crate::map::resets_angles(class)
        {
            return Err(format!(
                "Rotated child movement requires a parent with a known orientation. Parent {name:?} is a {class}"
            ));
        }
        Ok(!self.fixed_frames.contains(&name))
    }

    fn by_class(&self, value: &str) -> bool {
        let lower = value.to_ascii_lowercase();
        !self.by_name.contains_key(&lower)
            && (self.classes.contains(lower.as_str()) || self.definitions.class(value).is_some())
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
                && !(input.kind == "target_name_or_class" && self.by_class(&spec.parameter));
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
        } else if spec.target.contains('*') {
            for (name, classes) in &self.by_name {
                names::charge(
                    work,
                    name.len() + spec.target.len() + classes.len(),
                    control,
                )?;
                if connections::event_name_matches(name, &spec.target) {
                    for class in classes {
                        consider(class, work)?;
                    }
                }
            }
        } else if let Some(classes) = self.by_name.get(&spec.target.to_ascii_lowercase()) {
            names::charge(work, classes.len(), control)?;
            for class in classes {
                consider(class, work)?;
            }
        } else {
            consider(&spec.target, work)?;
        }
        Ok(typed == Some(true))
    }

    pub fn remap(
        &self,
        entity: &mut Entity,
        mut scope: impl FnMut(&str, &mut usize) -> Result<String, NameError>,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), NameError> {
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
            if kind == Some("target_name_or_class") && self.by_class(value) {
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
        for connection in entity.connections.iter_mut().flatten() {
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
            let target = if self.by_class(&spec.target) {
                spec.target.clone()
            } else {
                scope(&spec.target, work)?
            };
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
        Ok(())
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
    destinations: &BTreeMap<String, Option<&'a Entity>>,
    visiting: &mut BTreeSet<u32>,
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
    let target = destinations
        .get(&name.to_ascii_lowercase())
        .copied()
        .flatten()
        .ok_or_else(|| {
            format!(
                "Parent {name} on entity {} must identify one visible runtime entity",
                entity.id
            )
        })?;
    Ok(Some(target))
}

pub(super) fn check_parents(
    vmf: &Vmf,
    provenance: &Provenance,
    work: &mut usize,
    control: &Control,
    mut unusable: Option<&mut names::Unusable>,
) -> Result<(), Diagnostic> {
    if provenance.is_empty() {
        return Ok(());
    }
    let general = |message: String| Diagnostic::error(message, None, None);
    let mut destinations = BTreeMap::new();
    let mut children = Vec::new();
    for entity in vmf.entities.iter().filter(|e| !e.hidden) {
        control.checkpoint().map_err(general)?;
        if let Some(name) = entity
            .properties
            .get("targetname")
            .filter(|n| !n.is_empty())
            && map_core::light::exists_in_game(entity)
        {
            names::charge(work, name.len(), control).map_err(general)?;
            destinations
                .entry(name.to_ascii_lowercase())
                .and_modify(|slot| *slot = None)
                .or_insert(Some(entity));
        }
        if entity
            .properties
            .get("parentname")
            .is_some_and(|p| !p.is_empty())
            && let Some(source) = provenance.get(&format!("entity:{}", entity.id))
        {
            children.push((entity, &source.legacy));
        }
    }
    let mut checked = BTreeSet::new();
    for (child, (owner, file, original, _)) in children {
        let mut current = child;
        let mut visiting = BTreeSet::new();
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
        while !checked.contains(&current.id) {
            names::charge(work, 1, control).map_err(general)?;
            match parent_target(current, &destinations, &mut visiting) {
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
