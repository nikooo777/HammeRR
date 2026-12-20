use map_core::{context, groups, layers};
use source_formats::vmf::{Group, Properties, VisGroup};

use super::*;

pub(super) struct Migration {
    observed: Vec<(ObjectId, bool)>,
}

pub(super) fn editor(properties: Option<&Properties>, group: bool) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let mut layers = BTreeSet::new();
    for (key, value) in properties.into_iter().flat_map(Properties::iter) {
        if key.len() > instances::MAX_FIELD_BYTES || value.len() > instances::MAX_FIELD_BYTES {
            return Err("Selected editor metadata exceeds the field limit".into());
        }
        let key = key.to_ascii_lowercase();
        if key == "visgroupid" && !group {
            let id = value
                .parse::<u32>()
                .map_err(|_| "Invalid selected layer ID")?;
            if !layers.insert(id) {
                return Err(format!("Selected editor metadata repeats layer {id}"));
            }
            continue;
        }
        if !seen.insert(key.clone()) {
            return Err(format!("Selected editor metadata repeats {key}"));
        }
        match key.as_str() {
            "color" | "logicalpos" | "groupid" => {}
            "name" if group => {}
            "visgroupshown" | "visgroupautoshown" if value == "1" => {}
            "visgroupshown" | "visgroupautoshown" => {
                return Err("Show selected objects and their groups before extraction".into());
            }
            _ => {
                return Err(format!("Selected editor metadata {key} cannot be migrated"));
            }
        }
    }
    Ok(())
}

impl Migration {
    pub(super) fn prepare(parent: &Document, child: &mut Vmf) -> Result<Self, String> {
        let moved = child
            .solids()
            .map(|solid| ObjectId::Solid(solid.id))
            .chain(
                child
                    .entities
                    .iter()
                    .map(|entity| ObjectId::Entity(entity.id)),
            )
            .collect::<BTreeSet<_>>();
        migrate_groups(parent, child, &moved)?;
        migrate_layers(parent, child, &moved)?;
        let mut notes = context::Metadata::default();
        let mut observed = Vec::new();
        for (&scope, note) in &parent.context().map_err(|error| error.to_string())?.notes {
            if let context::Scope::Object(id) = scope
                && moved.contains(&id)
            {
                let fingerprint = context::object_fingerprint(parent.vmf(), id)
                    .map_err(|error| error.to_string())?;
                observed.push((id, fingerprint == note.observed));
                notes.notes.insert(scope, note.clone());
            }
        }
        context::store(child, &notes)?;
        Ok(Self { observed })
    }

    pub(super) fn localize_notes(&mut self, child: &mut Vmf) -> Result<(), String> {
        if self.observed.is_empty() {
            return Ok(());
        }
        let mut notes = context::Metadata::parse(child)?;
        for (id, was_current) in self.observed.drain(..) {
            let note = notes
                .notes
                .get_mut(&context::Scope::Object(id))
                .ok_or("Selected design note is missing from the extracted child")?;
            let local =
                context::object_fingerprint(child, id).map_err(|error| error.to_string())?;
            if was_current {
                note.observed = local;
            } else if note.observed == local {
                note.observed.clear();
            }
        }
        context::store(child, &notes)
    }

    pub(super) fn bytes(&self, child: &Vmf) -> usize {
        self.observed.capacity() * size_of::<(ObjectId, bool)>()
            + child.world.groups.capacity() * size_of::<Group>()
            + child
                .world
                .groups
                .iter()
                .filter_map(|group| group.editor.as_ref())
                .map(super::admission::properties_bytes)
                .sum::<usize>()
            + child.visgroups.as_ref().map_or(0, layer_bytes)
    }
}

pub(super) fn install(tx: &mut Transaction, child: &Vmf) -> Result<(), EditError> {
    groups::remove_detached(
        tx,
        &child.world.groups.iter().map(|group| group.id).collect(),
    )?;
    layers::remove_detached_roots(
        tx,
        &child
            .visgroups
            .iter()
            .flatten()
            .map(|root| root.id)
            .collect(),
    )
}

fn layer_bytes(layers: &Vec<VisGroup>) -> usize {
    layers.capacity() * size_of::<VisGroup>()
        + layers
            .iter()
            .map(|layer| layer.name.capacity() + layer_bytes(&layer.children))
            .sum::<usize>()
}

fn migrate_groups(
    parent: &Document,
    child: &mut Vmf,
    moved: &BTreeSet<ObjectId>,
) -> Result<(), String> {
    let graph = groups::Graph::read(parent).map_err(|error| error.to_string())?;
    let roots = graph
        .parents
        .keys()
        .map(|&id| {
            graph
                .root(id)
                .map(|root| (id, root))
                .map_err(|error| error.to_string())
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let mut links = graph.objects;
    for solid in parent
        .vmf()
        .entities
        .iter()
        .flat_map(|entity| &entity.solids)
    {
        let group = groups::parent(solid.editor.as_ref()).map_err(|error| error.to_string())?;
        if group.is_some_and(|id| !roots.contains_key(&id)) {
            return Err(format!(
                "Brush {} refers to a missing parent group",
                solid.id
            ));
        }
        links.insert(ObjectId::Solid(solid.id), group);
    }
    let selected_roots = whole_roots(
        links
            .into_iter()
            .filter_map(|(id, group)| group.map(|group| (id, roots[&group]))),
        moved,
        "group",
    )?;
    for group in &parent.vmf().world.groups {
        if selected_roots.contains(&roots[&group.id]) {
            if !group.extra.is_empty() || !group.extra_properties.0.is_empty() {
                return Err(format!("Selected group {} has opaque metadata", group.id));
            }
            editor(group.editor.as_ref(), true)?;
            child.world.groups.push(group.clone());
        }
    }
    Ok(())
}

fn migrate_layers(
    parent: &Document,
    child: &mut Vmf,
    moved: &BTreeSet<ObjectId>,
) -> Result<(), String> {
    let graph = layers::Graph::read(parent).map_err(|error| error.to_string())?;
    let mut ordered = graph.records.values().collect::<Vec<_>>();
    ordered.sort_by_key(|layer| layer.depth);
    let mut roots = BTreeMap::new();
    for layer in ordered {
        roots.insert(layer.id, layer.parent.map_or(layer.id, |id| roots[&id]));
    }
    let selected_roots = whole_roots(
        graph.memberships.iter().flat_map(|(&id, membership)| {
            let roots = &roots;
            membership
                .layers
                .iter()
                .map(move |layer| (id, roots[layer]))
        }),
        moved,
        "layer",
    )?;
    let mut migrated = Vec::new();
    for root in parent.vmf().visgroups.iter().flatten() {
        if selected_roots.contains(&root.id) {
            validate_layer(root)?;
            migrated.push(root.clone());
        }
    }
    child.visgroups = Some(migrated);
    Ok(())
}

fn validate_layer(layer: &VisGroup) -> Result<(), String> {
    if layer.name.len() > instances::MAX_FIELD_BYTES
        || !layer.extra.is_empty()
        || !layer.extra_properties.0.is_empty()
    {
        return Err(format!(
            "Selected layer {} has oversized or opaque metadata",
            layer.id
        ));
    }
    for child in &layer.children {
        validate_layer(child)?;
    }
    Ok(())
}

fn whole_roots(
    links: impl Iterator<Item = (ObjectId, u32)>,
    moved: &BTreeSet<ObjectId>,
    kind: &str,
) -> Result<BTreeSet<u32>, String> {
    let mut selected = BTreeSet::new();
    let mut retained = BTreeSet::new();
    for (id, root) in links {
        if moved.contains(&id) {
            selected.insert(root);
        } else {
            retained.insert(root);
        }
    }
    if let Some(root) = selected.intersection(&retained).next() {
        return Err(format!(
            "Select every member of {kind} tree {root} before extraction; it also contains retained or hidden objects"
        ));
    }
    Ok(selected)
}
