//! An editable map: object lookup, id allocation, and transactions with
//! undo/redo.
//!
//! Every change goes through [`Document::edit`]. A transaction snapshots each
//! object the first time it's touched; committing records before/after
//! states, so undo and redo restore whole objects at their original position
//! in the file.

use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, OnceLock};

use crate::context::{self, Metadata, Scope};
use crate::instance_order::{self, Ordering};
use crate::references::{InstanceRecipient, Reference};
use source_formats::fgd::Catalog;
use source_formats::keyvalues::Node;

use source_formats::vmf::{Entity, Group, Properties, Solid, VisGroup, Vmf, World};

/// Root objects and individual brush identities. Child-brush operations resolve
/// their owning entity; Document root lookup and enumeration stay root-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObjectId {
    Solid(u32),
    Entity(u32),
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Solid(id) => write!(f, "solid {id}"),
            Self::Entity(id) => write!(f, "entity {id}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Object {
    Solid(Solid),
    Entity(Entity),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    NotFound(ObjectId),
    Invalid(String),
    /// A link would lead somewhere else than before.
    Link {
        message: String,
        link: Box<Reference>,
    },
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "{id} does not exist"),
            Self::Invalid(message) | Self::Link { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for EditError {}

/// An object's state and its index in its list (`world.solids` or
/// `entities`); `None` when it doesn't exist.
type State = Option<(usize, Object)>;
type VisGroups = Option<Vec<VisGroup>>;

#[derive(Debug, Clone)]
struct Change {
    id: ObjectId,
    before: State,
    after: State,
}

#[derive(Debug, Clone)]
pub struct Step {
    id: u64,
    previous_id: u64,
    pub label: String,
    changes: Vec<Change>,
    world: Option<(Properties, Properties)>,
    extra: Option<(Vec<Node>, Vec<Node>)>,
    cordon: Option<(Option<Node>, Option<Node>)>,
    groups: Option<(Vec<Group>, Vec<Group>)>,
    visgroups: Option<(VisGroups, VisGroups)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

impl Step {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn object_changes(&self) -> impl Iterator<Item = (ObjectId, ChangeKind)> + '_ {
        self.changes.iter().map(|change| {
            let kind = match (&change.before, &change.after) {
                (None, Some(_)) => ChangeKind::Added,
                (Some(_), None) => ChangeKind::Removed,
                _ => ChangeKind::Modified,
            };
            (change.id, kind)
        })
    }

    pub fn sections(&self) -> impl Iterator<Item = &'static str> {
        [
            (self.world.is_some(), "world properties"),
            (self.extra.is_some(), "map metadata"),
            (self.cordon.is_some(), "cordon"),
            (self.groups.is_some(), "groups"),
            (self.visgroups.is_some(), "visibility groups"),
        ]
        .into_iter()
        .filter_map(|(changed, name)| changed.then_some(name))
    }

    pub fn objects(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.changes.iter().map(|c| c.id)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Content {
    step: u64,
    assets: u64,
}

#[derive(Debug, Clone)]
pub struct Document {
    vmf: Vmf,
    output_catalog: Option<Arc<Catalog>>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    revision: u64,
    content: Content,
    saved_content: Option<Content>,
    next_object_id: u64,
    next_side_id: u64,
    next_visgroup_id: u64,
    context_cache: OnceLock<Result<Metadata, String>>,
    context_fingerprint: OnceLock<String>,
    instance_order_cache: OnceLock<Result<Option<Ordering>, String>>,
}

impl Document {
    pub fn try_new(vmf: Vmf) -> Result<Self, EditError> {
        vmf.validate_ids()
            .map_err(|error| EditError::Invalid(error.to_string()))?;
        instance_order::read(&vmf).map_err(EditError::Invalid)?;
        crate::brush::validate_precise_vmf(&vmf)?;
        Ok(Self::new(vmf))
    }

    pub fn new(mut vmf: Vmf) -> Self {
        let ordering = instance_order::read(&vmf);
        let ordering_roots = match &ordering {
            Ok(Some(ordering)) => ordering.slots.as_slice(),
            Ok(None) | Err(_) => &[],
        };
        let object_max = vmf
            .object_ids()
            .chain(ordering_roots.iter().map(|slot| slot.original_root))
            .max()
            .unwrap_or(0);
        let side_max = vmf.side_ids().max().unwrap_or(0);
        let context = Metadata::parse(&vmf).and_then(|metadata| {
            if ordering.is_ok() && context::has_storage(&vmf) {
                context::store(&mut vmf, &metadata)?;
            }
            Ok(metadata)
        });
        Self {
            context_cache: OnceLock::from(context),
            output_catalog: None,
            context_fingerprint: OnceLock::new(),
            instance_order_cache: OnceLock::from(ordering),
            next_object_id: u64::from(object_max) + 1,
            next_side_id: u64::from(side_max) + 1,
            next_visgroup_id: u64::from(crate::layers::max_id(&vmf)) + 1,
            vmf,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            content: Content::default(),
            saved_content: Some(Content::default()),
        }
    }

    pub fn bind_outputs(&mut self, catalog: Arc<Catalog>) {
        let mut changed = false;
        for entity in &mut self.vmf.entities {
            changed |= entity.bind_outputs(&catalog);
        }
        if changed && self.output_catalog.is_some() {
            self.revision += 1;
        }
        self.output_catalog = Some(catalog);
    }

    /// An empty map, set up the way Hammer creates new CS:S maps.
    pub fn empty() -> Self {
        let props = |pairs: &[(&str, &str)]| {
            Properties(pairs.iter().map(|&(k, v)| (k.into(), v.into())).collect())
        };
        let vmf = Vmf {
            assets: None,
            version_info: Some(props(&[
                ("editorversion", "400"),
                ("editorbuild", "8872"),
                ("mapversion", "0"),
                ("formatversion", "100"),
                ("prefab", "0"),
            ])),
            visgroups: Some(Vec::new()),
            visgroups_extra: Vec::new(),
            view_settings: Some(props(&[
                ("bSnapToGrid", "1"),
                ("bShowGrid", "1"),
                ("bShowLogicalGrid", "0"),
                ("nGridSpacing", "16"),
                ("bShow3DGrid", "0"),
            ])),
            world: World {
                id: 1,
                properties: props(&[
                    ("mapversion", "0"),
                    ("classname", "worldspawn"),
                    ("detailmaterial", "detail/detailsprites"),
                    ("detailvbsp", "detail.vbsp"),
                    ("maxpropscreenwidth", "-1"),
                    ("skyname", "sky_day01_01"),
                ]),
                solids: Vec::new(),
                groups: Vec::new(),
                extra: Vec::new(),
            },
            entities: Vec::new(),
            cameras: None,
            cordon: None,
            extra: Vec::new(),
        };
        Self::new(vmf)
    }

    pub fn vmf(&self) -> &Vmf {
        &self.vmf
    }

    pub fn into_vmf(self) -> Vmf {
        self.vmf
    }

    /// An independent draft with the same identity/revision state and no edit history.
    pub fn preview_snapshot(&self) -> Self {
        let mut snapshot = self.preview_snapshot_uncached();
        snapshot.context_cache = self.context_cache.clone();
        snapshot.context_fingerprint = self.context_fingerprint.clone();
        snapshot.instance_order_cache = self.instance_order_cache.clone();
        snapshot
    }

    pub fn preview_snapshot_uncached(&self) -> Self {
        Self {
            vmf: self.vmf.clone(),
            output_catalog: self.output_catalog.clone(),
            undo: Vec::new(),
            redo: Vec::new(),
            revision: self.revision,
            content: self.content,
            saved_content: self.saved_content,
            next_object_id: self.next_object_id,
            next_side_id: self.next_side_id,
            next_visgroup_id: self.next_visgroup_id,
            context_cache: OnceLock::new(),
            context_fingerprint: OnceLock::new(),
            instance_order_cache: OnceLock::new(),
        }
    }

    /// Only for looking at links: other parts of the map are left out.
    pub(crate) fn with_entities_in_build_order(&self, entities: Vec<Entity>) -> Self {
        let world = World {
            id: self.vmf.world.id,
            properties: self.vmf.world.properties.clone(),
            solids: Vec::new(),
            groups: Vec::new(),
            extra: Vec::new(),
        };
        let vmf = Vmf {
            assets: None,
            version_info: None,
            visgroups: None,
            visgroups_extra: Vec::new(),
            view_settings: None,
            world,
            entities,
            cameras: None,
            cordon: None,
            extra: Vec::new(),
        };
        Self {
            vmf,
            output_catalog: self.output_catalog.clone(),
            undo: Vec::new(),
            redo: Vec::new(),
            revision: self.revision,
            content: self.content,
            saved_content: self.saved_content,
            next_object_id: self.next_object_id,
            next_side_id: self.next_side_id,
            next_visgroup_id: self.next_visgroup_id,
            context_cache: OnceLock::new(),
            context_fingerprint: OnceLock::new(),
            instance_order_cache: OnceLock::from(Ok(None)),
        }
    }

    pub fn context(&self) -> Result<&Metadata, EditError> {
        self.context_cache
            .get_or_init(|| Metadata::parse(&self.vmf))
            .as_ref()
            .map_err(|message| EditError::Invalid(message.clone()))
    }

    pub fn context_map_fingerprint(&self) -> &str {
        self.context_fingerprint
            .get_or_init(|| context::map_fingerprint(&self.vmf))
    }

    pub fn instance_order(&self) -> Result<Option<&Ordering>, EditError> {
        self.instance_order_cache
            .get_or_init(|| instance_order::read(&self.vmf))
            .as_ref()
            .map(Option::as_ref)
            .map_err(|message| EditError::Invalid(message.clone()))
    }

    /// Increases with every change, including undo and redo.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_content != Some(self.content)
    }

    pub fn mark_saved(&mut self) {
        self.saved_content = Some(self.content);
    }

    pub fn mark_unsaved(&mut self) {
        self.saved_content = None;
    }

    pub fn set_map_assets(
        &mut self,
        assets: Option<std::sync::Arc<source_formats::vmf::portable::MapAssets>>,
    ) {
        if self.vmf.assets != assets {
            self.vmf.assets = assets;
            self.revision += 1;
            self.content.assets = self.revision;
        }
    }

    pub fn snapshot_for_save(&self) -> Vmf {
        let mut vmf = self.vmf.clone();
        Self::bump_vmf_version(&mut vmf);
        vmf
    }

    /// Bumps `mapversion` in both places Hammer stores it, as a save does.
    pub fn bump_map_version(&mut self) {
        Self::bump_vmf_version(&mut self.vmf);
    }

    fn bump_vmf_version(vmf: &mut Vmf) {
        let bump = |props: &mut Properties| {
            let next = props
                .get("mapversion")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                .saturating_add(1);
            props.set("mapversion", next.to_string());
        };
        if let Some(info) = &mut vmf.version_info {
            bump(info);
        }
        bump(&mut vmf.world.properties);
    }

    pub fn solid(&self, id: u32) -> Option<&Solid> {
        self.vmf.world.solids.iter().find(|s| s.id == id)
    }

    pub fn entity(&self, id: u32) -> Option<&Entity> {
        self.vmf.entities.iter().find(|e| e.id == id)
    }

    pub fn contains(&self, id: ObjectId) -> bool {
        self.position(id).is_some()
    }

    pub fn objects(&self) -> impl Iterator<Item = ObjectId> + '_ {
        let solids = self.vmf.world.solids.iter().map(|s| ObjectId::Solid(s.id));
        solids.chain(self.vmf.entities.iter().map(|e| ObjectId::Entity(e.id)))
    }

    /// The top-level object owning a brush, given the brush's solid id.
    pub fn owner_of_solid(&self, solid_id: u32) -> Option<ObjectId> {
        if self.solid(solid_id).is_some() {
            return Some(ObjectId::Solid(solid_id));
        }
        self.vmf
            .entities
            .iter()
            .find(|e| e.solids.iter().any(|s| s.id == solid_id))
            .map(|e| ObjectId::Entity(e.id))
    }

    pub fn undo_steps(&self) -> &[Step] {
        &self.undo
    }

    pub fn redo_steps(&self) -> &[Step] {
        &self.redo
    }

    pub fn undo_labels(&self) -> impl Iterator<Item = &str> {
        self.undo.iter().rev().map(|s| s.label.as_str())
    }

    pub fn redo_labels(&self) -> impl Iterator<Item = &str> {
        self.redo.iter().rev().map(|s| s.label.as_str())
    }

    /// Runs `f` as one undoable step. If it fails, every change it made is
    /// rolled back and nothing is recorded.
    pub fn edit<R>(
        &mut self,
        label: impl Into<String>,
        f: impl FnOnce(&mut Transaction) -> Result<R, EditError>,
    ) -> Result<R, EditError> {
        self.edit_with_finalizer(label, f, |_, _| Ok(()))
    }

    /// Runs `finalize` after successful edits and context cleanup, before history
    /// commit. Any error rolls back the document, including allocated IDs.
    /// The finalizer also runs for successful edits that leave no map changes.
    /// Callers needing an Undo step must ensure that edits change the map.
    /// Undo and redo never run the finalizer.
    pub fn edit_with_finalizer<R>(
        &mut self,
        label: impl Into<String>,
        f: impl FnOnce(&mut Transaction) -> Result<R, EditError>,
        finalize: impl FnOnce(&Transaction<'_>, &R) -> Result<(), EditError>,
    ) -> Result<R, EditError> {
        let label = label.into();
        let instance_order = self.instance_order()?.cloned();
        let mut tx = Transaction {
            start_ids: (
                self.next_object_id,
                self.next_side_id,
                self.next_visgroup_id,
            ),
            doc: self,
            touched: Vec::new(),
            precise_mapped: Default::default(),
            removed: HashSet::new(),
            instance_order,
            start_positions: None,
            reserved_object_ids: None,
            reserved_side_ids: None,
            world: None,
            extra: None,
            cordon: None,
            groups: None,
            visgroups: None,
            recipients_in_instances: None,
        };
        let result = f(&mut tx).and_then(|value| {
            tx.reconcile_precise()?;
            tx.remove_deleted_context()?;
            tx.reconcile_instance_order()?;
            finalize(&tx, &value)?;
            Ok(value)
        });
        match result {
            Ok(result) => {
                tx.commit(label);
                Ok(result)
            }
            Err(error) => {
                tx.rollback();
                Err(error)
            }
        }
    }

    /// Returns the undone step.
    pub fn undo(&mut self) -> Option<&Step> {
        let step = self.undo.pop()?;
        if let Some((before, _)) = &step.cordon {
            self.vmf.cordon = before.clone();
        }
        if let Some((before, _)) = &step.visgroups {
            self.vmf.visgroups = before.clone();
        }
        if let Some((before, _)) = &step.groups {
            self.vmf.world.groups = before.clone();
        }
        if let Some((before, _)) = &step.extra {
            self.vmf.extra = before.clone();
            self.context_cache.take();
        }
        self.context_fingerprint.take();
        if let Some((before, after)) = &step.world {
            self.restore_world_properties(before, after);
        }
        self.restore_objects(
            step.changes
                .iter()
                .map(|change| (change.id, change.before.clone())),
        );
        self.revision += 1;
        self.content.step = step.previous_id;
        self.redo.push(step);
        self.redo.last()
    }

    /// Returns the redone step.
    pub fn redo(&mut self) -> Option<&Step> {
        let step = self.redo.pop()?;
        if let Some((_, after)) = &step.cordon {
            self.vmf.cordon = after.clone();
        }
        if let Some((_, after)) = &step.visgroups {
            self.vmf.visgroups = after.clone();
        }
        if let Some((_, after)) = &step.groups {
            self.vmf.world.groups = after.clone();
        }
        if let Some((_, after)) = &step.extra {
            self.vmf.extra = after.clone();
            self.context_cache.take();
        }
        self.context_fingerprint.take();
        if let Some((before, after)) = &step.world {
            self.restore_world_properties(after, before);
        }
        self.restore_objects(
            step.changes
                .iter()
                .map(|change| (change.id, change.after.clone())),
        );
        self.revision += 1;
        self.content.step = step.id;
        self.undo.push(step);
        self.undo.last()
    }

    fn restore_world_properties(&mut self, target: &Properties, previous: &Properties) {
        let mut properties = target.clone();
        // Saves increment mapversion outside the edit history.
        if target.get("mapversion") == previous.get("mapversion")
            && let Some(version) = self.vmf.world.properties.get("mapversion")
        {
            properties.set("mapversion", version);
        }
        self.vmf.world.properties = properties;
        self.context_cache.take();
        self.instance_order_cache.take();
    }

    fn position(&self, id: ObjectId) -> Option<usize> {
        match id {
            ObjectId::Solid(id) => self.vmf.world.solids.iter().position(|s| s.id == id),
            ObjectId::Entity(id) => self.vmf.entities.iter().position(|e| e.id == id),
        }
    }

    fn state(&self, id: ObjectId) -> State {
        let index = self.position(id)?;
        Some(match id {
            ObjectId::Solid(_) => (index, Object::Solid(self.vmf.world.solids[index].clone())),
            ObjectId::Entity(_) => (index, Object::Entity(self.vmf.entities[index].clone())),
        })
    }

    fn take(&mut self, id: ObjectId) -> Option<Object> {
        let index = self.position(id)?;
        Some(match id {
            ObjectId::Solid(_) => Object::Solid(self.vmf.world.solids.remove(index)),
            ObjectId::Entity(_) => Object::Entity(self.vmf.entities.remove(index)),
        })
    }

    fn restore_objects(&mut self, states: impl IntoIterator<Item = (ObjectId, State)>) {
        self.instance_order_cache.take();
        let mut insertions = Vec::new();
        for (id, state) in states {
            self.take(id);
            if let Some(state) = state {
                insertions.push((id, state));
            }
        }
        insertions.sort_by_key(|(_, (index, _))| *index);
        for (id, state) in insertions {
            self.put(id, Some(state));
        }
    }

    fn put(&mut self, id: ObjectId, state: State) {
        self.take(id);
        match state {
            Some((index, Object::Solid(solid))) => {
                let list = &mut self.vmf.world.solids;
                list.insert(index.min(list.len()), solid);
            }
            Some((index, Object::Entity(mut entity))) => {
                if let Some(catalog) = &self.output_catalog {
                    entity.bind_outputs(catalog);
                }
                let list = &mut self.vmf.entities;
                list.insert(index.min(list.len()), entity);
            }
            None => {}
        }
    }
}

/// An entity that links find in another way than before an edit.
#[derive(Debug, Clone, Copy)]
pub struct Newcomer<'a> {
    pub entity: u32,
    pub before: Option<&'a Entity>,
}

fn name_of(entity: &Entity) -> &str {
    entity.properties.get("targetname").unwrap_or_default()
}

impl<'a> Newcomer<'a> {
    pub fn compare(entity: &Entity, before: Option<&'a Entity>) -> Option<Self> {
        let is_named = !name_of(entity).is_empty();
        let is_newcomer = before.map_or(is_named, |before| {
            before.classname() != entity.classname()
                || is_named && name_of(before) != name_of(entity)
        });
        is_newcomer.then_some(Self {
            entity: entity.id,
            before,
        })
    }
}

/// What an edit changes about the names in the built map.
#[derive(Debug, Default)]
pub struct NameChanges<'a> {
    pub newcomers: Vec<Newcomer<'a>>,
    pub shows_a_name_again: bool,
    /// New instances, and instances that can give their entities other names.
    pub instances: HashSet<u32>,
    /// Entities that the edit made.
    pub made: HashSet<u32>,
}

impl NameChanges<'_> {
    pub fn is_empty(&self) -> bool {
        self.newcomers.is_empty() && !self.shows_a_name_again && self.instances.is_empty()
    }
}

/// Whether an instance gives its entities the same names as before.
fn names_alike(before: &Entity, after: &Entity) -> bool {
    let naming = |entity: &Entity| {
        let properties = entity.properties.0.iter();
        let places = |key: &str| {
            ["origin", "angles"]
                .iter()
                .any(|k| key.eq_ignore_ascii_case(k))
        };
        properties
            .filter(|(key, _)| !places(key))
            .cloned()
            .collect::<Vec<_>>()
    };
    before.hidden == after.hidden && naming(before) == naming(after)
}

/// Mutable access to a document during [`Document::edit`].
pub struct Transaction<'a> {
    start_ids: (u64, u64, u64),
    doc: &'a mut Document,
    touched: Vec<(ObjectId, State)>,
    precise_mapped: std::collections::BTreeMap<u32, Vec<(u32, source_formats::vmf::Plane)>>,
    removed: HashSet<ObjectId>,
    instance_order: Option<Ordering>,
    start_positions: Option<std::collections::HashMap<ObjectId, usize>>,
    reserved_object_ids: Option<HashSet<u32>>,
    reserved_side_ids: Option<HashSet<u32>>,
    world: Option<Properties>,
    extra: Option<Vec<Node>>,
    cordon: Option<Option<Node>>,
    groups: Option<Vec<Group>>,
    visgroups: Option<VisGroups>,
    recipients_in_instances: Option<Vec<InstanceRecipient>>,
}

fn reserve_missing_ids(
    references: impl Iterator<Item = u32>,
    next: u64,
    limit: usize,
) -> Result<HashSet<u32>, EditError> {
    let mut ids = HashSet::new();
    for id in references.filter(|id| u64::from(*id) >= next) {
        ids.insert(id);
        if ids.len() > limit {
            return Err(EditError::Invalid(format!(
                "More than {limit} missing IDs are referenced. Repair missing attachments before adding geometry"
            )));
        }
    }
    Ok(ids)
}

impl Transaction<'_> {
    pub(crate) fn record_precise_mapping(&mut self, id: ObjectId) -> Result<(), EditError> {
        let solids = match id {
            ObjectId::Solid(id) => vec![crate::subobject::solid(self.doc, id)?.1],
            ObjectId::Entity(id) => self
                .doc
                .vmf
                .entities
                .iter()
                .find(|entity| entity.id == id)
                .ok_or(EditError::NotFound(ObjectId::Entity(id)))?
                .solids
                .iter()
                .collect(),
        };
        for solid in solids {
            if crate::brush::has_precise_vertices(solid) {
                self.precise_mapped.insert(
                    solid.id,
                    solid
                        .sides
                        .iter()
                        .map(|side| (side.id, side.plane))
                        .collect(),
                );
            }
        }
        Ok(())
    }

    pub(crate) fn set_cordon(&mut self, node: Option<Node>) {
        self.cordon
            .get_or_insert_with(|| self.doc.vmf.cordon.clone());
        self.doc.vmf.cordon = node;
    }

    pub(crate) fn set_visgroups(&mut self, groups: VisGroups) {
        self.doc.context_fingerprint.take();
        self.visgroups
            .get_or_insert_with(|| self.doc.vmf.visgroups.clone());
        self.doc.vmf.visgroups = groups;
        self.doc.next_visgroup_id = self
            .doc
            .next_visgroup_id
            .max(u64::from(crate::layers::max_id(&self.doc.vmf)) + 1);
    }

    pub(crate) fn new_visgroup_id(&mut self) -> Result<u32, EditError> {
        let id = u32::try_from(self.doc.next_visgroup_id)
            .map_err(|_| EditError::Invalid("Native layer IDs are exhausted".into()))?;
        self.doc.next_visgroup_id += 1;
        Ok(id)
    }

    pub(crate) fn groups_mut(&mut self) -> &mut Vec<Group> {
        self.doc.context_fingerprint.take();
        self.groups
            .get_or_insert_with(|| self.doc.vmf.world.groups.clone());
        &mut self.doc.vmf.world.groups
    }

    pub fn world_properties_mut(&mut self) -> &mut Properties {
        self.doc.context_fingerprint.take();
        self.doc.context_cache.take();
        self.doc.instance_order_cache.take();
        self.world
            .get_or_insert_with(|| self.doc.vmf.world.properties.clone());
        &mut self.doc.vmf.world.properties
    }

    pub fn vmf(&self) -> &Vmf {
        &self.doc.vmf
    }

    pub fn document(&self) -> &Document {
        self.doc
    }

    pub fn new_object_id(&mut self) -> Result<u32, EditError> {
        if self.reserved_object_ids.is_none() {
            let vmf = self.vmf();
            self.reserved_object_ids = Some(reserve_missing_ids(
                crate::measurements::reserved_origin_ids(vmf)
                    .into_iter()
                    .chain(crate::partition_metadata::reserved_object_ids(vmf)),
                self.doc.next_object_id,
                source_formats::bsp::MAX_BRUSHES,
            )?);
        }
        let reserved_ids = self.reserved_object_ids.as_ref().unwrap();
        loop {
            let id = u32::try_from(self.doc.next_object_id)
                .map_err(|_| EditError::Invalid("Map object IDs are exhausted".into()))?;
            self.doc.next_object_id += 1;
            let notes = &self.doc.context()?.notes;
            let reserved = notes.contains_key(&Scope::Object(ObjectId::Solid(id)))
                || notes.contains_key(&Scope::Object(ObjectId::Entity(id)))
                || reserved_ids.contains(&id);
            if !reserved {
                return Ok(id);
            }
        }
    }

    pub fn new_side_id(&mut self) -> Result<u32, EditError> {
        if self.reserved_side_ids.is_none() {
            let vmf = self.vmf();
            let receivers = vmf
                .entities
                .iter()
                .flat_map(crate::surface::receiver_side_ids);
            self.reserved_side_ids = Some(reserve_missing_ids(
                crate::measurements::reserved_side_ids(vmf)
                    .into_iter()
                    .chain(crate::partition_metadata::reserved_side_ids(vmf))
                    .chain(receivers),
                self.doc.next_side_id,
                source_formats::bsp::MAX_BRUSH_SIDES,
            )?);
        }
        let reserved = self.reserved_side_ids.as_ref().unwrap();
        loop {
            let id = u32::try_from(self.doc.next_side_id)
                .map_err(|_| EditError::Invalid("Map face IDs are exhausted".into()))?;
            self.doc.next_side_id += 1;
            if !reserved.contains(&id) {
                return Ok(id);
            }
        }
    }

    fn capture_object_order(&mut self) {
        if self.start_positions.is_none() {
            self.start_positions = Some(
                self.doc
                    .vmf
                    .world
                    .solids
                    .iter()
                    .enumerate()
                    .map(|(index, solid)| (ObjectId::Solid(solid.id), index))
                    .chain(
                        self.doc
                            .vmf
                            .entities
                            .iter()
                            .enumerate()
                            .map(|(index, entity)| (ObjectId::Entity(entity.id), index)),
                    )
                    .collect(),
            );
        }
    }

    /// Entities in instances. Copies get other names, but their links can lead there.
    pub fn set_recipients_in_instances(&mut self, recipients: Option<Vec<InstanceRecipient>>) {
        self.recipients_in_instances = recipients;
    }

    /// Who links could find in instances when this edit copied them.
    pub fn planned_recipients(&self) -> Option<&[InstanceRecipient]> {
        self.recipients_in_instances.as_deref()
    }

    pub(crate) fn recipients_in_instances(&self) -> &[InstanceRecipient] {
        self.planned_recipients().unwrap_or_default()
    }

    pub fn name_changes(&self) -> NameChanges<'_> {
        let mut entities_before = std::collections::HashMap::new();
        for (id, before) in &self.touched {
            if let ObjectId::Entity(id) = id {
                let before = before.as_ref().and_then(|(_, object)| match object {
                    Object::Entity(entity) => Some(entity),
                    Object::Solid(_) => None,
                });
                entities_before.insert(*id, before);
            }
        }
        let mut changes = NameChanges::default();
        if entities_before.is_empty() {
            return changes;
        }
        for entity in &self.doc.vmf.entities {
            let Some(&before) = entities_before.get(&entity.id) else {
                continue;
            };
            if before.is_none() {
                changes.made.insert(entity.id);
            }
            changes.newcomers.extend(Newcomer::compare(entity, before));
            let is_shown_again = !entity.hidden && before.is_some_and(|before| before.hidden);
            changes.shows_a_name_again |= is_shown_again && !name_of(entity).is_empty();
            if crate::instance_order::is_reference(entity)
                && before.is_none_or(|before| !names_alike(before, entity))
            {
                changes.instances.insert(entity.id);
            }
        }
        changes
    }

    /// The entities as they were before this edit.
    pub fn document_before(&self) -> Document {
        let mut before = self.doc.preview_snapshot_uncached();
        if let Some(world) = &self.world {
            before.vmf.world.properties.clone_from(world);
        }
        if let Some(extra) = &self.extra {
            before.vmf.extra.clone_from(extra);
        }
        if let Some(cordon) = &self.cordon {
            before.vmf.cordon.clone_from(cordon);
        }
        if let Some(groups) = &self.groups {
            before.vmf.world.groups.clone_from(groups);
        }
        if let Some(visgroups) = &self.visgroups {
            before.vmf.visgroups.clone_from(visgroups);
        }
        before.restore_objects(self.touched.iter().cloned());
        before
    }

    fn touch(&mut self, id: ObjectId) {
        self.doc.context_fingerprint.take();
        self.doc.instance_order_cache.take();
        if !self.touched.iter().any(|(t, _)| *t == id) {
            let mut state = self.doc.state(id);
            if let (Some(positions), Some((index, _))) = (&self.start_positions, &mut state)
                && let Some(original) = positions.get(&id)
            {
                *index = *original;
            }
            self.touched.push((id, state));
        }
    }

    pub fn solid_mut(&mut self, id: u32) -> Result<&mut Solid, EditError> {
        let (owner, _) = crate::subobject::solid(self.doc, id)?;
        self.touch(owner);
        match owner {
            ObjectId::Solid(_) => self.doc.vmf.world.solids.iter_mut().find(|s| s.id == id),
            ObjectId::Entity(entity) => self
                .doc
                .vmf
                .entities
                .iter_mut()
                .find(|record| record.id == entity)
                .and_then(|record| record.solids.iter_mut().find(|solid| solid.id == id)),
        }
        .ok_or(EditError::NotFound(ObjectId::Solid(id)))
    }

    pub fn entity_mut(&mut self, id: u32) -> Result<&mut Entity, EditError> {
        self.reserved_side_ids = None;
        self.touch(ObjectId::Entity(id));
        self.doc
            .vmf
            .entities
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or(EditError::NotFound(ObjectId::Entity(id)))
    }

    pub(crate) fn bind_entity_outputs(&mut self, id: u32) -> Result<(), EditError> {
        if let Some(catalog) = self.doc.output_catalog.clone() {
            self.entity_mut(id)?.bind_outputs(&catalog);
        }
        Ok(())
    }

    /// Appends a world brush. Its id must be unused.
    pub fn add_solid(&mut self, solid: Solid) -> Result<ObjectId, EditError> {
        self.insert_solid(self.doc.vmf.world.solids.len(), solid)
    }

    /// Inserts a world brush at an existing position or the end. Its id must be unused.
    pub fn insert_solid(&mut self, index: usize, solid: Solid) -> Result<ObjectId, EditError> {
        if index > self.doc.vmf.world.solids.len() {
            return Err(EditError::Invalid(
                "World brush insertion index exceeds the current brush count".into(),
            ));
        }
        let id = ObjectId::Solid(solid.id);
        self.reserve_inserted_ids(
            std::iter::once(solid.id),
            solid.sides.iter().map(|side| side.id),
        )?;
        self.capture_object_order();
        self.touch(id);
        self.doc.vmf.world.solids.insert(index, solid);
        Ok(id)
    }

    /// Appends an entity. Its id must be unused.
    pub fn add_entity(&mut self, mut entity: Entity) -> Result<ObjectId, EditError> {
        if let Some(catalog) = &self.doc.output_catalog {
            entity.bind_outputs(catalog);
        }
        let id = ObjectId::Entity(entity.id);
        self.reserve_inserted_ids(
            std::iter::once(entity.id).chain(entity.solids.iter().map(|solid| solid.id)),
            entity
                .solids
                .iter()
                .flat_map(|solid| solid.sides.iter().map(|side| side.id)),
        )?;
        self.capture_object_order();
        self.touch(id);
        if self.reserved_side_ids.is_some()
            && crate::surface::receiver_side_ids(&entity)
                .any(|side| u64::from(side) >= self.doc.next_side_id)
        {
            self.reserved_side_ids = None;
        }
        self.doc.vmf.entities.push(entity);
        Ok(id)
    }

    /// Moves added entities to these places in the entity list. The game takes
    /// the first of several entities with one name.
    pub(crate) fn place_entities(
        &mut self,
        places: &std::collections::BTreeMap<usize, u32>,
    ) -> Result<(), EditError> {
        for (&place, &id) in places {
            let id = ObjectId::Entity(id);
            let added = self.doc.position(id).ok_or(EditError::NotFound(id))?;
            let entity = self.doc.vmf.entities.remove(added);
            let place = place.min(self.doc.vmf.entities.len());
            self.doc.vmf.entities.insert(place, entity);
        }
        Ok(())
    }

    fn reserve_inserted_ids(
        &mut self,
        objects: impl Iterator<Item = u32>,
        sides: impl Iterator<Item = u32>,
    ) -> Result<(), EditError> {
        let mut object_ids: HashSet<_> = self.doc.vmf.object_ids().collect();
        let mut side_ids: HashSet<_> = self.doc.vmf.side_ids().collect();
        let (mut next_object, mut next_side) = (self.doc.next_object_id, self.doc.next_side_id);
        for id in objects {
            if !object_ids.insert(id) {
                return Err(EditError::Invalid(format!("duplicate object ID {id}")));
            }
            next_object = next_object.max(u64::from(id) + 1);
        }
        for id in sides {
            if !side_ids.insert(id) {
                return Err(EditError::Invalid(format!("duplicate side ID {id}")));
            }
            next_side = next_side.max(u64::from(id) + 1);
        }
        self.doc.next_object_id = next_object;
        self.doc.next_side_id = next_side;
        Ok(())
    }

    pub fn remove(&mut self, id: ObjectId) -> Result<Object, EditError> {
        if let ObjectId::Solid(solid) = id
            && let (ObjectId::Entity(entity), _) = crate::subobject::solid(self.doc, solid)?
        {
            let owner = self.entity_mut(entity)?;
            let index = owner
                .solids
                .iter()
                .position(|record| record.id == solid)
                .ok_or(EditError::NotFound(id))?;
            let object = Object::Solid(owner.solids.remove(index));
            self.removed.insert(id);
            return Ok(object);
        }
        self.capture_object_order();
        self.touch(id);
        let object = self.doc.take(id).ok_or(EditError::NotFound(id))?;
        self.removed.insert(id);
        Ok(object)
    }

    pub(crate) fn set_editor_metadata(&mut self, key: &str, node: Option<Node>) {
        if matches!(
            key,
            crate::measurements::KEY
                | crate::partition_metadata::KEY
                | crate::free_partition_metadata::KEY
        ) {
            self.reserved_object_ids = None;
            self.reserved_side_ids = None;
        }
        self.extra.get_or_insert_with(|| self.doc.vmf.extra.clone());
        let existing = self.doc.vmf.extra.iter().position(|node| node.key == key);
        self.doc.vmf.extra.retain(|node| node.key != key);
        if let Some(node) = node {
            let index = existing
                .unwrap_or(self.doc.vmf.extra.len())
                .min(self.doc.vmf.extra.len());
            self.doc.vmf.extra.insert(index, node);
        }
    }

    pub fn set_context(&mut self, metadata: Metadata) -> Result<(), EditError> {
        self.extra.get_or_insert_with(|| self.doc.vmf.extra.clone());
        self.world
            .get_or_insert_with(|| self.doc.vmf.world.properties.clone());
        context::store(&mut self.doc.vmf, &metadata).map_err(EditError::Invalid)?;
        self.doc.context_fingerprint.take();
        self.doc.context_cache = OnceLock::from(Ok(metadata));
        Ok(())
    }

    pub fn set_instance_order(&mut self, ordering: &Ordering) -> Result<(), EditError> {
        self.world
            .get_or_insert_with(|| self.doc.vmf.world.properties.clone());
        instance_order::store(&mut self.doc.vmf, ordering).map_err(EditError::Invalid)?;
        self.instance_order = (!ordering.slots.is_empty()).then(|| ordering.clone());
        self.doc.context_fingerprint.take();
        self.doc.instance_order_cache.take();
        if let Some(root) = ordering.slots.iter().map(|slot| slot.original_root).max() {
            self.doc.next_object_id = self.doc.next_object_id.max(u64::from(root) + 1);
        }
        Ok(())
    }

    pub(crate) fn reconcile_instance_order(&mut self) -> Result<(), EditError> {
        let stored = instance_order::read_structure(&self.doc.vmf).map_err(EditError::Invalid)?;
        if stored != self.instance_order {
            return Err(EditError::Invalid(
                "Instance ordering properties require the shared ordering operation".into(),
            ));
        }
        let Some(mut ordering) = stored else {
            return Ok(());
        };
        let touched = self.touched.iter().map(|(id, _)| *id).collect();
        ordering.reconcile(&self.doc.vmf, &self.removed, &touched);
        if Some(&ordering) != self.instance_order.as_ref() {
            self.set_instance_order(&ordering)?;
        }
        let validated = instance_order::read(&self.doc.vmf).map_err(EditError::Invalid)?;
        self.doc.instance_order_cache = OnceLock::from(Ok(validated));
        Ok(())
    }

    fn remove_deleted_context(&mut self) -> Result<(), EditError> {
        let mut removed = std::collections::BTreeSet::new();
        for (_, before) in &self.touched {
            match before {
                Some((_, Object::Solid(solid))) => {
                    removed.insert(ObjectId::Solid(solid.id));
                }
                Some((_, Object::Entity(entity))) => {
                    removed.insert(ObjectId::Entity(entity.id));
                    removed.extend(entity.solids.iter().map(|solid| ObjectId::Solid(solid.id)));
                }
                None => {}
            }
        }
        removed.retain(|id| !context::object_exists(self.doc, *id));
        context::remove_notes_for(self, &removed)
    }

    fn reconcile_precise(&mut self) -> Result<(), EditError> {
        if self.touched.is_empty() {
            return Ok(());
        }
        let mut before = std::collections::BTreeMap::new();
        let mut owners = HashSet::new();
        for (id, state) in &self.touched {
            owners.insert(*id);
            if let Some((_, object)) = state {
                match object {
                    Object::Solid(solid) => {
                        before.insert(solid.id, solid);
                    }
                    Object::Entity(entity) => {
                        for solid in &entity.solids {
                            before.insert(solid.id, solid);
                        }
                    }
                }
            }
        }
        for solid in &mut self.doc.vmf.world.solids {
            if owners.contains(&ObjectId::Solid(solid.id)) {
                let previous = before.get(&solid.id).copied();
                crate::brush::precise::reconcile(
                    solid,
                    previous,
                    self.precise_mapped.get(&solid.id).map(Vec::as_slice),
                )?;
            }
        }
        for entity in &mut self.doc.vmf.entities {
            if owners.contains(&ObjectId::Entity(entity.id)) {
                for solid in &mut entity.solids {
                    let previous = before.get(&solid.id).copied();
                    crate::brush::precise::reconcile(
                        solid,
                        previous,
                        self.precise_mapped.get(&solid.id).map(Vec::as_slice),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn commit(self, label: String) {
        let doc = self.doc;
        let changes: Vec<Change> = self
            .touched
            .into_iter()
            .map(|(id, before)| Change {
                id,
                after: doc.state(id),
                before,
            })
            .filter(|c| c.before != c.after)
            .collect();
        let world = self
            .world
            .filter(|before| before != &doc.vmf.world.properties)
            .map(|before| (before, doc.vmf.world.properties.clone()));
        let extra = self
            .extra
            .filter(|before| before != &doc.vmf.extra)
            .map(|before| (before, doc.vmf.extra.clone()));
        let cordon = self
            .cordon
            .filter(|before| before != &doc.vmf.cordon)
            .map(|before| (before, doc.vmf.cordon.clone()));
        let groups = self
            .groups
            .filter(|before| before != &doc.vmf.world.groups)
            .map(|before| (before, doc.vmf.world.groups.clone()));
        let visgroups = self
            .visgroups
            .filter(|before| before != &doc.vmf.visgroups)
            .map(|before| (before, doc.vmf.visgroups.clone()));
        if changes.is_empty()
            && world.is_none()
            && extra.is_none()
            && cordon.is_none()
            && groups.is_none()
            && visgroups.is_none()
        {
            return;
        }
        doc.undo.push(Step {
            id: doc.revision + 1,
            previous_id: doc.content.step,
            label,
            changes,
            world,
            extra,
            cordon,
            groups,
            visgroups,
        });
        doc.redo.clear();
        doc.revision += 1;
        doc.content.step = doc.revision;
    }

    fn rollback(self) {
        if let Some(before) = self.cordon {
            self.doc.vmf.cordon = before;
        }
        (
            self.doc.next_object_id,
            self.doc.next_side_id,
            self.doc.next_visgroup_id,
        ) = self.start_ids;
        if let Some(before) = self.visgroups {
            self.doc.vmf.visgroups = before;
        }
        self.doc.context_fingerprint.take();
        if let Some(groups) = self.groups {
            self.doc.vmf.world.groups = groups;
        }
        if let Some(extra) = self.extra {
            self.doc.vmf.extra = extra;
            self.doc.context_cache.take();
        }
        if let Some(before) = self.world {
            self.doc.vmf.world.properties = before;
            self.doc.context_cache.take();
        }
        self.doc.restore_objects(self.touched);
    }
}
