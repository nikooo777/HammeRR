use crate::connections::event_name_matches as native_match;
use std::collections::{BTreeMap, BTreeSet};

use source_formats::fgd::Catalog;
use source_formats::keyvalues::Node;
use source_formats::vmf::Entity;

use super::build_links::BuildLinks;
use super::{Change, Location, Lookup, Reach, Reference, name_error, record_key};
use crate::{Document, EditError, Transaction, instance_order, light};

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

pub(crate) struct Work(usize);

impl Work {
    pub(crate) fn new() -> Self {
        Self(MAX_WORK)
    }

    pub(crate) fn charge(&mut self, amount: usize) -> Result<(), String> {
        self.0 = self
            .0
            .checked_sub(amount)
            .ok_or("Rename exceeds its reference work limit")?;
        Ok(())
    }
}

pub(super) fn source_label(reference: &Reference) -> String {
    let entity = format!("Entity {}", reference.source);
    match &reference.location {
        Location::Property { key, .. } => format!("{entity} property {key}"),
        Location::Connection { index, field, .. } => format!(
            "{entity} connection {} {}",
            index + 1,
            if *field == 0 { "target" } else { "parameter" }
        ),
    }
}

#[derive(Clone, Copy)]
pub(super) struct After<'a> {
    pub(super) names: &'a BTreeMap<u32, &'a str>,
    pub(super) classes: &'a BTreeMap<u32, &'a str>,
}

pub(super) struct InGame<'a> {
    pub(super) name: &'a str,
    pub(super) class: &'a str,
    pub(super) hidden: bool,
    pub(super) is_overlay: bool,
}

pub(super) fn in_game<'a>(entity: &'a Entity, after: Option<After<'a>>) -> Option<InGame<'a>> {
    let name = after
        .and_then(|after| after.names.get(&entity.id).copied())
        .unwrap_or_else(|| entity.properties.get("targetname").unwrap_or_default());
    let class = after
        .and_then(|after| after.classes.get(&entity.id).copied())
        .unwrap_or_else(|| entity.classname().unwrap_or_default());
    let is_overlay = light::is_named_overlay(class, name);
    light::class_in_game(class, name).map(|class| InGame {
        name,
        class,
        hidden: light::is_left_out_as(entity, class),
        is_overlay,
    })
}

struct Resolved {
    ids: BTreeSet<u32>,
    by_class: bool,
}

fn resolved(
    document: &Document,
    after: Option<After<'_>>,
    query: &str,
    classes: bool,
    hidden: bool,
    work: &mut Work,
) -> Result<Resolved, String> {
    let mut result = BTreeSet::new();
    for entity in &document.vmf().entities {
        work.charge(super::properties_work(entity, "targetname"))?;
        let Some(InGame { name, .. }) =
            in_game(entity, after).filter(|entity| hidden || !entity.hidden)
        else {
            continue;
        };
        work.charge(name.len().saturating_add(query.len()).saturating_add(1))?;
        if !name.is_empty() && native_match(name, query) {
            result.insert(entity.id);
        }
    }
    let by_class = classes && result.is_empty();
    if by_class {
        for entity in &document.vmf().entities {
            work.charge(super::properties_work(entity, "classname"))?;
            let Some(InGame { class, .. }) =
                in_game(entity, after).filter(|entity| hidden || !entity.hidden)
            else {
                continue;
            };
            work.charge(class.len().saturating_add(query.len()).saturating_add(1))?;
            if !class.is_empty() && native_match(class, query) {
                result.insert(entity.id);
            }
        }
    }
    Ok(Resolved {
        ids: result,
        by_class,
    })
}

fn nobody_left_in_class(reference: &Reference) -> String {
    format!(
        "{} ({}) finds its target by class and would reach nothing. Change that link first",
        source_label(reference),
        reference.target,
    )
}

pub(super) fn names_collide(left: &str, right: &str) -> bool {
    native_match(left, right) || native_match(right, left)
}

pub(super) fn one_link_can_reach_both(left: &str, right: &str) -> bool {
    crate::connections::native_name_key(left) == crate::connections::native_name_key(right)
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
    after: After<'_>,
    reference: &Reference,
    replacement: &str,
    expected: &BTreeSet<u32>,
    work: &mut Work,
) -> Result<(), String> {
    let classes = reference.finds_classes;
    for hidden in [false, true] {
        let before = resolved(document, None, &reference.target, classes, hidden, work)?;
        let after = resolved(document, Some(after), replacement, classes, hidden, work)?;
        if before.by_class && !before.ids.is_empty() && after.ids.is_empty() {
            return Err(nobody_left_in_class(reference));
        }
        let mut changed = before.ids.symmetric_difference(&after.ids);
        if changed.all(|id| expected.contains(id)) {
            continue;
        }
        return Err(format!(
            "{} uses {} and would then reach other entities. {}",
            source_label(reference),
            reference.target,
            reference.reason
        ));
    }
    Ok(())
}

/// The compiler writes named overlays after all other entities.
fn first_named<'a>(
    compiled: &[&'a Entity],
    after: Option<After<'a>>,
    query: &str,
    work: &mut Work,
) -> Result<Option<u32>, String> {
    let mut first_overlay = None;
    for &entity in compiled {
        work.charge(super::properties_work(entity, "targetname"))?;
        let Some(InGame {
            name, is_overlay, ..
        }) = in_game(entity, after).filter(|entity| !entity.hidden)
        else {
            continue;
        };
        work.charge(name.len().saturating_add(query.len()).saturating_add(1))?;
        if name.is_empty() || !native_match(name, query) {
            continue;
        }
        if !is_overlay {
            return Ok(Some(entity.id));
        }
        first_overlay.get_or_insert(entity.id);
    }
    Ok(first_overlay)
}

/// Some links use only the first entity with a name, in the order of the compiled map.
pub(super) fn first_recipient_moves(
    compiled: &[&Entity],
    after: After<'_>,
    reference: &Reference,
    replacement: &str,
    work: &mut Work,
) -> Result<bool, String> {
    if !reaches_one_by_name(reference) {
        return Ok(false);
    }
    let before = first_named(compiled, None, &reference.target, work)?;
    Ok(before.is_some() && before != first_named(compiled, Some(after), replacement, work)?)
}

fn reaches_one_by_name(reference: &Reference) -> bool {
    reference.picks_one() && reference.read_as_name && !reference.is_resolved_in_game()
}

pub(super) fn uses_another_first(name: &str) -> String {
    format!("The game uses only the first entity named {name}, and that would be another one.")
}

/// Changed entities can leave or join a class in the game: an overlay exists
/// there only while it has a name.
pub(super) struct ClassMoves<'a> {
    after: After<'a>,
    classes: BTreeSet<&'a str>,
}

impl<'a> ClassMoves<'a> {
    pub(super) fn find(
        document: &'a Document,
        after: After<'a>,
        work: &mut Work,
    ) -> Result<Self, String> {
        work.charge(document.vmf().entities.len())?;
        let mut classes = BTreeSet::new();
        for entity in &document.vmf().entities {
            if !after.names.contains_key(&entity.id) && !after.classes.contains_key(&entity.id) {
                continue;
            }
            let class_before = in_game(entity, None).map(|entity| entity.class);
            let class_after = in_game(entity, Some(after)).map(|entity| entity.class);
            if class_before != class_after {
                classes.extend(class_before.into_iter().chain(class_after));
            }
        }
        Ok(Self { after, classes })
    }

    /// The change of a link that addresses entities by their class.
    pub(super) fn plan(
        &self,
        document: &Document,
        reference: &Reference,
        work: &mut Work,
    ) -> Result<Option<Change>, String> {
        work.charge(self.classes.len().saturating_add(1))?;
        if !reference.read_as_name
            || reference.is_resolved_in_game()
            || !self
                .classes
                .iter()
                .any(|class| native_match(class, &reference.target))
            || !reference.finds_classes
        {
            return Ok(None);
        }
        let mut change = None;
        for hidden in [true, false] {
            let target = &reference.target;
            let before = resolved(document, None, target, true, hidden, work)?.ids;
            let after = resolved(document, Some(self.after), target, true, hidden, work)?.ids;
            if !before.is_empty() && after.is_empty() {
                return Err(nobody_left_in_class(reference));
            }
            change = if !after.is_subset(&before) {
                let reason =
                    format!("It reaches every {target}, so it will reach this entity too.");
                Some((Reach::Added, !before.is_empty(), reason))
            } else if after != before {
                let reach = Reach::Fewer;
                Some((
                    reach,
                    reference.picks_one(),
                    reach.reason(reference, target),
                ))
            } else {
                None
            };
        }
        Ok(change.map(|(reach, review, reason)| Change {
            replacement: reference.target.clone(),
            after: reference.value.clone(),
            changed: false,
            review,
            reach,
            reason,
            reference: reference.clone(),
        }))
    }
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
                "Several names cannot be changed at once in a map with instances or instance parameters (entity {}). Rename one name at a time",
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
        if light::class_in_game(entity.classname().unwrap_or_default(), name).is_none() {
            continue;
        }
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

fn loses_everyone(reference: &Reference) -> String {
    format!(
        "{} uses {}, and no visible entity that has this name now would keep it. {}",
        source_label(reference),
        reference.target,
        if reference.certain {
            "Keep one entity with it, or give all of them the same new name."
        } else {
            reference.reason.as_str()
        }
    )
}

/// What several new names do to the links of a map.
struct LinkPlanner<'a> {
    document: &'a Document,
    names: &'a [EntityNameChange],
    before_names: BTreeMap<u32, &'a str>,
    after: After<'a>,
    captured: BTreeSet<u32>,
    left_out: BTreeSet<u32>,
    build_links: BuildLinks<'a>,
    class_moves: ClassMoves<'a>,
    compiled: Vec<&'a Entity>,
}

impl LinkPlanner<'_> {
    fn is_visible(&self, ids: &BTreeSet<u32>) -> bool {
        ids.iter().any(|id| !self.left_out.contains(id))
    }

    fn spells_an_old_name(&self, text: &str) -> bool {
        let names = self.names.iter();
        let changed = names.filter(|name| name.old_name.as_deref() != Some(&name.new_name));
        let mut old = changed.filter_map(|name| name.old_name.as_deref());
        old.any(|name| !name.is_empty() && name.eq_ignore_ascii_case(text))
    }

    fn build_link(
        &mut self,
        reference: &Reference,
        work: &mut Work,
    ) -> Result<Option<Change>, String> {
        let Some(link) = self.build_links.plan(reference, work)? else {
            return Ok(None);
        };
        if link.reach == Reach::Lost {
            return Err(loses_everyone(reference));
        }
        if link.breaks_the_build {
            return Err(format!(
                "{} can use only one entity named {}, and several would have that name.",
                source_label(reference),
                link.replacement
            ));
        }
        Ok(Some(Change {
            review: link.build_decides,
            ..link.into_change(reference.clone(), true)
        }))
    }

    fn change(&mut self, reference: &Reference, work: &mut Work) -> Result<Option<Change>, String> {
        if reference.target.len() > MAX_REFERENCE_BYTES {
            return Err("Reference exceeds the bulk rename field limit".into());
        }
        if reference.is_resolved_in_game() {
            return Ok(None);
        }
        if reference.lookup != Lookup::Game {
            return self.build_link(reference, work);
        }
        if !reference.read_as_name {
            work.charge(self.names.len())?;
            let may_be_a_link = self.spells_an_old_name(&reference.target);
            return Ok(may_be_a_link.then(|| Change::to_check(reference.clone())));
        }
        let pairs = self.names.iter().map(|name| {
            (
                name.old_name.as_deref().unwrap_or_default(),
                name.new_name.as_str(),
            )
        });
        if !affected(pairs, &reference.target, work)? {
            return self.class_moves.plan(self.document, reference, work);
        }
        let exact = !reference.target.contains('*');
        let before = named(self.document, &BTreeMap::new(), &reference.target, work)?;
        let common = (reference.certain && exact)
            .then(|| common_new_name(&before, self.after.names))
            .flatten();
        let replacement = common.unwrap_or(&reference.target).to_owned();
        let after = named(self.document, self.after.names, &replacement, work)?;
        let kept = before
            .intersection(&after)
            .copied()
            .collect::<BTreeSet<_>>();
        let reach = if common.is_some() {
            let spellings_before = || {
                let spellings = before.iter().filter_map(|id| self.before_names.get(id));
                spellings.collect::<BTreeSet<_>>().len()
            };
            match after.difference(&before).count() {
                0 if reference.picks_one() && spellings_before() > 1 => Reach::Wider {
                    others: before.len() - 1,
                },
                0 => Reach::Same,
                others => Reach::Wider { others },
            }
        } else if !exact || before.is_empty() || before == after {
            Reach::Same
        } else if kept.is_empty() || self.is_visible(&before) && !self.is_visible(&kept) {
            return Err(loses_everyone(reference));
        } else if kept == before {
            Reach::Added
        } else {
            Reach::Left {
                others: kept.len(),
                joined: after.len() - kept.len(),
            }
        };
        let nobody = BTreeSet::new();
        let expected = match reach {
            Reach::Same => &nobody,
            Reach::Wider { .. } => &after,
            Reach::Added | Reach::Left { .. } | Reach::Fewer | Reach::Lost => &self.captured,
        };
        check_recipients(
            self.document,
            self.after,
            reference,
            &replacement,
            expected,
            work,
        )?;
        let moves =
            first_recipient_moves(&self.compiled, self.after, reference, &replacement, work)?;
        let reason = match reach {
            _ if moves => uses_another_first(&replacement),
            Reach::Same if common.is_some_and(|name| name != reference.target) => {
                "Exact reference rewritten from the original name mapping".into()
            }
            Reach::Same => "Unchanged reference preserves its original target identities".into(),
            _ => reach.reason(reference, &replacement),
        };
        let mut after = reference.value.clone();
        after.replace_range(reference.span.clone(), &replacement);
        Ok(Some(Change {
            changed: after != reference.value,
            reference: reference.clone(),
            replacement,
            after,
            review: moves,
            reach,
            reason,
        }))
    }
}

/// Why several names cannot be changed, and the link that is in the way.
struct Refusal {
    reason: String,
    link: Option<Box<Change>>,
}

impl From<String> for Refusal {
    fn from(reason: String) -> Self {
        Self { reason, link: None }
    }
}

fn planned_references(
    document: &Document,
    names: &[EntityNameChange],
    scan: Vec<Reference>,
    work: &mut Work,
) -> Result<Vec<Change>, Refusal> {
    admit_scope(document, names, work)?;
    let after_names = names
        .iter()
        .map(|name| (name.entity, name.new_name.as_str()))
        .collect::<BTreeMap<_, _>>();
    let no_classes = BTreeMap::new();
    let after = After {
        names: &after_names,
        classes: &no_classes,
    };
    let left_out = document.vmf().entities.iter();
    let left_out = left_out.filter(|entity| light::is_left_out(entity));
    let mut planner = LinkPlanner {
        document,
        names,
        before_names: names
            .iter()
            .filter_map(|name| Some((name.entity, name.old_name.as_deref()?)))
            .collect(),
        after,
        captured: after_names.keys().copied().collect(),
        left_out: left_out.map(|entity| entity.id).collect(),
        build_links: BuildLinks::new(document, &after_names, None),
        class_moves: ClassMoves::find(document, after, work)?,
        compiled: instance_order::compiled_entities(document).map_err(|error| error.to_string())?,
    };
    let mut changes = Vec::new();
    for reference in scan {
        match planner.change(&reference, work) {
            Ok(change) => changes.extend(change),
            Err(reason) => {
                return Err(Refusal {
                    reason,
                    link: Some(Box::new(Change::in_the_way(reference))),
                });
            }
        }
    }
    let mut final_values = BTreeMap::new();
    for change in changes.iter().rev().filter(|change| change.changed) {
        final_values
            .entry(record_key(&change.reference))
            .or_insert_with(|| change.reference.value.clone())
            .replace_range(change.reference.span.clone(), &change.replacement);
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
    let mut validated = || {
        let scan = super::checked::scan_checked(document, catalog)?;
        validate_names(document, catalog, &names, &mut work)?;
        let after_names = names
            .iter()
            .map(|name| (name.entity, name.new_name.as_str()))
            .collect();
        super::keeps_path_names(document, &after_names, &BTreeMap::new())?;
        planned_references(document, &names, scan, &mut work)
    };
    let (references, error) = match validated() {
        Ok(references) => (references, None),
        Err(Refusal { reason, link }) => {
            (link.map(|link| *link).into_iter().collect(), Some(reason))
        }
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
