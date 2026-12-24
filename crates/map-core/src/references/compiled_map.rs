use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use source_formats::fgd::Catalog;
use source_formats::vmf::Entity;

use super::batch::Work;
use super::name_index::NameIndex;
use super::{Findable, Recipient, Reference};
use crate::{Document, light};

/// The instances that lead to an entity, its file and its number there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Placement {
    pub instances: Vec<u32>,
    pub file: String,
    pub entity: u32,
}

/// An entity of an instance that links of the open map can find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRecipient {
    pub entity: u32,
    pub name: String,
    pub placement: Placement,
    /// The entity of the open map that the build puts before it.
    pub(crate) follows: Option<u32>,
    pub(crate) class_in_game: Option<String>,
    pub(crate) recipient: Recipient,
}

impl InstanceRecipient {
    /// What links can look for to find it.
    pub(super) fn found_as(&self) -> impl Iterator<Item = &str> {
        let class = self.class_in_game.as_deref();
        std::iter::once(&*self.name).chain(class)
    }

    /// Some are only there for the build.
    pub(crate) fn is_in_game(&self) -> bool {
        self.class_in_game.is_some()
    }

    fn of(entity: &Entity, placement: &Placement, follows: Option<u32>) -> Option<Self> {
        let name = entity.properties.get("targetname").unwrap_or_default();
        let class_in_game = light::own_class_in_game(entity);
        let is_reachable = !name.is_empty() || class_in_game.is_some();
        (is_reachable && !light::is_left_out(entity)).then(|| Self {
            entity: entity.id,
            name: name.to_owned(),
            placement: placement.clone(),
            follows,
            class_in_game: class_in_game.map(str::to_owned),
            recipient: Recipient::of(entity),
        })
    }

    /// Whether this is the same entity of the same instance, and links find it like then.
    pub fn is_same_as(&self, other: &Self) -> bool {
        self.placement == other.placement && self.is_found_like(other)
    }

    /// Whether links find the other entity in the same way.
    pub fn is_found_like(&self, other: &Self) -> bool {
        self.name == other.name
            && self.class_in_game == other.class_in_game
            && self.recipient == other.recipient
    }
}

/// The entities that the build makes from a map and its live instances.
#[derive(Clone)]
pub struct Expansion {
    document: Arc<Document>,
    in_instances: Arc<BTreeMap<u32, Placement>>,
}

impl Expansion {
    /// Takes the entities of the built map in their order.
    pub fn new(
        open: &Document,
        built: &[Entity],
        in_instances: Arc<BTreeMap<u32, Placement>>,
    ) -> Self {
        let own = open.vmf().entities.iter();
        let own = own
            .map(|entity| (entity.id, entity))
            .collect::<HashMap<_, _>>();
        let mut placed = HashSet::new();
        let mut entities = Vec::new();
        for entity in built {
            if in_instances.contains_key(&entity.id) {
                entities.push(entity.clone());
            } else if let Some(&entity) = own.get(&entity.id) {
                placed.insert(entity.id);
                entities.push(entity.clone());
            }
        }
        let own = open.vmf().entities.iter();
        entities.extend(own.filter(|entity| !placed.contains(&entity.id)).cloned());
        Self {
            document: Arc::new(open.with_entities_in_build_order(entities)),
            in_instances,
        }
    }
}

/// The open map as the build sees it: live instances add their entities.
/// Links inside an instance stay there, so only the open map has links to check.
pub struct CompiledMap<'a> {
    open: &'a Document,
    expansion: Option<Expansion>,
    is_complete: bool,
}

impl<'a> CompiledMap<'a> {
    pub fn new(open: &'a Document, expansion: Option<Expansion>) -> Self {
        Self {
            open,
            expansion,
            is_complete: true,
        }
    }

    /// A map with instances that cannot be built. Their entities are unknown.
    pub fn with_unknown_entities(self) -> Self {
        Self {
            is_complete: false,
            ..self
        }
    }

    pub fn is_complete(&self) -> bool {
        self.is_complete
    }

    /// Everything that links of the open map can find.
    pub fn findable(&self) -> Findable<'_> {
        Findable::in_map(self.document())
    }

    pub(super) fn document(&self) -> &Document {
        let expansion = self.expansion.as_ref();
        expansion.map_or(self.open, |expansion| &expansion.document)
    }

    fn placement(&self, id: u32) -> Option<&Placement> {
        self.expansion.as_ref()?.in_instances.get(&id)
    }

    pub fn is_in_instance(&self, id: u32) -> bool {
        self.placement(id).is_some()
    }

    pub(super) fn own_entity(&self, id: u32) -> Option<&Entity> {
        self.open.entity(id)
    }

    pub(super) fn has_instances(&self) -> bool {
        let expansion = self.expansion.as_ref();
        expansion.is_some_and(|expansion| !expansion.in_instances.is_empty())
    }

    pub fn scan(&self, catalog: &Catalog) -> Vec<Reference> {
        self.own_links(super::scan(self.document(), catalog))
    }

    /// The links that reach one of these names.
    pub(super) fn scan_targets<T>(
        &self,
        catalog: &Catalog,
        names: &NameIndex<'_, T>,
    ) -> Result<Vec<Reference>, String> {
        let work = RefCell::new(Work::new());
        let failed = Cell::new(None);
        let wanted = |target: &str| match names.find(target, &mut work.borrow_mut()) {
            Ok(found) => !found.is_empty(),
            Err(error) => {
                failed.set(Some(error));
                false
            }
        };
        let references = super::scan_targets(self.document(), catalog, &wanted);
        failed
            .take()
            .map_or_else(|| Ok(self.own_links(references)), Err)
    }

    pub(super) fn own_links(&self, mut scan: Vec<Reference>) -> Vec<Reference> {
        scan.retain(|reference| !self.is_in_instance(reference.source));
        scan
    }

    /// Who the links of the open map can reach in instances.
    pub fn recipients_in_instances(&self) -> Vec<InstanceRecipient> {
        if !self.has_instances() {
            return Vec::new();
        }
        let mut follows = None;
        let mut recipients = Vec::new();
        for entity in &self.document().vmf().entities {
            match self.placement(entity.id) {
                Some(placement) => {
                    recipients.extend(InstanceRecipient::of(entity, placement, follows));
                }
                None => follows = Some(entity.id),
            }
        }
        recipients
    }
}
