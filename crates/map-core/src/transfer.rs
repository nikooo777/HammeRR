use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

use glam::DVec3;
use source_formats::{
    fgd::Catalog,
    keyvalues::{self, Node},
    vmf::{Entity, Properties, Solid, Vmf},
};

use crate::references::{InstanceRecipient, NameIndex, Others, Recipient, Work};
use crate::{
    Document, EditError, ObjectId, Transaction,
    context::{Metadata, Scope},
    edit,
    free_partition_metadata::transfer as free_partition_transfer,
    groups, instance_order, light,
    metadata::InputBudget,
    partition_metadata::transfer as partition_transfer,
    references,
    repeat::{self, InnerLink},
};

pub const MAX_BYTES: usize = crate::metadata::MAX_BYTES;
pub const MAX_DEPTH: usize = crate::metadata::MAX_DEPTH;
pub const MAX_NODES: usize = crate::metadata::MAX_NODES;
pub const MAX_GROUPS: usize = 256;
const KEY: &str = "hammerr_transfer";
const MAX_REACHED: usize = 1 << 20;
const LINKS_KEY: &str = "hammerr_transfer_links";
const NARROWED: &str = "narrowed_references";

mod placement;
pub(crate) use placement::{placement_entity_scale, placement_solid};

#[derive(Clone, Debug)]
pub struct Payload {
    document: Document,
    ids: Vec<ObjectId>,
    text: String,
    narrowed_references: usize,
    /// These links also led to something that was not copied. Unknown for text
    /// from another program.
    led_outside: Option<HashSet<(u32, references::Location)>>,
    entity_places: BTreeMap<u32, usize>,
    instance_order: Option<Arc<instance_order::Ordering>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub offset: DVec3,
    pub rotation: DVec3,
    pub scale: DVec3,
    pub pivot: Option<DVec3>,
    pub texture_lock: bool,
    pub keep_external: bool,
    pub restore_names: bool,
}

#[derive(Clone, Copy)]
struct Reachable {
    id: u32,
    hidden: bool,
    in_instance: bool,
    recipient: Recipient,
    place: repeat::Place,
}

/// Everything in a map that links of pasted objects can find.
struct Outside<'a> {
    names: NameIndex<'a, Reachable>,
    classes: NameIndex<'a, Reachable>,
    work: Work,
}

impl<'a> Outside<'a> {
    fn new(
        destination: &'a Document,
        in_instances: &'a [InstanceRecipient],
    ) -> std::result::Result<Self, EditError> {
        let places = repeat::Places::new(destination)?;
        let own = destination.vmf().entities.iter().map(|entity| {
            let hidden = light::is_left_out(entity);
            let found = Reachable {
                id: entity.id,
                hidden,
                in_instance: false,
                recipient: Recipient::of(entity),
                place: places.own(entity),
            };
            let class = light::own_class_in_game(entity).filter(|_| !hidden);
            (entity.properties.get("targetname"), class, found)
        });
        let children = in_instances.iter().enumerate().map(|(order, child)| {
            let found = Reachable {
                id: child.entity,
                hidden: false,
                in_instance: true,
                recipient: child.recipient,
                place: places.in_instance(order, child),
            };
            (
                Some(child.name.as_str()),
                child.class_in_game.as_deref(),
                found,
            )
        });
        let all = own.chain(children).collect::<Vec<_>>();
        let names = all
            .iter()
            .filter_map(|(name, _, found)| Some(((*name)?, *found)));
        let classes = all
            .iter()
            .filter_map(|(_, class, found)| Some(((*class)?, *found)));
        Ok(Self {
            names: names.collect(),
            classes: classes.collect(),
            work: Work::new(),
        })
    }

    /// Hidden entities count only if the link would find nothing else.
    fn reached(
        &mut self,
        reference: &references::Reference,
        with_classes: bool,
    ) -> std::result::Result<Vec<Reachable>, String> {
        let mut reached = reached_in(&self.names, reference, &mut self.work)?;
        if with_classes && reached.iter().all(|entity| entity.hidden) {
            let by_class = reached_in(&self.classes, reference, &mut self.work)?;
            if !by_class.is_empty() {
                reached = by_class;
            }
        }
        if reached.iter().all(|entity| entity.hidden) {
            return Ok(reached);
        }
        reached.retain(|entity| !entity.hidden);
        if reference.picks_one() && reference.lookup == references::Lookup::Game {
            let first = reached.iter().map(|entity| entity.place).min();
            reached.retain(|entity| Some(entity.place) == first);
        }
        Ok(reached)
    }
}

fn reached_in(
    index: &NameIndex<'_, Reachable>,
    reference: &references::Reference,
    work: &mut Work,
) -> std::result::Result<Vec<Reachable>, String> {
    let holders = reference.holders_in(index, work)?.into_iter();
    let usable = holders.filter(|entity| reference.accepts(entity.recipient));
    Ok(usable.copied().collect())
}

impl Default for Options {
    fn default() -> Self {
        Self {
            offset: DVec3::ZERO,
            rotation: DVec3::ZERO,
            scale: DVec3::ONE,
            pivot: None,
            texture_lock: true,
            keep_external: false,
            restore_names: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct External {
    pub source: u32,
    pub target: String,
    pub location: String,
    pub matches: Arc<[u32]>,
    pub matches_in_instances: usize,
    pub with_cut_name: bool,
}

#[derive(Clone, Debug)]
pub struct Result {
    pub visgroups: Vec<(u32, u32)>,
    pub objects: Vec<ObjectId>,
    pub mapping: Vec<(ObjectId, ObjectId)>,
    pub sides: Vec<(u32, u32)>,
    pub groups: Vec<(u32, u32)>,
    pub names: Vec<repeat::Name>,
    pub remapped_references: usize,
    pub external: Vec<External>,
}

impl PartialEq for Result {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            visgroups,
            objects,
            mapping,
            sides,
            groups,
            names,
            remapped_references,
            external,
        } = self;
        *visgroups == other.visgroups
            && *objects == other.objects
            && *mapping == other.mapping
            && *sides == other.sides
            && *groups == other.groups
            && *names == other.names
            && *remapped_references == other.remapped_references
            && same_links(external, &other.external)
    }
}

fn same_links(left: &[External], right: &[External]) -> bool {
    let mut equal_lists = BTreeSet::new();
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            let External {
                source,
                target,
                location,
                matches,
                matches_in_instances,
                with_cut_name,
            } = left;
            let lists = (matches.as_ptr(), right.matches.as_ptr());
            *source == right.source
                && *target == right.target
                && *location == right.location
                && *with_cut_name == right.with_cut_name
                && *matches_in_instances == right.matches_in_instances
                && matches.len() == right.matches.len()
                && (equal_lists.contains(&lists)
                    || *matches == right.matches && equal_lists.insert(lists))
        })
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

impl InputBudget {
    fn solid(&mut self, solid: &Solid) -> std::result::Result<(), EditError> {
        self.editor(solid.editor.as_ref())?;
        if solid.sides.len() > 256 {
            return Err(invalid("Transfer supports at most 256 sides per brush"));
        }
        self.properties(&solid.extra_properties)?;
        self.nodes(&solid.extra)?;
        for side in &solid.sides {
            self.text("material", &side.material)?;
            self.properties(&side.extra_properties)?;
            self.nodes(&side.extra)?;
            if let Some(displacement) = &side.displacement {
                if !(2..=4).contains(&displacement.power) {
                    return Err(invalid("Transferred terrain must use power 2, 3 or 4"));
                }
                self.properties(&displacement.extra_properties)?;
                self.nodes(&displacement.extra)?;
            }
        }
        Ok(())
    }
}

fn add_ancestors(
    graph: &groups::Graph,
    mut group: Option<u32>,
    included: &mut BTreeSet<u32>,
) -> std::result::Result<(), EditError> {
    let mut depth = 0;
    while let Some(id) = group {
        depth += 1;
        if depth > MAX_DEPTH {
            return Err(invalid("Copied groups exceed 64 levels"));
        }
        included.insert(id);
        if included.len() > MAX_GROUPS {
            return Err(invalid("Transfer supports at most 256 groups"));
        }
        group = *graph
            .parents
            .get(&id)
            .ok_or_else(|| invalid(format!("Missing copied group {id}")))?;
    }
    Ok(())
}

fn stored_narrowed_references(nodes: &[Node]) -> Option<usize> {
    let mut notes = nodes.iter().filter(|node| node.key == LINKS_KEY);
    let Some(note) = notes.next() else {
        return Some(0);
    };
    if notes.next().is_some() {
        return None;
    }
    let [count] = note.children()? else {
        return None;
    };
    (count.key == NARROWED)
        .then(|| count.as_str()?.parse::<u32>().ok())
        .flatten()
        .map(|count| count as usize)
}

impl Payload {
    pub fn capture(
        source: &Document,
        ids: &[ObjectId],
        catalog: &Catalog,
        in_instances: &[InstanceRecipient],
    ) -> std::result::Result<Self, EditError> {
        Self::capture_with(source, ids, catalog, None, in_instances)
    }

    pub fn capture_for_reuse(
        source: &Document,
        ids: &[ObjectId],
        catalog: &Catalog,
    ) -> std::result::Result<Self, EditError> {
        Self::capture_with(source, ids, catalog, Some(0), &[])
    }

    fn capture_with(
        source: &Document,
        ids: &[ObjectId],
        catalog: &Catalog,
        known_narrowed: Option<usize>,
        in_instances: &[InstanceRecipient],
    ) -> std::result::Result<Self, EditError> {
        repeat::validate(
            source,
            ids,
            repeat::Options {
                count: 1,
                translation: DVec3::X,
                rotation: DVec3::ZERO,
                scale: DVec3::ONE,
                pivot: DVec3::ZERO,
                basis: glam::DMat3::IDENTITY,
                texture_lock: true,
            },
            catalog,
        )?;
        let graph = groups::Graph::read(source)?;
        let layer_graph = crate::layers::Graph::read(source)?;
        let mut budget = InputBudget::default();
        let mut included = BTreeSet::new();
        let mut objects = BTreeSet::new();
        for &id in ids {
            objects.insert(id);
            let editor = match id {
                ObjectId::Solid(id) => {
                    let solid = source
                        .solid(id)
                        .ok_or(EditError::NotFound(ObjectId::Solid(id)))?;
                    budget.solid(solid)?;
                    solid.editor.as_ref()
                }
                ObjectId::Entity(id) => {
                    let entity = source
                        .entity(id)
                        .ok_or(EditError::NotFound(ObjectId::Entity(id)))?;
                    budget.editor(entity.editor.as_ref())?;
                    budget.properties(&entity.properties)?;
                    budget.nodes(&entity.extra)?;
                    for connection in entity.connections.iter().flatten() {
                        budget.text(&connection.output, &connection.value)?;
                    }
                    for solid in &entity.solids {
                        budget.solid(solid)?;
                        objects.insert(ObjectId::Solid(solid.id));
                        add_ancestors(
                            &graph,
                            groups::parent(solid.editor.as_ref())?,
                            &mut included,
                        )?;
                    }
                    entity.editor.as_ref()
                }
            };
            add_ancestors(&graph, groups::parent(editor)?, &mut included)?;
        }
        let solids = objects
            .iter()
            .filter_map(|id| match id {
                ObjectId::Solid(id) => Some(*id),
                ObjectId::Entity(_) => None,
            })
            .collect();
        let partitions = partition_transfer::capture(source, &solids)?;
        let free_partitions = free_partition_transfer::capture(source, &solids)?;
        let names = repeat::source_names(source, ids)?;
        let entities = ids
            .iter()
            .filter_map(|id| {
                if let ObjectId::Entity(id) = id {
                    Some(*id)
                } else {
                    None
                }
            })
            .collect();
        repeat::validate_opaque_links(source, &entities, &names)?;
        let others = Others::in_instances(in_instances);
        let scan = references::scan_beside(source, &others, catalog);
        let mut links = repeat::InnerLinks::new(source, source, catalog, &names, in_instances)?;
        let led_outside = if known_narrowed.is_none() {
            let narrowed = repeat::narrowed_references(&entities, &mut links, &scan)?.into_iter();
            Some(
                narrowed
                    .map(|reference| (reference.source, reference.location.clone()))
                    .collect::<HashSet<_>>(),
            )
        } else {
            None
        };
        let narrowed_references = known_narrowed
            .or(led_outside.as_ref().map(HashSet::len))
            .unwrap_or_default();
        for reference in scan
            .iter()
            .filter(|reference| entities.contains(&reference.source))
        {
            if links.find(reference)? == InnerLink::Unclear {
                return Err(invalid(format!(
                    "Entity {} has an uncertain internal reference to {}",
                    reference.source, reference.target
                )));
            }
        }
        let layer_ids = objects
            .iter()
            .flat_map(|id| layer_graph.memberships[id].layers.iter().copied())
            .collect::<BTreeSet<_>>();
        let layer_ids = layer_graph.ancestors(&layer_ids);
        if layer_ids.len() > MAX_GROUPS {
            return Err(invalid("Transfer supports at most 256 native layers"));
        }
        let mut native = source.vmf().visgroups.iter().flatten().collect::<Vec<_>>();
        while let Some(layer) = native.pop() {
            if layer_ids.contains(&layer.id) {
                budget.text("layer name", &layer.name)?;
                budget.properties(&layer.extra_properties)?;
                budget.nodes(&layer.extra)?;
            }
            native.extend(&layer.children);
        }
        let mut vmf = Document::empty().vmf().clone();
        vmf.visgroups = Some(crate::layers::subset(
            source.vmf().visgroups.as_deref().unwrap_or_default(),
            &layer_ids,
        ));
        vmf.world.id = source.vmf().world.id;
        vmf.world.solids = source
            .vmf()
            .world
            .solids
            .iter()
            .filter(|solid| objects.contains(&ObjectId::Solid(solid.id)))
            .cloned()
            .collect();
        vmf.entities = instance_order::compiled_entities(source)?
            .into_iter()
            .filter(|entity| entities.contains(&entity.id))
            .cloned()
            .collect();
        for group in source
            .vmf()
            .world
            .groups
            .iter()
            .filter(|group| included.contains(&group.id))
        {
            budget.editor(group.editor.as_ref())?;
            budget.properties(&group.extra_properties)?;
            budget.nodes(&group.extra)?;
            vmf.world.groups.push(group.clone());
        }
        let mut metadata = Metadata::default();
        for (scope, note) in &source.context()?.notes {
            if let Scope::Object(id) = scope
                && objects.contains(id)
            {
                budget.nodes(&note.extra)?;
                metadata.notes.insert(*scope, note.clone());
            }
        }
        if !metadata.notes.is_empty() {
            vmf.extra.push(metadata.to_node());
        }
        vmf.extra
            .push(Node::block(KEY, vec![Node::string("version", "1")]));
        if narrowed_references > 0 {
            vmf.extra.push(Node::block(
                LINKS_KEY,
                vec![Node::string(NARROWED, narrowed_references.to_string())],
            ));
        }
        let mut document = Document::try_new(vmf)?;
        document.edit("capture partition intents", |tx| {
            partitions.write(tx)?;
            free_partitions.write(tx)
        })?;
        let text = document
            .vmf()
            .try_write(&keyvalues::WriteOptions::default())
            .map_err(|error| invalid(error.to_string()))?;
        if text.len() > MAX_BYTES {
            return Err(invalid("Clipboard payload exceeds 8 MiB"));
        }
        keyvalues::parse_bounded(&text, MAX_DEPTH, MAX_NODES)
            .map_err(|error| invalid(error.to_string()))?;
        let ids = document.objects().collect();
        let payload = Self {
            document,
            ids,
            text,
            narrowed_references,
            led_outside,
            entity_places: source
                .vmf()
                .entities
                .iter()
                .enumerate()
                .filter(|(_, entity)| entities.contains(&entity.id))
                .map(|(place, entity)| (entity.id, place))
                .collect(),
            instance_order: source.instance_order()?.cloned().map(Arc::new),
        };
        let mut probe = Document::empty();
        probe.edit("validate clipboard", |tx| {
            paste(
                tx,
                &payload,
                Options {
                    keep_external: true,
                    ..Default::default()
                },
                catalog,
            )
        })?;
        Ok(payload)
    }

    pub fn decode(text: &str, catalog: &Catalog) -> std::result::Result<Self, EditError> {
        if text.len() > MAX_BYTES {
            return Err(invalid("Clipboard payload exceeds 8 MiB"));
        }
        let nodes = keyvalues::parse_bounded(text, MAX_DEPTH, MAX_NODES)
            .map_err(|error| invalid(error.to_string()))?;
        let markers = nodes
            .iter()
            .filter(|node| node.key == KEY)
            .collect::<Vec<_>>();
        let supported = match markers.as_slice() {
            [] => true,
            [marker] => marker.children() == Some(&[Node::string("version", "1")][..]),
            _ => false,
        };
        let narrowed_references = stored_narrowed_references(&nodes)
            .filter(|_| supported)
            .ok_or_else(|| invalid("Unsupported or malformed clipboard payload version"))?;
        let vmf = Vmf::from_nodes(&nodes).map_err(|error| invalid(error.to_string()))?;
        let source = Document::try_new(vmf)?;
        let ids = source
            .vmf()
            .world
            .solids
            .iter()
            .map(|solid| ObjectId::Solid(solid.id))
            .chain(
                source
                    .vmf()
                    .entities
                    .iter()
                    .map(|entity| ObjectId::Entity(entity.id)),
            )
            .collect::<Vec<_>>();
        Self::capture_with(&source, &ids, catalog, Some(narrowed_references), &[])
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn document(&self) -> &Document {
        &self.document
    }
    pub fn ids(&self) -> &[ObjectId] {
        &self.ids
    }
    pub fn narrowed_references(&self) -> usize {
        self.narrowed_references
    }

    fn references(
        &self,
        catalog: &Catalog,
        destination: &Document,
        in_instances: &[InstanceRecipient],
        restore_names: bool,
    ) -> std::result::Result<(Vec<references::Reference>, Vec<External>), EditError> {
        let names = repeat::source_names(&self.document, &self.ids)?;
        let mut links = repeat::InnerLinks::new(&self.document, destination, catalog, &names, &[])?;
        let mut outside = Outside::new(destination, in_instances)?;
        let mut known = BTreeMap::new();
        let mut total = 0;
        let mut internal = Vec::new();
        let mut external = Vec::new();
        let others = Others::at_destination(destination, in_instances, restore_names);
        for reference in references::scan_beside(&self.document, &others, catalog) {
            let link = links.find(&reference)?;
            if link == InnerLink::Unclear {
                return Err(invalid(format!(
                    "Entity {} has an uncertain or wildcard internal reference to {}",
                    reference.source, reference.target
                )));
            }
            let mut reached_outside = |with_classes: bool| {
                let key = (
                    reference.target.clone(),
                    reference.read_as_name,
                    reference.lookup,
                    reference.picks_one(),
                    with_classes,
                );
                if let Some((found, found_in_instances)) = known.get(&key) {
                    return Ok((Arc::clone(found), *found_in_instances));
                }
                let found = outside.reached(&reference, with_classes);
                let (in_instances, own) = found
                    .map_err(repeat::too_many_links)?
                    .into_iter()
                    .partition::<Vec<_>, _>(|entity| entity.in_instance);
                total += own.len() + in_instances.len();
                if total > MAX_REACHED {
                    return Err(invalid(
                        "The links of these objects reach too many objects in this map. Copy fewer objects at once",
                    ));
                }
                let mut own = own.into_iter().map(|entity| entity.id).collect::<Vec<_>>();
                own.sort_unstable();
                let own = Arc::<[u32]>::from(own);
                known.insert(key, (Arc::clone(&own), in_instances.len()));
                Ok((own, in_instances.len()))
            };
            let leads_outside = |(matches, matches_in_instances), with_cut_name| External {
                source: reference.source,
                target: reference.target.clone(),
                location: format!("{:?}", reference.location),
                matches,
                matches_in_instances,
                with_cut_name,
            };
            if link == InnerLink::Exact {
                if restore_names && self.may_have_led_outside(&reference) {
                    let reached = reached_outside(false)?;
                    if !reached.0.is_empty() || reached.1 > 0 {
                        external.push(leads_outside(reached, true));
                    }
                }
                internal.push(reference);
            } else if reference.read_as_name && !reference.is_resolved_in_game() {
                if reference.declared && !reference.certain {
                    return Err(invalid(format!(
                        "Entity {} has an uncertain declared reference to {}",
                        reference.source, reference.target
                    )));
                }
                let reached = reached_outside(reference.finds_classes)?;
                external.push(leads_outside(reached, false));
            }
        }
        Ok((internal, external))
    }

    fn may_have_led_outside(&self, reference: &references::Reference) -> bool {
        let link = || (reference.source, reference.location.clone());
        let known = self.led_outside.as_ref();
        known.is_none_or(|links| links.contains(&link()))
    }

    pub fn external(
        &self,
        catalog: &Catalog,
        destination: &Document,
        in_instances: &[InstanceRecipient],
        restore_names: bool,
    ) -> std::result::Result<Vec<External>, EditError> {
        self.references(catalog, destination, in_instances, restore_names)
            .map(|(_, external)| external)
    }
}

fn fresh_object(
    tx: &mut Transaction,
    excluded: &BTreeSet<u32>,
) -> std::result::Result<u32, EditError> {
    loop {
        let id = tx.new_object_id()?;
        if !excluded.contains(&id) {
            return Ok(id);
        }
    }
}

fn fresh_side(
    tx: &mut Transaction,
    excluded: &BTreeSet<u32>,
) -> std::result::Result<u32, EditError> {
    loop {
        let id = tx.new_side_id()?;
        if !excluded.contains(&id) {
            return Ok(id);
        }
    }
}

fn remap_group(
    editor: &mut Option<Properties>,
    mapping: &BTreeMap<u32, u32>,
    visgroups: &BTreeMap<u32, u32>,
) -> std::result::Result<(), EditError> {
    if let Some(id) = groups::parent(editor.as_ref())? {
        editor
            .as_mut()
            .unwrap()
            .set("groupid", mapping[&id].to_string());
    }
    let ids = crate::layers::memberships(editor.as_ref())?;
    if !ids.is_empty() {
        let editor = editor.as_mut().unwrap();
        editor
            .0
            .retain(|(key, _)| !key.eq_ignore_ascii_case("visgroupid"));
        for id in ids {
            editor
                .0
                .push(("visgroupid".into(), visgroups[&id].to_string()));
        }
    }
    Ok(())
}

fn clone_solid(
    tx: &mut Transaction,
    solid: &mut Solid,
    result: &mut Result,
    excluded_objects: &BTreeSet<u32>,
    excluded_sides: &BTreeSet<u32>,
) -> std::result::Result<(), EditError> {
    let geometry = crate::transform::validated_geometry(solid)?;
    if geometry.mins.abs().max(geometry.maxs.abs()).max_element() > crate::primitive::MAX_COORDINATE
    {
        return Err(invalid(format!(
            "Pasted brush {} geometry exceeds ±65536",
            solid.id
        )));
    }
    let old = solid.id;
    solid.id = fresh_object(tx, excluded_objects)?;
    result
        .mapping
        .push((ObjectId::Solid(old), ObjectId::Solid(solid.id)));
    for side in &mut solid.sides {
        let old = side.id;
        side.id = fresh_side(tx, excluded_sides)?;
        result.sides.push((old, side.id));
    }
    Ok(())
}

pub fn paste(
    tx: &mut Transaction,
    payload: &Payload,
    options: Options,
    catalog: &Catalog,
) -> std::result::Result<Result, EditError> {
    if !options.offset.is_finite()
        || options.offset.abs().max_element() > crate::primitive::MAX_COORDINATE
    {
        return Err(invalid("Paste offset must be finite and within ±65536"));
    }
    for entity in &payload.document().vmf().entities {
        edit::validate_copy_entity(entity, Some(catalog))?;
    }
    let pivot = match options.pivot {
        Some(pivot) => pivot,
        None => {
            let (mins, maxs) = crate::query::bounds_of(payload.document(), payload.ids())
                .ok_or_else(|| invalid("Clipboard objects need finite bounds"))?;
            (mins + maxs) * 0.5
        }
    };
    let prepared = payload.prepared_transform(
        edit::Transform {
            translation: options.offset,
            rotation: options.rotation,
            scale: options.scale,
            pivot,
            texture_lock: options.texture_lock,
            ..Default::default()
        },
        catalog,
    )?;
    let payload = prepared.as_ref().unwrap_or(payload);
    tx.document()
        .vmf()
        .validate_ids()
        .map_err(|error| invalid(error.to_string()))?;
    groups::Graph::read(tx.document())?;
    crate::layers::Graph::read(tx.document())?;
    let (internal, external) = payload.references(
        catalog,
        tx.document(),
        tx.recipients_in_instances(),
        options.restore_names,
    )?;
    if !options.keep_external && !external.is_empty() {
        return Err(invalid(format!(
            "{} outside the copy. Turn on Keep links to objects outside the copy",
            if external.len() == 1 {
                "1 link leads".to_owned()
            } else {
                format!("{} links lead", external.len())
            }
        )));
    }
    let source = payload.document();
    let names = repeat::source_names(source, payload.ids())?;
    let entity_ids = payload
        .ids
        .iter()
        .filter_map(|id| {
            if let ObjectId::Entity(id) = id {
                Some(*id)
            } else {
                None
            }
        })
        .collect();
    repeat::validate_opaque_links(source, &entity_ids, &names)?;
    let in_instances = tx.recipients_in_instances();
    let others = Others::in_instances(in_instances);
    let mut scan = references::scan_beside(tx.document(), &others, catalog);
    let others = Others::at_destination(tx.document(), in_instances, options.restore_names);
    scan.extend(references::scan_beside(source, &others, catalog));
    let renamed = if options.restore_names {
        None
    } else {
        Some(repeat::planned_names(source, tx, catalog, &names, &scan)?)
    };
    let excluded_objects = source.vmf().object_ids().collect::<BTreeSet<_>>();
    let excluded_sides = source.vmf().side_ids().collect::<BTreeSet<_>>();
    let mut result = Result {
        visgroups: Vec::new(),
        objects: Vec::new(),
        mapping: Vec::new(),
        sides: Vec::new(),
        groups: Vec::new(),
        names: Vec::new(),
        remapped_references: internal.len(),
        external,
    };
    let source_layers = crate::layers::Graph::read(source)?;
    let mut layer_mapping = BTreeMap::new();
    for id in source_layers.records.keys() {
        let mut fresh = tx.new_visgroup_id()?;
        while source_layers.records.contains_key(&fresh) {
            fresh = tx.new_visgroup_id()?;
        }
        layer_mapping.insert(*id, fresh);
        result.visgroups.push((*id, fresh));
    }
    if !layer_mapping.is_empty() {
        let mut imported = source.vmf().visgroups.clone().unwrap_or_default();
        crate::layers::remap(&mut imported, &layer_mapping);
        let mut native = tx.document().vmf().visgroups.clone().unwrap_or_default();
        native.extend(imported);
        tx.set_visgroups(Some(native));
    }
    let mut group_mapping = BTreeMap::new();
    for group in &source.vmf().world.groups {
        group_mapping.insert(group.id, fresh_object(tx, &excluded_objects)?);
    }
    for group in &source.vmf().world.groups {
        let mut copy = group.clone();
        copy.id = group_mapping[&group.id];
        remap_group(&mut copy.editor, &group_mapping, &layer_mapping)?;
        result.groups.push((group.id, copy.id));
        tx.groups_mut().push(copy);
    }
    for &id in payload.ids() {
        let copy = match id {
            ObjectId::Solid(id) => {
                let mut solid = source
                    .solid(id)
                    .ok_or(EditError::NotFound(ObjectId::Solid(id)))?
                    .clone();
                clone_solid(
                    tx,
                    &mut solid,
                    &mut result,
                    &excluded_objects,
                    &excluded_sides,
                )?;
                remap_group(&mut solid.editor, &group_mapping, &layer_mapping)?;
                edit::translate_solid(&mut solid, DVec3::ZERO, options.texture_lock)?;
                tx.add_solid(solid)?
            }
            ObjectId::Entity(id) => {
                let mut entity: Entity = source
                    .entity(id)
                    .ok_or(EditError::NotFound(ObjectId::Entity(id)))?
                    .clone();
                entity.id = fresh_object(tx, &excluded_objects)?;
                result
                    .mapping
                    .push((ObjectId::Entity(id), ObjectId::Entity(entity.id)));
                remap_group(&mut entity.editor, &group_mapping, &layer_mapping)?;
                for solid in &mut entity.solids {
                    clone_solid(tx, solid, &mut result, &excluded_objects, &excluded_sides)?;
                    remap_group(&mut solid.editor, &group_mapping, &layer_mapping)?;
                }
                if let Some(before) = entity
                    .properties
                    .get("targetname")
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                {
                    let after = renamed.as_ref().map_or_else(
                        || before.clone(),
                        |names| names[&before.to_ascii_lowercase()].spelled_like(&before),
                    );
                    entity.properties.set("targetname", &after);
                    result.names.push(repeat::Name {
                        source: id,
                        copy: entity.id,
                        before,
                        after,
                    });
                }
                for reference in internal
                    .iter()
                    .rev()
                    .filter(|reference| reference.source == id)
                {
                    let value = repeat::copied_reference(&mut entity, reference)?;
                    if value.get(reference.span.clone()) != Some(reference.target.as_str()) {
                        return Err(invalid("Copied reference span changed"));
                    }
                    if let Some(names) = &renamed {
                        value.replace_range(
                            reference.span.clone(),
                            &names[&reference.target.to_ascii_lowercase()]
                                .spelled_like(&reference.target),
                        );
                    }
                }
                edit::translate_entity(&mut entity, DVec3::ZERO, options.texture_lock)?;
                tx.add_entity(entity)?
            }
        };
        let (mins, maxs) = crate::query::bounds_of(tx.document(), &[copy])
            .ok_or_else(|| invalid("Pasted object has no finite bounds"))?;
        if !mins.is_finite()
            || !maxs.is_finite()
            || mins.abs().max(maxs.abs()).max_element() > crate::primitive::MAX_COORDINATE
        {
            return Err(invalid("Pasted geometry exceeds ±65536"));
        }
        result.objects.push(copy);
    }
    if options.restore_names {
        let places = result
            .mapping
            .iter()
            .filter_map(|(old, new)| match (old, new) {
                (ObjectId::Entity(old), ObjectId::Entity(new)) => {
                    payload.entity_places.get(old).map(|&place| (place, *new))
                }
                _ => None,
            })
            .collect();
        tx.place_entities(&places)?;
        if let Some(order) = &payload.instance_order {
            let new_ids = result.mapping.iter().copied().collect();
            tx.set_instance_order(&order.renumbered(&new_ids))?;
        }
    }
    let solids = result
        .mapping
        .iter()
        .filter_map(|(old, new)| match (old, new) {
            (ObjectId::Solid(old), ObjectId::Solid(new)) => Some((*old, *new)),
            _ => None,
        })
        .collect();
    let sides = result.sides.iter().copied().collect();
    let partitions = partition_transfer::remap(
        source,
        tx.document(),
        &solids,
        &sides,
        edit::Transform::default(),
    )?;
    partition_transfer::merge(tx, &partitions)?;
    let free_partitions = free_partition_transfer::remap(
        source,
        tx.document(),
        &solids,
        &sides,
        edit::Transform::default(),
    )?;
    free_partition_transfer::merge(tx, &free_partitions)?;
    let mut metadata = tx.document().context()?.clone();
    for (old, new) in &result.mapping {
        if let Some(note) = source.context()?.notes.get(&Scope::Object(*old))
            && metadata
                .notes
                .insert(Scope::Object(*new), note.clone())
                .is_some()
        {
            return Err(invalid("Copied context would replace an existing note"));
        }
    }
    tx.set_context(metadata)?;
    tx.reconcile_instance_order()?;
    groups::Graph::read(tx.document())?;
    crate::layers::Graph::read(tx.document())?;
    tx.document()
        .vmf()
        .validate_ids()
        .map_err(|error| invalid(error.to_string()))?;
    Ok(result)
}
