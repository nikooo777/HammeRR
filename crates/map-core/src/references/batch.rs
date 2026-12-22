use crate::connections::event_name_matches as native_match;
use std::collections::{BTreeMap, BTreeSet};

use source_formats::fgd::Catalog;
use source_formats::keyvalues::Node;

use super::{Change, Location, Reach, Reference, name_error, record_key};
use crate::{Document, EditError, Transaction};

pub const MAX_BULK_RENAME_ENTITIES: usize = 256;
pub const MAX_BULK_RENAME_MAP_ENTITIES: usize = 8192;
const MAX_WORK: usize = 64 * 1024 * 1024;
const MAX_REFERENCE_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityNameChange {
    pub entity: u32,
    pub old_name: Option<String>,
    pub new_name: String,
}

#[derive(Debug, Clone)]
pub struct BulkRenamePlan {
    pub revision: u64,
    pub names: Vec<EntityNameChange>,
    pub references: Vec<Change>,
    pub error: Option<String>,
}

pub(super) struct Work(usize);

impl Work {
    pub(super) fn new() -> Self {
        Self(MAX_WORK)
    }

    fn charge(&mut self, amount: usize) -> Result<(), String> {
        self.0 = self
            .0
            .checked_sub(amount)
            .ok_or("Rename exceeds its reference work limit")?;
        Ok(())
    }
}

fn source_label(reference: &Reference) -> String {
    match &reference.location {
        Location::Property { key, .. } => format!("Entity {} property {key}", reference.source),
        Location::Connection { index, field, .. } => format!(
            "Entity {} connection {} {}",
            reference.source,
            index + 1,
            if *field == 0 { "target" } else { "parameter" }
        ),
    }
}

fn resolved(
    document: &Document,
    names: &BTreeMap<u32, &str>,
    query: &str,
    classes: bool,
    hidden: bool,
    work: &mut Work,
) -> Result<BTreeSet<u32>, String> {
    let mut result = BTreeSet::new();
    for entity in &document.vmf().entities {
        if !hidden && entity.hidden {
            continue;
        }
        work.charge(super::properties_work(entity, "targetname"))?;
        let name = names
            .get(&entity.id)
            .copied()
            .unwrap_or_else(|| entity.properties.get("targetname").unwrap_or_default());
        work.charge(name.len().saturating_add(query.len()).saturating_add(1))?;
        if !name.is_empty() && native_match(name, query) {
            result.insert(entity.id);
        }
    }
    if classes && result.is_empty() {
        for entity in &document.vmf().entities {
            if !hidden && entity.hidden {
                continue;
            }
            work.charge(super::properties_work(entity, "classname"))?;
            let class = entity.classname().unwrap_or_default();
            work.charge(class.len().saturating_add(query.len()).saturating_add(1))?;
            if !class.is_empty() && native_match(class, query) {
                result.insert(entity.id);
            }
        }
    }
    Ok(result)
}

fn classes_allowed(document: &Document, catalog: &Catalog, reference: &Reference) -> bool {
    match &reference.location {
        Location::Connection { field, .. } => *field == 0,
        Location::Property { key, .. } => document
            .entity(reference.source)
            .and_then(|entity| entity.classname())
            .and_then(|name| catalog.class(name))
            .and_then(|class| class.property(key))
            .is_some_and(|property| property.kind == "target_name_or_class"),
    }
}

pub(super) fn names_collide(left: &str, right: &str) -> bool {
    native_match(left, right) || native_match(right, left)
}

pub(super) fn affected<'a>(
    names: impl Iterator<Item = (&'a str, &'a str)>,
    target: &str,
    work: &mut Work,
) -> Result<bool, String> {
    let mut matched = false;
    for (old, new) in names {
        work.charge(
            old.len()
                .saturating_add(new.len())
                .saturating_add(target.len())
                .saturating_add(1),
        )?;
        matched |= !old.is_empty() && native_match(old, target) || native_match(new, target);
    }
    Ok(matched)
}

pub(super) fn check_recipients(
    document: &Document,
    catalog: &Catalog,
    after_names: &BTreeMap<u32, &str>,
    reference: &Reference,
    replacement: &str,
    expected: &BTreeSet<u32>,
    work: &mut Work,
) -> Result<(), String> {
    let classes = classes_allowed(document, catalog, reference);
    for hidden in [false, true] {
        let before = resolved(
            document,
            &BTreeMap::new(),
            &reference.target,
            classes,
            hidden,
            work,
        )?;
        let after = resolved(document, after_names, replacement, classes, hidden, work)?;
        if before == after
            || !expected.is_empty()
                && before
                    .symmetric_difference(&after)
                    .all(|id| expected.contains(id))
        {
            continue;
        }
        return Err(format!(
            "{} ({}) would change target identities {before:?} → {after:?}; {}",
            source_label(reference),
            reference.target,
            reference.reason
        ));
    }
    Ok(())
}

fn validate_names(
    document: &Document,
    catalog: &Catalog,
    names: &[EntityNameChange],
    work: &mut Work,
) -> Result<(), String> {
    for name in names {
        if let Some(error) = name_error(&name.new_name) {
            return Err(format!("Entity {}: {error}", name.entity));
        }
        if name.new_name.len() > crate::repeat::MAX_NAME_BYTES {
            return Err(format!(
                "Entity {}: names must fit {} UTF-8 bytes",
                name.entity,
                crate::repeat::MAX_NAME_BYTES
            ));
        }
        let entity = document
            .entity(name.entity)
            .ok_or("Entity no longer exists")?;
        work.charge(super::properties_work(entity, "targetname"))?;
        work.charge(super::properties_work(entity, "classname"))?;
        if entity.properties.get_all("targetname").count() > 1
            || entity.properties.get_all("classname").count() != 1
        {
            return Err(format!(
                "Entity {} needs unambiguous classname and targetname fields",
                name.entity
            ));
        }
        if entity
            .classname()
            .and_then(|name| catalog.class(name))
            .and_then(|class| class.property("targetname"))
            .is_some_and(|property| {
                property.read_only || property.validate(&name.new_name).is_err()
            })
        {
            return Err(format!(
                "Entity {} definition does not permit the proposed name",
                name.entity
            ));
        }
        if let Some(old) = name.old_name.as_deref().filter(|name| !name.is_empty())
            && name_error(old).is_some()
        {
            return Err(format!(
                "Entity {} has a special or malformed old name {old:?}; resolve it individually before bulk rename",
                name.entity
            ));
        }
    }
    Ok(())
}

fn opaque_nodes(nodes: &[Node], names: &[EntityNameChange], work: &mut Work) -> Result<(), String> {
    for node in nodes {
        if let Some(value) = node.as_str() {
            for name in names {
                work.charge(
                    value
                        .len()
                        .saturating_add(name.new_name.len())
                        .saturating_add(1),
                )?;
                if name
                    .old_name
                    .as_deref()
                    .is_some_and(|old| !old.is_empty() && value.eq_ignore_ascii_case(old))
                    || value.eq_ignore_ascii_case(&name.new_name)
                {
                    return Err(format!(
                        "Opaque field {} contains affected name {value}; its binding cannot be rewritten safely",
                        node.key
                    ));
                }
            }
        } else if let Some(children) = node.children() {
            opaque_nodes(children, names, work)?;
        }
    }
    Ok(())
}

fn admit_scope(
    document: &Document,
    names: &[EntityNameChange],
    work: &mut Work,
) -> Result<(), String> {
    opaque_nodes(&document.vmf().extra, names, work)?;
    opaque_nodes(&document.vmf().world.extra, names, work)?;
    for entity in &document.vmf().entities {
        if entity.classname().is_some_and(|name| {
            [
                "func_instance",
                "func_instance_io_proxy",
                "func_instance_parms",
            ]
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known))
        }) {
            return Err(format!(
                "Entity {} has instance-scoped name bindings; bulk rename requires an authored map without unresolved instance scopes",
                entity.id
            ));
        }
        if let Some((key, _)) = entity.properties.0.iter().find(|(key, value)| {
            !value.trim().is_empty()
                && (key.eq_ignore_ascii_case("vscripts")
                    || key.eq_ignore_ascii_case("thinkfunction"))
        }) {
            return Err(format!(
                "Entity {} has {key}; script name lookups cannot be preserved by bulk rename",
                entity.id
            ));
        }
        if let Some(connection) = entity.connections.iter().flatten().find(|connection| {
            connection.fields().nth(1).is_some_and(|input| {
                crate::connections::is_dynamic_input(input) || input.eq_ignore_ascii_case("Command")
            })
        }) {
            return Err(format!(
                "Entity {} output {} uses dynamic name bindings; resolve those before bulk rename",
                entity.id, connection.output
            ));
        }
        opaque_nodes(&entity.extra, names, work)?;
    }
    Ok(())
}

fn named(
    document: &Document,
    names: &BTreeMap<u32, &str>,
    query: &str,
    work: &mut Work,
) -> Result<BTreeSet<u32>, String> {
    let mut result = BTreeSet::new();
    for entity in &document.vmf().entities {
        work.charge(super::properties_work(entity, "targetname"))?;
        let name = names
            .get(&entity.id)
            .copied()
            .unwrap_or_else(|| entity.properties.get("targetname").unwrap_or_default());
        work.charge(query.len().saturating_add(1))?;
        if name.eq_ignore_ascii_case(query) {
            result.insert(entity.id);
        }
    }
    Ok(result)
}

fn common_new_name<'a>(holders: &BTreeSet<u32>, names: &BTreeMap<u32, &'a str>) -> Option<&'a str> {
    let mut holders = holders.iter().map(|id| names.get(id).copied());
    let first = holders.next()??;
    holders
        .all(|name| name.is_some_and(|name| name.eq_ignore_ascii_case(first)))
        .then_some(first)
}

fn planned_references(
    document: &Document,
    catalog: &Catalog,
    names: &[EntityNameChange],
    scan: Vec<Reference>,
    work: &mut Work,
) -> Result<Vec<Change>, String> {
    admit_scope(document, names, work)?;
    let after_names = names
        .iter()
        .map(|name| (name.entity, name.new_name.as_str()))
        .collect::<BTreeMap<_, _>>();
    let captured = after_names.keys().copied().collect::<BTreeSet<_>>();
    let nobody = BTreeSet::new();
    let visible = |ids: &BTreeSet<u32>| {
        ids.iter()
            .any(|&id| document.entity(id).is_some_and(|entity| !entity.hidden))
    };
    let mut changes = Vec::new();
    let mut replacements = Vec::new();
    for reference in scan {
        if reference.target.len() > MAX_REFERENCE_BYTES {
            return Err("Reference exceeds the bulk rename field limit".into());
        }
        if reference.target.starts_with('!') {
            continue;
        }
        let pairs = names.iter().map(|name| {
            (
                name.old_name.as_deref().unwrap_or_default(),
                name.new_name.as_str(),
            )
        });
        if !affected(pairs, &reference.target, work)? {
            continue;
        }
        let exact = !reference.target.contains('*');
        let before = named(document, &BTreeMap::new(), &reference.target, work)?;
        let common = (reference.certain && exact)
            .then(|| common_new_name(&before, &after_names))
            .flatten();
        let replacement = common.unwrap_or(&reference.target).to_owned();
        let after = named(document, &after_names, &replacement, work)?;
        let reach = if common.is_some() {
            match after.difference(&before).count() {
                0 => Reach::Same,
                others => Reach::Wider { others },
            }
        } else if !exact || before.is_empty() || before == after {
            Reach::Same
        } else if after.is_empty() || visible(&before) && !visible(&after) {
            return Err(format!(
                "{} uses {}, and no visible entity would keep that name. {}",
                source_label(&reference),
                reference.target,
                if reference.certain {
                    "Keep one entity with it, or give all of them the same new name."
                } else {
                    reference.reason.as_str()
                }
            ));
        } else if before.is_subset(&after) {
            Reach::Added
        } else {
            Reach::Left {
                others: after.len(),
            }
        };
        let expected = match reach {
            Reach::Same => &nobody,
            Reach::Wider { .. } => &after,
            Reach::Added | Reach::Left { .. } | Reach::Lost => &captured,
        };
        check_recipients(
            document,
            catalog,
            &after_names,
            &reference,
            &replacement,
            expected,
            work,
        )?;
        let reason = match reach {
            Reach::Same if common.is_some_and(|name| name != reference.target) => {
                "Exact reference rewritten from the original name mapping".into()
            }
            Reach::Same => "Unchanged reference preserves its original target identities".into(),
            _ => reach.reason(&reference, &replacement),
        };
        let mut after = reference.value.clone();
        after.replace_range(reference.span.clone(), &replacement);
        let changed = after != reference.value;
        replacements.push(replacement);
        changes.push(Change {
            reference,
            after,
            changed,
            review: false,
            reach,
            reason,
        });
    }
    let mut final_values = BTreeMap::new();
    for (change, replacement) in changes
        .iter()
        .zip(&replacements)
        .rev()
        .filter(|(change, _)| change.changed)
    {
        final_values
            .entry(record_key(&change.reference))
            .or_insert_with(|| change.reference.value.clone())
            .replace_range(change.reference.span.clone(), replacement);
    }
    for change in &mut changes {
        if let Some(value) = final_values.get(&record_key(&change.reference)) {
            change.after = value.clone();
        }
    }
    Ok(changes)
}

pub fn plan_many(
    document: &Document,
    catalog: &Catalog,
    renames: &[(u32, String)],
) -> Result<BulkRenamePlan, String> {
    if renames.is_empty()
        || renames.len() > MAX_BULK_RENAME_ENTITIES
        || document.vmf().entities.len() > MAX_BULK_RENAME_MAP_ENTITIES
    {
        return Err(format!(
            "Capture 1–{MAX_BULK_RENAME_ENTITIES} entities in a map with at most {MAX_BULK_RENAME_MAP_ENTITIES} entities"
        ));
    }
    if renames
        .iter()
        .any(|(_, name)| name.len() > crate::repeat::MAX_NAME_BYTES)
    {
        return Err(format!(
            "Names must fit {} UTF-8 bytes",
            crate::repeat::MAX_NAME_BYTES
        ));
    }
    if renames
        .iter()
        .map(|(id, _)| *id)
        .collect::<BTreeSet<_>>()
        .len()
        != renames.len()
    {
        return Err("Capture each entity once".into());
    }
    let names = renames
        .iter()
        .map(|(id, new_name)| {
            let entity = document
                .entity(*id)
                .ok_or_else(|| format!("Entity {id} no longer exists"))?;
            Ok(EntityNameChange {
                entity: *id,
                old_name: entity.properties.get("targetname").map(str::to_owned),
                new_name: new_name.clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut work = Work::new();
    let validated = super::checked::scan_checked(document, catalog).and_then(|scan| {
        validate_names(document, catalog, &names, &mut work)?;
        planned_references(document, catalog, &names, scan, &mut work)
    });
    let (references, error) = match validated {
        Ok(references) => (references, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    Ok(BulkRenamePlan {
        revision: document.revision(),
        names,
        references,
        error,
    })
}

pub fn apply_many(tx: &mut Transaction, plan: &BulkRenamePlan) -> Result<(), EditError> {
    if tx.document().revision() != plan.revision {
        return Err(EditError::Invalid(
            "Map changed; preview all names again".into(),
        ));
    }
    if let Some(error) = &plan.error {
        return Err(EditError::Invalid(error.clone()));
    }
    for name in &plan.names {
        let entity = tx
            .document()
            .entity(name.entity)
            .ok_or_else(|| EditError::Invalid("Renamed entity no longer exists".into()))?;
        if entity.properties.get("targetname") != name.old_name.as_deref() {
            return Err(EditError::Invalid(
                "Entity name changed; preview all names again".into(),
            ));
        }
    }
    let records = super::checked_changes(tx.document(), &plan.references)?;
    for name in &plan.names {
        tx.entity_mut(name.entity)?
            .properties
            .set("targetname", &name.new_name);
    }
    super::apply_changes(tx, &records)
}
