use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::{DMat3, DVec3};
use source_formats::fgd::Catalog;

use crate::references::{InstanceRecipient, Lookup, NameIndex, Others, Recipient, Work};
use crate::{
    Document, EditError, ObjectId, Transaction, connections, edit, instance_order, light,
    references,
};

pub const MAX_SOURCES: usize = 16;
pub const MAX_COPIES: u32 = 64;
pub const MAX_OBJECTS: usize = 256;
pub const MAX_SIDES: usize = 8192;
pub const MAX_NAME_BYTES: usize = 128;

mod plan;
mod policies;
pub use plan::{Placement, Plan};
use policies::PlannedNames;
pub use policies::{
    ExternalReferences, InternalReferences, MAX_AFFIX_BYTES, MAX_NAME_INDEX, NameStyle, Naming,
    Policies,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub count: u32,
    pub translation: DVec3,
    pub rotation: DVec3,
    pub scale: DVec3,
    pub pivot: DVec3,
    pub basis: DMat3,
    pub texture_lock: bool,
}

impl Options {
    pub fn copy_scale(&self, index: u32) -> DVec3 {
        self.scale.map(|factor| factor.powf(f64::from(index)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub source: u32,
    pub copy: u32,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Copy {
    pub placement: Placement,
    pub mapping: Vec<(ObjectId, ObjectId)>,
    pub index: u32,
    pub objects: Vec<ObjectId>,
    pub names: Vec<Name>,
    pub remapped_references: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Result {
    pub copies: Vec<Copy>,
    pub narrowed_references: usize,
}

impl Result {
    pub fn objects(&self) -> Vec<ObjectId> {
        self.copies
            .iter()
            .flat_map(|copy| copy.objects.iter().copied())
            .collect()
    }
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

pub(crate) fn validate(
    document: &Document,
    ids: &[ObjectId],
    options: Options,
    catalog: &Catalog,
) -> std::result::Result<(), EditError> {
    let plan = Plan::array(options, Policies::default())?;
    validate_sources(document, ids, plan.placements.len() as u32, catalog)?;
    validate_placements(document, ids, &plan, catalog)?;
    Ok(())
}

pub fn validate_sources(
    document: &Document,
    ids: &[ObjectId],
    count: u32,
    catalog: &Catalog,
) -> std::result::Result<(), EditError> {
    validate_sources_with_limit(document, ids, count, catalog, MAX_SOURCES)
}

fn validate_sources_with_limit(
    document: &Document,
    ids: &[ObjectId],
    count: u32,
    catalog: &Catalog,
    max_sources: usize,
) -> std::result::Result<(), EditError> {
    if ids.is_empty() || ids.len() > max_sources {
        return Err(invalid(format!("Choose 1–{max_sources} source objects")));
    }
    if count == 0 || count > MAX_COPIES || ids.len() * count as usize > MAX_OBJECTS {
        return Err(invalid(
            "Use 1–64 additional copies and at most 256 new top-level objects",
        ));
    }
    if ids.iter().copied().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(invalid("Repeat sources must be distinct"));
    }
    let mut sides = 0;
    let mut objects = 0;
    for id in ids {
        match *id {
            ObjectId::Solid(id) => {
                let solid = document
                    .solid(id)
                    .ok_or(EditError::NotFound(ObjectId::Solid(id)))?;
                sides += solid.sides.len();
                objects += 1;
            }
            ObjectId::Entity(id) => {
                let entity = document
                    .entity(id)
                    .ok_or(EditError::NotFound(ObjectId::Entity(id)))?;
                if entity
                    .properties
                    .0
                    .iter()
                    .filter(|(key, _)| key.eq_ignore_ascii_case("classname"))
                    .count()
                    != 1
                {
                    return Err(invalid(format!(
                        "Entity {id} needs one unambiguous classname before repeating"
                    )));
                }
                if entity.classname().is_some_and(|class| {
                    class.eq_ignore_ascii_case("info_overlay")
                        || class.eq_ignore_ascii_case("info_overlay_transition")
                }) {
                    return Err(invalid(
                        "Overlays cannot be copied. Leave them out, then add new overlays to the copies",
                    ));
                }
                let class = entity.classname().and_then(|name| catalog.class(name));
                if entity.properties.0.iter().any(|(key, value)| {
                    !value.is_empty()
                        && (key.eq_ignore_ascii_case("nodeid")
                            || class.and_then(|class| class.property(key)).is_some_and(
                                |property| {
                                    matches!(
                                        property.kind.as_str(),
                                        "sidelist"
                                            | "side_list"
                                            | "node_dest"
                                            | "node_id"
                                            | "node_source"
                                    )
                                },
                            ))
                }) {
                    return Err(invalid(format!(
                        "Entity {id} has node/side IDs that repeat arrays cannot safely remap"
                    )));
                }
                sides += entity
                    .solids
                    .iter()
                    .map(|solid| solid.sides.len())
                    .sum::<usize>();
                objects += 1 + entity.solids.len();
            }
        }
    }
    if sides * count as usize > MAX_SIDES || objects * count as usize > MAX_OBJECTS {
        return Err(invalid(
            "Array exceeds 256 new objects including owned brushes, or 8192 new sides",
        ));
    }
    document
        .vmf()
        .validate_ids()
        .map_err(|error| invalid(error.to_string()))?;
    Ok(())
}

pub(crate) type SourceNames = BTreeMap<String, Vec<(u32, String)>>;

pub(crate) fn validate_opaque_links(
    document: &Document,
    sources: &BTreeSet<u32>,
    names: &SourceNames,
) -> std::result::Result<(), EditError> {
    if names.is_empty() {
        return Ok(());
    }
    for source in sources {
        let entity = document
            .entity(*source)
            .ok_or(EditError::NotFound(ObjectId::Entity(*source)))?;
        let script = entity.properties.0.iter().any(|(key, value)| {
            !value.trim().is_empty()
                && (key.eq_ignore_ascii_case("vscripts")
                    || key.eq_ignore_ascii_case("thinkfunction"))
        });
        let dynamic = entity.connections.iter().flatten().any(|connection| {
            connection
                .fields()
                .nth(1)
                .is_some_and(connections::is_dynamic_input)
        });
        if script || dynamic {
            return Err(invalid(format!(
                "Entity {source} uses a script or a dynamic input, so its links cannot follow renamed copies"
            )));
        }
    }
    Ok(())
}

pub(crate) fn source_names(
    document: &Document,
    ids: &[ObjectId],
) -> std::result::Result<SourceNames, EditError> {
    let mut names = SourceNames::new();
    for id in ids {
        let ObjectId::Entity(id) = *id else { continue };
        let entity = document
            .entity(id)
            .ok_or(EditError::NotFound(ObjectId::Entity(id)))?;
        let values = entity
            .properties
            .0
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("targetname"))
            .collect::<Vec<_>>();
        if values.len() > 1 {
            return Err(invalid(format!(
                "Entity {id} has duplicate targetname fields"
            )));
        }
        let Some(name) = values
            .first()
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        if name.trim() != name
            || name.len() > MAX_NAME_BYTES
            || name.starts_with('!')
            || name
                .chars()
                .any(|c| c.is_control() || matches!(c, '*' | '?' | ',' | '"'))
        {
            return Err(invalid(format!(
                "Entity {id} needs a simple, unambiguous targetname before repeating"
            )));
        }
        names
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push((id, name.to_owned()));
    }
    Ok(names)
}

pub(crate) fn unique_source_names(
    document: &Document,
    ids: &[ObjectId],
) -> std::result::Result<SourceNames, EditError> {
    let names = source_names(document, ids)?;
    let mut holders = BTreeMap::<_, Vec<&str>>::new();
    for entity in &document.vmf().entities {
        for name in entity.properties.get_all("targetname") {
            let key = connections::native_name_key(name);
            holders.entry(key).or_default().push(name);
        }
    }
    for members in names.values() {
        let name = members[0].1.as_str();
        let holders = &holders[&connections::native_name_key(name)];
        if holders.len() == 1 {
            continue;
        }
        let other = holders
            .iter()
            .find(|other| !other.eq_ignore_ascii_case(name));
        return Err(invalid(references::shared_path_name(
            name,
            other.copied().unwrap_or(name),
        )));
    }
    Ok(names)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InnerLink {
    None,
    Exact,
    Unclear,
}

/// Only links with many different patterns for similar names cost this much.
pub(crate) fn too_many_links(_: String) -> EditError {
    invalid("Too many links with similar names. Copy fewer objects at once")
}

#[derive(Clone, Copy)]
struct Named<'a> {
    /// The name as [`source_names`] lists it.
    key: &'a str,
    hidden: bool,
    recipient: Recipient,
    place: Place,
}

/// A place in the built map. Named overlays come last there. Entities of
/// instances follow one of the map, in their own order.
pub(crate) type Place = (bool, usize, usize);

/// The places of the entities that a map and its live instances add to the build.
pub(crate) struct Places(HashMap<u32, usize>);

impl Places {
    pub(crate) fn new(document: &Document) -> std::result::Result<Self, EditError> {
        let entities = instance_order::compiled_entities(document)?.into_iter();
        let places = entities.enumerate();
        Ok(Self(
            places.map(|(place, entity)| (entity.id, place)).collect(),
        ))
    }

    pub(crate) fn own(&self, entity: &source_formats::vmf::Entity) -> Place {
        let is_overlay = light::own_class_in_game(entity) == Some(light::OVERLAY_IN_GAME);
        let place = self.0.get(&entity.id).copied().unwrap_or(usize::MAX / 4);
        (is_overlay, 2 * place + 1, 0)
    }

    pub(crate) fn in_instance(&self, order: usize, child: &InstanceRecipient) -> Place {
        let is_overlay = child.class_in_game.as_deref() == Some(light::OVERLAY_IN_GAME);
        let follows = child.follows.and_then(|id| self.0.get(&id));
        (is_overlay, follows.map_or(0, |place| 2 * place + 2), order)
    }
}

/// Everything about a link that decides whom it finds.
#[derive(PartialEq, Eq, Hash)]
struct Question {
    target: String,
    lookup: references::Lookup,
    read_as_name: bool,
    certain: bool,
    by_class: bool,
    picks_one: bool,
}

#[derive(Clone, Copy)]
struct Found {
    link: InnerLink,
    /// The original also leads to something that is not copied.
    leads_outside: bool,
}

pub(crate) struct InnerLinks<'a> {
    catalog: &'a Catalog,
    copied: NameIndex<'a, Named<'a>>,
    outside: NameIndex<'a, Named<'a>>,
    visible_classes: NameIndex<'a, ()>,
    found: HashMap<Question, Found>,
    work: Work,
}

impl<'a> InnerLinks<'a> {
    pub(crate) fn new(
        document: &'a Document,
        destination: &'a Document,
        catalog: &'a Catalog,
        names: &'a SourceNames,
        in_instances: &'a [InstanceRecipient],
    ) -> std::result::Result<Self, EditError> {
        let mut keys = BTreeMap::new();
        for (key, members) in names {
            for (id, name) in members {
                keys.insert(*id, (key.as_str(), name.as_str()));
            }
        }
        let mut copied = Vec::new();
        let mut outside = Vec::new();
        let places = Places::new(document)?;
        for entity in &document.vmf().entities {
            let named = |key| Named {
                key,
                hidden: light::is_left_out(entity),
                recipient: Recipient::of(entity),
                place: places.own(entity),
            };
            if let Some(&(key, name)) = keys.get(&entity.id) {
                copied.push((name, named(key)));
            } else if let Some(name) = entity.properties.get("targetname") {
                outside.push((name, named(name)));
            }
        }
        outside.extend(in_instances.iter().enumerate().map(|(order, child)| {
            let named = Named {
                key: &child.name,
                hidden: false,
                recipient: child.recipient,
                place: places.in_instance(order, child),
            };
            (child.name.as_str(), named)
        }));
        let classes = [document, destination]
            .into_iter()
            .flat_map(|document| &document.vmf().entities)
            .filter(|entity| !light::is_left_out(entity))
            .filter_map(light::own_class_in_game);
        let classes = classes.chain(
            in_instances
                .iter()
                .filter_map(|child| child.class_in_game.as_deref()),
        );
        let classes = classes.collect::<BTreeSet<_>>();
        Ok(Self {
            catalog,
            copied: copied.into_iter().collect(),
            outside: outside.into_iter().collect(),
            visible_classes: classes.into_iter().map(|class| (class, ())).collect(),
            found: HashMap::new(),
            work: Work::new(),
        })
    }

    pub(crate) fn find(
        &mut self,
        reference: &references::Reference,
    ) -> std::result::Result<InnerLink, EditError> {
        self.inspect(reference).map(|found| found.link)
    }

    /// The copy would find only the copies and no longer what else has the name.
    fn is_narrowed(
        &mut self,
        reference: &references::Reference,
    ) -> std::result::Result<bool, EditError> {
        let found = self.inspect(reference)?;
        Ok(found.link == InnerLink::Exact && found.leads_outside)
    }

    fn inspect(
        &mut self,
        reference: &references::Reference,
    ) -> std::result::Result<Found, EditError> {
        let question = Question {
            target: reference.target.clone(),
            lookup: reference.lookup,
            read_as_name: reference.read_as_name,
            certain: reference.certain,
            by_class: reference.finds_classes,
            picks_one: reference.picks_one(),
        };
        if let Some(&known) = self.found.get(&question) {
            return Ok(known);
        }
        let found = self.look_up(reference).map_err(too_many_links)?;
        self.found.insert(question, found);
        Ok(found)
    }

    fn look_up(&mut self, reference: &references::Reference) -> std::result::Result<Found, String> {
        let mut copied = reached_by(reference, &self.copied, &mut self.work)?;
        if copied.iter().any(|named| !named.hidden) {
            copied.retain(|named| !named.hidden);
        }
        let outside = reached_by(reference, &self.outside, &mut self.work)?;
        let leads_outside = if reference.picks_one() && reference.lookup == Lookup::Game {
            let first = |found: &[Named]| {
                let visible = found.iter().filter(|named| !named.hidden);
                visible.map(|named| named.place).min()
            };
            match (first(&copied), first(&outside)) {
                (Some(copied), Some(outside)) => outside < copied,
                (Some(_), None) => false,
                (None, _) => !outside.is_empty(),
            }
        } else {
            let copies_a_visible_one = copied.iter().any(|named| !named.hidden);
            outside
                .iter()
                .any(|named| !named.hidden || !copies_a_visible_one)
        };
        let keys = copied.iter().map(|named| named.key);
        let keys = keys.collect::<BTreeSet<_>>();
        let link = match keys.first() {
            None => InnerLink::None,
            Some(key)
                if keys.len() == 1
                    && reference.certain
                    && key.eq_ignore_ascii_case(&reference.target) =>
            {
                let is_a_link = reference.reaches(&reference.target);
                let surely_finds = |named: &Named| {
                    is_a_link && !named.hidden && reference.surely_accepts(named.recipient)
                };
                if copied.iter().any(surely_finds)
                    || !outside.iter().any(|named| !named.hidden)
                        && !(reference.finds_classes && self.finds_class(reference)?)
                {
                    InnerLink::Exact
                } else {
                    InnerLink::Unclear
                }
            }
            Some(_) => InnerLink::Unclear,
        };
        Ok(Found {
            link,
            leads_outside,
        })
    }

    fn finds_class(
        &mut self,
        reference: &references::Reference,
    ) -> std::result::Result<bool, String> {
        if self.catalog.class(&reference.target).is_some() {
            return Ok(true);
        }
        let found = self
            .visible_classes
            .find(&reference.target, &mut self.work)?;
        let mut classes = self.visible_classes.entries(&found);
        Ok(classes.any(|(class, _)| reference.reaches(class)))
    }
}

fn reached_by<'a>(
    reference: &references::Reference,
    index: &NameIndex<'a, Named<'a>>,
    work: &mut Work,
) -> std::result::Result<Vec<Named<'a>>, String> {
    let holders = reference.holders_in(index, work)?.into_iter();
    let usable = holders.filter(|named| reference.accepts(named.recipient));
    Ok(usable.copied().collect())
}

pub(crate) fn narrowed_references<'a>(
    sources: &BTreeSet<u32>,
    links: &mut InnerLinks,
    scan: &'a [references::Reference],
) -> std::result::Result<Vec<&'a references::Reference>, EditError> {
    let mut narrowed = Vec::new();
    for reference in scan {
        if sources.contains(&reference.source) && links.is_narrowed(reference)? {
            narrowed.push(reference);
        }
    }
    Ok(narrowed)
}

fn ambiguous_link(reference: &references::Reference) -> EditError {
    invalid(format!(
        "Entity {} has an ambiguous internal reference to {}; inspect its references before copying it",
        reference.source, reference.target
    ))
}

fn link_out_of_copied_path<'a>(
    document: &Document,
    sources: &BTreeSet<u32>,
    scan: &'a [references::Reference],
) -> std::result::Result<Option<&'a references::Reference>, EditError> {
    let (copied_nodes, nodes_outside): (Vec<_>, Vec<_>) = document
        .vmf()
        .entities
        .iter()
        .filter(|entity| references::is_path_node(entity))
        .partition(|entity| sources.contains(&entity.id));
    let copied_nodes = copied_nodes
        .iter()
        .map(|entity| entity.id)
        .collect::<BTreeSet<_>>();
    let nodes_outside = nodes_outside
        .iter()
        .filter_map(|entity| Some((entity.properties.get("targetname")?, ())))
        .collect::<NameIndex<_>>();
    let mut work = Work::new();
    for reference in scan {
        let leaves_a_node = reference.declared
            && (reference.is_property("target") || reference.is_property("altpath"))
            && copied_nodes.contains(&reference.source);
        if leaves_a_node
            && !nodes_outside
                .find(&reference.target, &mut work)
                .map_err(too_many_links)?
                .is_empty()
        {
            return Ok(Some(reference));
        }
    }
    Ok(None)
}

pub fn duplicate_with_own_path_names(
    tx: &mut Transaction,
    ids: &[ObjectId],
    offset: DVec3,
    catalog: &Catalog,
) -> std::result::Result<Vec<ObjectId>, EditError> {
    if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(invalid("Give each object to duplicate only once"));
    }
    let document = tx.document();
    let entities = ids
        .iter()
        .filter_map(|id| match id {
            ObjectId::Entity(id) => document.entity(*id),
            ObjectId::Solid(_) => None,
        })
        .collect::<Vec<_>>();
    let name_of = |entity: &source_formats::vmf::Entity| {
        entity
            .properties
            .get("targetname")
            .filter(|name| !name.is_empty())
            .map(str::to_ascii_lowercase)
    };
    let path_names = entities
        .iter()
        .filter(|entity| references::needs_own_name(entity))
        .filter_map(|entity| name_of(entity))
        .collect::<BTreeSet<_>>();
    if !entities
        .iter()
        .any(|entity| references::is_path_node(entity) || references::needs_own_name(entity))
    {
        return edit::duplicate(tx, ids, offset);
    }
    let holders = entities
        .iter()
        .filter(|entity| name_of(entity).is_some_and(|name| path_names.contains(&name)))
        .map(|entity| ObjectId::Entity(entity.id))
        .collect::<Vec<_>>();
    let sources = entities.iter().map(|entity| entity.id).collect();
    let in_instances = tx.recipients_in_instances();
    let others = Others::in_instances(in_instances);
    let scan = references::scan_beside(document, &others, catalog);
    if let Some(reference) = link_out_of_copied_path(document, &sources, &scan)? {
        return Err(invalid(format!(
            "The copy of entity {} would also lead to {}, and two path nodes cannot lead to the same one. Select the whole path, or use Duplicate path under Edit linked path…",
            reference.source, reference.target
        )));
    }
    if path_names.is_empty() {
        return edit::duplicate(tx, ids, offset);
    }
    let names = source_names(document, &holders)?;
    validate_opaque_links(document, &sources, &names)?;
    let mut links = InnerLinks::new(document, document, catalog, &names, in_instances)?;
    let mut internal = Vec::new();
    for reference in scan
        .iter()
        .filter(|reference| sources.contains(&reference.source))
    {
        match links.find(reference)? {
            InnerLink::None => {}
            InnerLink::Exact => internal.push(reference),
            InnerLink::Unclear => return Err(ambiguous_link(reference)),
        }
    }
    if let Some(reference) = narrowed_references(&sources, &mut links, &scan)?.first() {
        return Err(invalid(format!(
            "Entity {} links to {}, which also reaches an object that keeps its name. Give the path nodes and trains a name of their own first",
            reference.source, reference.target
        )));
    }
    let renamed = planned_names(document, tx, catalog, &names, &scan)?;
    let copies = edit::duplicate(tx, ids, offset)?;
    let mapping = ids
        .iter()
        .zip(&copies)
        .filter_map(|pair| match pair {
            (ObjectId::Entity(source), ObjectId::Entity(copy)) => Some((*source, *copy)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    rename_copies(tx, &names, Some(&renamed), &internal, &mapping)?;
    Ok(copies)
}

fn rename_copies(
    tx: &mut Transaction,
    names: &SourceNames,
    renamed: Option<&PlannedNames>,
    internal: &[&references::Reference],
    mapping: &BTreeMap<u32, u32>,
) -> std::result::Result<Vec<Name>, EditError> {
    let copy_of = |source: u32| {
        mapping
            .get(&source)
            .copied()
            .ok_or_else(|| invalid("Copied entity no longer matches its original source"))
    };
    let mut result = Vec::new();
    for (key, members) in names {
        for (source, before) in members {
            let after = renamed.map_or_else(
                || before.clone(),
                |renamed| renamed[key].spelled_like(before),
            );
            let copy = copy_of(*source)?;
            let entity = tx.entity_mut(copy)?;
            let (_, name) = entity
                .properties
                .0
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case("targetname"))
                .ok_or_else(|| invalid("Copied name is missing"))?;
            name.clone_from(&after);
            result.push(Name {
                source: *source,
                copy,
                before: before.clone(),
                after,
            });
        }
    }
    let Some(renamed) = renamed else {
        return Ok(result);
    };
    for reference in internal.iter().rev() {
        let entity = tx.entity_mut(copy_of(reference.source)?)?;
        let value = copied_reference(entity, reference)?;
        if value.get(reference.span.clone()) != Some(reference.target.as_str()) {
            return Err(invalid("Copied reference span changed"));
        }
        value.replace_range(
            reference.span.clone(),
            &renamed[&reference.target.to_ascii_lowercase()].spelled_like(&reference.target),
        );
    }
    Ok(result)
}

pub(crate) fn planned_names(
    source: &Document,
    destination: &Transaction,
    catalog: &Catalog,
    names: &SourceNames,
    scan: &[references::Reference],
) -> std::result::Result<PlannedNames, EditError> {
    policies::own_path_names(source, names)?;
    policies::planned_names_with(
        source,
        destination,
        catalog,
        names,
        scan,
        1,
        &Policies::default(),
    )?
    .pop()
    .ok_or_else(|| invalid("The copies have no planned names"))
}

pub(crate) fn copied_reference<'a>(
    entity: &'a mut source_formats::vmf::Entity,
    reference: &references::Reference,
) -> std::result::Result<&'a mut String, EditError> {
    let value = match &reference.location {
        references::Location::Property { index, key } => entity
            .properties
            .0
            .get_mut(*index)
            .filter(|(name, _)| name == key)
            .map(|(_, value)| value),
        references::Location::Connection { index, output, .. } => entity
            .connections
            .as_mut()
            .and_then(|connections| connections.get_mut(*index))
            .filter(|connection| &connection.output == output)
            .map(|connection| &mut connection.value),
    };
    value.ok_or_else(|| invalid("Copied entity reference no longer matches its source"))
}

fn validate_placements(
    document: &Document,
    ids: &[ObjectId],
    plan: &Plan,
    catalog: &Catalog,
) -> std::result::Result<Vec<Vec<(u32, f32)>>, EditError> {
    if plan.placements.is_empty() || plan.placements.len() > MAX_COPIES as usize {
        return Err(invalid("Use 1–64 additional placements"));
    }
    plan.policies.validate(plan.placements.len() as u32)?;
    plan.placements
        .iter()
        .map(|placement| {
            placement.validate()?;
            let mut scales = Vec::new();
            if placement.scale != DVec3::ONE
                || placement.rotation.map(|angle| angle.rem_euclid(360.0)) != DVec3::ZERO
            {
                for id in ids {
                    match *id {
                        ObjectId::Solid(id) => {
                            let solid = document
                                .solid(id)
                                .ok_or(EditError::NotFound(ObjectId::Solid(id)))?;
                            crate::transfer::placement_solid(solid)?;
                        }
                        ObjectId::Entity(id) => {
                            let entity = document
                                .entity(id)
                                .ok_or(EditError::NotFound(ObjectId::Entity(id)))?;
                            if let Some(scale) = crate::transfer::placement_entity_scale(
                                entity,
                                catalog,
                                placement.scale,
                            )? {
                                scales.push((id, scale));
                            }
                        }
                    }
                }
            }
            Ok(scales)
        })
        .collect()
}

pub fn create(
    tx: &mut Transaction,
    ids: &[ObjectId],
    options: Options,
    catalog: &Catalog,
) -> std::result::Result<Result, EditError> {
    create_plan(
        tx,
        ids,
        &Plan::array(options, Policies::default())?,
        catalog,
    )
}

pub fn create_plan(
    tx: &mut Transaction,
    ids: &[ObjectId],
    plan: &Plan,
    catalog: &Catalog,
) -> std::result::Result<Result, EditError> {
    create_plan_with_limit(tx, ids, plan, catalog, MAX_SOURCES)
}

pub(crate) fn create_linked_path(
    tx: &mut Transaction,
    ids: &[ObjectId],
    placement: Placement,
    policies: Policies,
    catalog: &Catalog,
) -> std::result::Result<Result, EditError> {
    unique_source_names(tx.document(), ids)?;
    create_plan_with_limit(
        tx,
        ids,
        &Plan {
            placements: vec![placement],
            policies,
        },
        catalog,
        crate::linked_path::MAX_POINTS + 2,
    )
}

fn create_plan_with_limit(
    tx: &mut Transaction,
    ids: &[ObjectId],
    plan: &Plan,
    catalog: &Catalog,
    max_sources: usize,
) -> std::result::Result<Result, EditError> {
    if plan.placements.is_empty() || plan.placements.len() > MAX_COPIES as usize {
        return Err(invalid("Use 1–64 additional placements"));
    }
    let count = plan.placements.len() as u32;
    validate_sources_with_limit(tx.document(), ids, count, catalog, max_sources)?;
    let model_scales = validate_placements(tx.document(), ids, plan, catalog)?;
    let names = source_names(tx.document(), ids)?;
    let in_instances = tx.recipients_in_instances();
    let others = Others::in_instances(in_instances);
    let scan = references::scan_beside(tx.document(), &others, catalog);
    let sources = ids
        .iter()
        .filter_map(|id| match id {
            ObjectId::Entity(id) => Some(*id),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    validate_opaque_links(tx.document(), &sources, &names)?;
    let keeps_names = plan.policies.naming.style == NameStyle::Same;
    let keeps_targets = keeps_names || plan.policies.internal == InternalReferences::KeepOriginal;
    let rejects_outside = plan.policies.external == ExternalReferences::Reject;
    let mut links = InnerLinks::new(tx.document(), tx.document(), catalog, &names, in_instances)?;
    let mut internal = Vec::new();
    for reference in &scan {
        if !sources.contains(&reference.source) {
            continue;
        }
        let Found {
            link,
            leads_outside,
        } = links.inspect(reference)?;
        let keeps_text = keeps_targets && !reference.declared;
        if link == InnerLink::Unclear && !keeps_text {
            return Err(ambiguous_link(reference));
        }
        if rejects_outside && reference.read_as_name && !reference.is_resolved_in_game() {
            if link == InnerLink::None {
                return Err(invalid(format!(
                    "Entity {} has an external or unresolved reference to {}; external references are rejected by this placement policy",
                    reference.source, reference.target
                )));
            }
            if leads_outside {
                return Err(invalid(format!(
                    "Entity {} also links to an entity named {} outside the selection; external references are rejected by this placement policy",
                    reference.source, reference.target
                )));
            }
        }
        if link == InnerLink::Exact && !keeps_targets {
            internal.push(reference);
        }
    }
    let narrowed = narrowed_references(&sources, &mut links, &scan)?;
    let narrowed_references = if keeps_targets { 0 } else { narrowed.len() };
    policies::own_path_names(tx.document(), &names)?;
    let batches = policies::planned_names_with(
        tx.document(),
        tx,
        catalog,
        &names,
        &scan,
        count,
        &plan.policies,
    )?;
    let mut copies = Vec::with_capacity(count as usize);
    for (offset, ((batch, placement), scales)) in batches
        .iter()
        .zip(&plan.placements)
        .zip(model_scales)
        .enumerate()
    {
        let index = offset as u32 + 1;
        let objects = edit::duplicate(tx, ids, DVec3::ZERO)?;
        if objects.len() != ids.len() {
            return Err(invalid(
                "Placement copies no longer match their source objects",
            ));
        }
        let source_mapping = ids
            .iter()
            .copied()
            .zip(objects.iter().copied())
            .collect::<Vec<_>>();
        let mut mapping = BTreeMap::new();
        for (source, copy) in &source_mapping {
            match (*source, *copy) {
                (ObjectId::Entity(source), ObjectId::Entity(copy)) => {
                    mapping.insert(source, copy);
                }
                (ObjectId::Solid(_), ObjectId::Solid(_)) => {}
                _ => {
                    return Err(invalid(
                        "Placement copied object kind differs from its source",
                    ));
                }
            }
        }
        let mapped_entity = |source: u32| {
            mapping
                .get(&source)
                .copied()
                .ok_or_else(|| invalid("Copied entity no longer matches its original source"))
        };
        let renamed = rename_copies(
            tx,
            &names,
            (!keeps_names).then_some(batch),
            &internal,
            &mapping,
        )?;
        edit::transform(tx, &objects, placement.transform())?;
        for (source, scale) in scales {
            tx.entity_mut(mapped_entity(source)?)?
                .properties
                .set("modelscale", scale.to_string());
        }
        for id in &objects {
            let (mins, maxs) = crate::query::bounds_of(tx.document(), &[*id])
                .ok_or_else(|| invalid("A placement copy has no finite bounds"))?;
            if !mins.is_finite()
                || !maxs.is_finite()
                || mins.abs().max(maxs.abs()).max_element() > crate::primitive::MAX_COORDINATE
            {
                return Err(invalid("A placement copy exceeds ±65536 world units"));
            }
        }
        copies.push(Copy {
            index,
            placement: *placement,
            mapping: source_mapping,
            objects,
            names: renamed,
            remapped_references: internal.len(),
        });
    }
    tx.reconcile_instance_order()?;
    Ok(Result {
        copies,
        narrowed_references,
    })
}
