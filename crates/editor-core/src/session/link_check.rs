use std::cell::{LazyCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use compiler::instances::{self, DependencyGuard, PreparedInstances};
use compiler::{Control, Diagnostic, DiagnosticCode, Report};
use map_core::references::{
    self, CompiledMap, Expansion, InstanceRecipient, MapBefore, Placement, Reference,
};
use map_core::{Document, EditError, NameChanges, Newcomer, ObjectId, Transaction};
use source_formats::fgd::Catalog;
use source_formats::vmf::{Entity, Vmf};

use super::Session;
use super::save_all::MapFile;

/// Looks at a map together with the entities of its live instances.
#[derive(Clone, Copy)]
pub(super) struct LinkCheck<'a> {
    pub(super) catalog: &'a Catalog,
    pub(super) file: MapFile<'a>,
}

/// What is known about the links of the names that an edit gives.
#[derive(Clone, Copy)]
pub(super) enum NewNames<'a> {
    Unplanned,
    /// A plan showed every link, with these entities in the instances.
    Planned(&'a [InstanceRecipient]),
    /// Cut objects get back their names and with them their links.
    Restored(&'a InstancesAtCut),
}

/// What links could find in instances when objects were cut.
#[derive(Debug, Default)]
pub(super) struct InstancesAtCut {
    cut: Vec<CutRecipient>,
    left: Vec<InstanceRecipient>,
}

/// An entity of a cut instance that links can find.
#[derive(Debug)]
struct CutRecipient {
    place: PlaceInCut,
    recipient: InstanceRecipient,
}

/// Which of the cut instances, the instances inside it, and the entity in the
/// last file. Pasted instances have other numbers but the same order.
type PlaceInCut = (usize, Vec<u32>, String, u32);

pub(super) const INSTANCE_CHANGED: &str =
    "The file of an instance changed since the preview. Check a new preview, then apply it";

const CHANGED_DURING_CHECK: &str = "An instance changed while its links were checked. Try again";

const RETRY_TIME: Duration = Duration::from_secs(1);

/// The entities that the build makes from a map and its instances.
#[derive(Default)]
struct Built {
    entities: Vec<Entity>,
    in_instances: Arc<BTreeMap<u32, Placement>>,
    files: Option<DependencyGuard>,
}

/// What the views show of the live instances until the map or a file changes.
#[derive(Default)]
pub(super) struct ShownInstances(RefCell<Option<Shown>>);

struct Shown {
    map: (u64, u64, Option<PathBuf>),
    looked: Instant,
    files: Option<DependencyGuard>,
    expansion: Option<Expansion>,
    is_complete: bool,
}

impl Shown {
    fn is_current(&self, map: &(u64, u64, Option<PathBuf>)) -> bool {
        self.map == *map
            && self.files.as_ref().map_or_else(
                || self.looked.elapsed() < RETRY_TIME,
                |files| files.verify_metadata().is_ok(),
            )
    }
}

impl Built {
    fn of(prepared: &PreparedInstances<'_>) -> Self {
        let entities = prepared.vmf().entities.clone();
        let in_instances = entities.iter().filter_map(|entity| {
            let (_, file, original) = prepared.entity_origin(entity.id)?;
            let path = prepared.entity_occurrence(entity.id)?;
            let placement = Placement {
                instances: path.steps().map(|step| step.helper).collect(),
                file: file.to_owned(),
                entity: original,
            };
            Some((entity.id, placement))
        });
        Self {
            in_instances: Arc::new(in_instances.collect()),
            files: prepared.dependencies().cloned(),
            entities,
        }
    }

    fn expansion(&self, document: &Document) -> Option<Expansion> {
        (!self.in_instances.is_empty())
            .then(|| Expansion::new(document, &self.entities, self.in_instances.clone()))
    }

    fn with<'d>(&self, document: &'d Document) -> CompiledMap<'d> {
        CompiledMap::new(document, self.expansion(document))
    }

    /// The same entities of instances in the map after an edit.
    fn now_in(&self, after: &Self) -> HashMap<u32, u32> {
        let places = after.in_instances.iter();
        let places = places
            .map(|(id, placement)| (placement, *id))
            .collect::<BTreeMap<_, _>>();
        let before = self.in_instances.iter();
        before
            .filter_map(|(id, placement)| Some((*id, *places.get(placement)?)))
            .collect()
    }

    /// Entities of instances with another name or class than before.
    fn newcomers_since<'b>(&self, before: &'b Self) -> Vec<Newcomer<'b>> {
        let by_id = before.entities.iter();
        let by_id = by_id
            .map(|entity| (entity.id, entity))
            .collect::<HashMap<_, _>>();
        let earlier = before.now_in(self);
        let earlier = earlier
            .into_iter()
            .map(|(before, now)| (now, before))
            .collect::<HashMap<_, _>>();
        let children = self.entities.iter();
        let children = children.filter(|entity| self.in_instances.contains_key(&entity.id));
        children
            .filter_map(|entity| {
                let before = earlier.get(&entity.id).and_then(|id| by_id.get(id));
                Newcomer::compare(entity, before.copied())
            })
            .collect()
    }

    fn entities_in<'s>(&'s self, instances: &'s HashSet<u32>) -> impl Iterator<Item = &'s Entity> {
        self.entities.iter().filter(|entity| {
            let placement = self.in_instances.get(&entity.id);
            let instance = placement.and_then(|placement| placement.instances.first());
            instance.is_some_and(|instance| instances.contains(instance))
        })
    }

    /// Every named entity of these instances.
    fn newcomers_in(&self, instances: &HashSet<u32>) -> Vec<Newcomer<'static>> {
        let children = self.entities_in(instances);
        children
            .filter_map(|entity| Newcomer::compare(entity, None))
            .collect()
    }

    fn around_cut(&self, document: &Document, instances: &HashSet<u32>) -> InstancesAtCut {
        let all = document.vmf().entities.iter();
        let ids = all.filter(|entity| is_instance(entity) && instances.contains(&entity.id));
        let order = ids
            .map(|entity| entity.id)
            .enumerate()
            .map(|(place, id)| (id, place))
            .collect::<HashMap<_, _>>();
        let mut around = InstancesAtCut::default();
        for recipient in self.with(document).recipients_in_instances() {
            let placement = &recipient.placement;
            let instance = placement.instances.split_first();
            let instance = instance.and_then(|(first, inside)| Some((*order.get(first)?, inside)));
            let Some((instance, inside)) = instance else {
                around.left.push(recipient);
                continue;
            };
            let place = (
                instance,
                inside.to_vec(),
                placement.file.clone(),
                placement.entity,
            );
            around.cut.push(CutRecipient { place, recipient });
        }
        around
    }
}

fn is_about_names(error: &Diagnostic) -> bool {
    error.code == Some(DiagnosticCode::InstanceName)
}

fn with_hidden(vmf: &Vmf, hidden: &HashSet<u32>) -> Vmf {
    let mut vmf = vmf.clone();
    for entity in &mut vmf.entities {
        entity.hidden |= hidden.contains(&entity.id);
    }
    vmf
}

fn is_instance(entity: &Entity) -> bool {
    let class = entity.classname();
    class.is_some_and(|class| class.eq_ignore_ascii_case("func_instance"))
}

impl InstancesAtCut {
    /// The entities that came into instances since the cut, or that links find
    /// in another way than then.
    fn changed_until(&self, now: Self) -> HashSet<u32> {
        let cut = self.cut.iter();
        let cut = cut
            .map(|entity| (&entity.place, &entity.recipient))
            .collect::<HashMap<_, _>>();
        let left = self.left.iter();
        let left = left
            .map(|recipient| (&recipient.placement, recipient))
            .collect::<HashMap<_, _>>();
        let is_same = |before: Option<&&InstanceRecipient>, now: &InstanceRecipient| {
            before.is_some_and(|before| before.is_found_like(now))
        };
        let in_cut = now.cut.into_iter();
        let in_cut = in_cut
            .filter(|entity| !is_same(cut.get(&entity.place), &entity.recipient))
            .map(|entity| entity.recipient.entity);
        let in_others = now.left.into_iter();
        let in_others = in_others
            .filter(|recipient| !is_same(left.get(&recipient.placement), recipient))
            .map(|recipient| recipient.entity);
        in_cut.chain(in_others).collect()
    }
}

/// An edit in a copy of the map.
pub(super) struct Tried<R> {
    pub(super) document: Document,
    pub(super) result: R,
    /// If the edit copies links: who they can find in instances now.
    pub(super) in_instances: Option<Vec<InstanceRecipient>>,
}

fn are_same<'a>(
    before: impl Iterator<Item = &'a InstanceRecipient>,
    now: impl Iterator<Item = &'a InstanceRecipient>,
) -> bool {
    let mut now = now.fuse();
    let mut before = before.fuse();
    before.by_ref().all(|recipient| {
        let same = now.next();
        same.is_some_and(|same| same.is_same_as(recipient))
    }) && now.next().is_none()
}

fn is_in_one_of(recipient: &InstanceRecipient, instances: impl Fn(u32) -> bool) -> bool {
    let instance = recipient.placement.instances.first();
    instance.is_some_and(|instance| instances(*instance))
}

impl LinkCheck<'_> {
    fn build(self, vmf: &Vmf) -> Result<Built, Diagnostic> {
        self.build_with(vmf, None)
    }

    fn build_with(
        self,
        vmf: &Vmf,
        changed_file: Option<(&str, &str)>,
    ) -> Result<Built, Diagnostic> {
        if !instances::requires_source(vmf) {
            return Ok(Built::default());
        }
        let control = Control::default();
        let mut report = Report::default();
        let failed = |message: String| Diagnostic::error(message, None, None);
        let source = self.file.instance_location().map_err(failed)?;
        let source = source.hydrate(&control);
        let source = source.map_err(|error| failed(error.to_string()))?;
        let source = Some(&source);
        let prepared =
            instances::resolve_entities(vmf, source, changed_file, &control, &mut report)?;
        if report.has_errors() {
            return Err(failed("The instances cannot be built".into()));
        }
        Ok(Built::of(&prepared))
    }

    /// Another text for the file of an instance may not cut off or take over
    /// links of the open map.
    pub(super) fn check_file(
        self,
        document: &Document,
        file: &str,
        text: &str,
    ) -> Result<(), String> {
        let before = self.build(document.vmf());
        let after = self.build_with(document.vmf(), Some((file, text)));
        let (Ok(before), Ok(after)) = (before, after) else {
            return Ok(());
        };
        let map = after.with(document);
        let newcomers = after.newcomers_since(&before);
        let nothing_made = HashSet::new();
        references::keep_path_names(&map, &newcomers)
            .and_then(|()| {
                references::keep_recipients(&map, self.catalog, &newcomers, &nothing_made, || {
                    MapBefore {
                        map: before.with(document),
                        now_in_instances: before.now_in(&after),
                    }
                })
            })
            .map_err(|error| error.to_string())
    }

    /// What links can find in these instances and in all others.
    pub(super) fn around_cut(
        self,
        document: &Document,
        instances: &HashSet<u32>,
    ) -> InstancesAtCut {
        let built = self.build(document.vmf()).unwrap_or_default();
        built.around_cut(document, instances)
    }

    /// A map that cannot be built has no entities from instances: its links
    /// do not work until that is fixed.
    pub(super) fn map(self, document: &Document) -> CompiledMap<'_> {
        self.build(document.vmf()).map_or_else(
            |_| CompiledMap::without_instances(document),
            |built| built.with(document),
        )
    }

    /// The same for a map whose instances were already prepared.
    pub(super) fn map_from<'d>(
        document: &'d Document,
        prepared: &PreparedInstances<'_>,
    ) -> CompiledMap<'d> {
        Built::of(prepared).with(document)
    }

    pub(super) fn try_edit<R>(
        self,
        mut document: Document,
        label: &str,
        new_names: NewNames<'_>,
        edit: impl FnOnce(&mut Transaction) -> Result<R, EditError>,
    ) -> Result<Tried<R>, EditError> {
        let mut in_instances = None;
        let result = document.edit_with_finalizer(label, edit, |tx, _| {
            in_instances = self.check(tx, new_names, None)?;
            Ok(())
        })?;
        Ok(Tried {
            document,
            result,
            in_instances,
        })
    }

    /// Another name, style or value may not make an instance unusable. Only
    /// another file can need values that the instance does not have yet.
    fn newly_unusable(
        self,
        before: &Document,
        after: &Document,
        instances: &[u32],
    ) -> Option<Diagnostic> {
        let build = |document: &Document| {
            let entities = document.vmf().entities.iter();
            let others = entities.filter(|entity| is_instance(entity));
            let others = others.map(|entity| entity.id);
            let others = others.filter(|id| !instances.contains(id)).collect();
            self.build(&with_hidden(document.vmf(), &others))
        };
        let error = build(after).err()?;
        if build(before).is_ok() {
            return Some(error);
        }
        if instances.len() < 2 {
            return None;
        }
        let (first, second) = instances.split_at(instances.len() / 2);
        self.newly_unusable(before, after, first)
            .or_else(|| self.newly_unusable(before, after, second))
    }

    fn build_after(
        self,
        document: &Document,
        document_before: &Document,
        changes: &NameChanges<'_>,
        name_was_refused: impl FnOnce() -> bool,
    ) -> Result<Built, EditError> {
        let error = match self.build(document.vmf()) {
            Ok(built) => return Ok(built),
            Err(error) => error,
        };
        if is_about_names(&error) && !name_was_refused() {
            return Err(EditError::Invalid(format!(
                "The build would refuse this name. {}",
                error.message
            )));
        }
        let had_same_file = |id: &u32| {
            let versions = document_before.entity(*id).zip(document.entity(*id));
            versions.is_some_and(|(before, after)| {
                is_instance(before)
                    && !before.hidden
                    && before.properties.get("file") == after.properties.get("file")
            })
        };
        let kept = changes.instances.iter().copied();
        let kept = kept.filter(had_same_file).collect::<Vec<_>>();
        if let Some(error) = self.newly_unusable(document_before, document, &kept) {
            return Err(EditError::Invalid(format!(
                "The build could no longer use this instance. {}",
                error.message
            )));
        }
        let without_changed = with_hidden(document.vmf(), &changes.instances);
        Ok(self.build(&without_changed).unwrap_or_default())
    }

    /// An edit may not take over or cut off links that worked before it, or
    /// give names that the build refuses. A copy leads to the same entities in
    /// instances as when it was planned and `shown`.
    pub(super) fn check(
        self,
        tx: &Transaction<'_>,
        new_names: NewNames<'_>,
        shown: Option<&[InstanceRecipient]>,
    ) -> Result<Option<Vec<InstanceRecipient>>, EditError> {
        let changes = tx.name_changes();
        let planned = tx.planned_recipients();
        let is_restored = matches!(new_names, NewNames::Restored(_));
        if changes.is_empty() && planned.is_none() && !is_restored {
            return Ok(None);
        }
        let document_before = LazyCell::new(|| tx.document_before());
        let before = LazyCell::new(|| self.build(document_before.vmf()));
        let before_without_changed = LazyCell::new(|| {
            let without_changed = with_hidden(document_before.vmf(), &changes.instances);
            self.build(&without_changed).unwrap_or_default()
        });
        let after = self.build_after(tx.document(), &document_before, &changes, || {
            before.as_ref().is_err_and(is_about_names)
        })?;
        let map = after.with(tx.document());
        let changes_instances = !changes.instances.is_empty();
        let in_reach = planned.map(|_| map.recipients_in_instances());
        if let Some((planned, in_reach)) = planned.zip(in_reach.as_deref()) {
            let is_changed = |id: u32| changes.instances.contains(&id);
            let others = in_reach.iter();
            let others = others.filter(|recipient| !is_in_one_of(recipient, is_changed));
            if !are_same(planned.iter(), others) {
                return Err(EditError::Invalid(CHANGED_DURING_CHECK.into()));
            }
            if shown.is_some_and(|shown| shown != in_reach) {
                return Err(EditError::Invalid(INSTANCE_CHANGED.into()));
            }
        }
        if let NewNames::Planned(seen) = new_names {
            let shows_same = |map: &CompiledMap<'_>| map.recipients_in_instances() == seen;
            let is_current = !changes_instances && shows_same(&map)
                || match before.as_ref() {
                    Ok(before) => shows_same(&before.with(&document_before)),
                    Err(_) => seen.is_empty(),
                };
            if !is_current {
                return Err(EditError::Invalid(CHANGED_DURING_CHECK.into()));
            }
        }
        let in_instances = match changes_instances.then(|| before.as_ref()) {
            Some(Ok(before)) => after.newcomers_since(before),
            Some(Err(_)) => after.newcomers_in(&changes.instances),
            None => Vec::new(),
        };
        let own = changes.newcomers.iter().copied();
        let everyone = own.chain(in_instances.iter().copied()).collect::<Vec<_>>();
        references::keep_path_names(&map, &everyone)?;
        let unplanned = match new_names {
            NewNames::Unplanned => everyone,
            NewNames::Planned(_) => in_instances,
            NewNames::Restored(at_cut) => {
                let now = after.around_cut(tx.document(), &changes.instances);
                let came_since = at_cut.changed_until(now);
                references::keep_restored_links(&map, self.catalog, &changes.made, &came_since)?;
                let mut newcomers = in_instances;
                newcomers.retain(|newcomer| came_since.contains(&newcomer.entity));
                newcomers
            }
        };
        references::keep_recipients(&map, self.catalog, &unplanned, &changes.made, || {
            let before = before.as_ref();
            let before = before.unwrap_or_else(|_| &before_without_changed);
            MapBefore {
                map: before.with(&document_before),
                now_in_instances: before.now_in(&after),
            }
        })?;
        Ok(in_reach)
    }
}

impl Session {
    pub(super) fn link_check(&self) -> LinkCheck<'_> {
        LinkCheck {
            catalog: &self.definitions,
            file: self.map_file(),
        }
    }

    /// The built map for views. They ask often, so it is kept until something changes.
    pub(super) fn shown_map(&self) -> CompiledMap<'_> {
        if !instances::requires_source(self.document.vmf()) {
            return CompiledMap::new(&self.document, None);
        }
        let map = (
            self.document_generation,
            self.document.revision(),
            self.path.clone(),
        );
        let mut shown = self.shown_instances.0.borrow_mut();
        let known = shown.take().filter(|shown| shown.is_current(&map));
        let known = known.unwrap_or_else(|| {
            let built = self.link_check().build(self.document.vmf());
            let is_complete = built.is_ok();
            let built = built.unwrap_or_default();
            Shown {
                map,
                looked: Instant::now(),
                expansion: built.expansion(&self.document),
                files: built.files,
                is_complete,
            }
        });
        let shown = shown.insert(known);
        if !shown.is_complete {
            return CompiledMap::without_instances(&self.document);
        }
        CompiledMap::new(&self.document, shown.expansion.clone())
    }

    /// Makes an edit in a copy of the map, with all its checks.
    pub(super) fn try_edit<R>(
        &self,
        label: &str,
        new_names: NewNames<'_>,
        edit: impl FnOnce(&mut Transaction) -> Result<R, EditError>,
    ) -> Result<(Document, R), String> {
        let tried = self.try_copy(label, new_names, edit)?;
        Ok((tried.document, tried.result))
    }

    /// The same for copies of entities. Links of a copy can lead into instances.
    pub(super) fn try_copy<R>(
        &self,
        label: &str,
        new_names: NewNames<'_>,
        edit: impl FnOnce(&mut Transaction) -> Result<R, EditError>,
    ) -> Result<Tried<R>, String> {
        let document = self.document.preview_snapshot();
        let tried = self.link_check().try_edit(document, label, new_names, edit);
        tried.map_err(|error| error.to_string())
    }

    /// Why the names of a planned rename cannot be used beside the instances,
    /// and the link that is in the way.
    pub(super) fn rename_problem(
        &self,
        seen_in_instances: &[InstanceRecipient],
        rename: impl FnOnce(&mut Transaction) -> Result<(), EditError>,
    ) -> Option<(String, Option<Reference>)> {
        if !instances::requires_source(self.document.vmf()) {
            return None;
        }
        let new_names = NewNames::Planned(seen_in_instances);
        let document = self.document.preview_snapshot();
        let renamed = self
            .link_check()
            .try_edit(document, "preview rename", new_names, rename);
        Some(match renamed.err()? {
            EditError::Link { message, link } => (message, Some(*link)),
            error => (error.to_string(), None),
        })
    }

    /// What links of copied entities can find in instances.
    pub(super) fn reached_by_copies(&self, sources: &[ObjectId]) -> Option<Vec<InstanceRecipient>> {
        self.whole_entities(sources).next()?;
        Some(self.recipients_in_instances())
    }

    /// The same for an applied copy, if it still is what the preview showed.
    pub(super) fn still_reached(
        &self,
        shown: Option<&[InstanceRecipient]>,
    ) -> Result<Option<Vec<InstanceRecipient>>, String> {
        let Some(shown) = shown else {
            return Ok(None);
        };
        let now = self.recipients_in_instances();
        let is_here = |instance: u32| self.document.entity(instance).is_some();
        let shown = shown.iter();
        let shown = shown.filter(|recipient| is_in_one_of(recipient, is_here));
        if !are_same(shown, now.iter()) {
            return Err(INSTANCE_CHANGED.into());
        }
        Ok(Some(now))
    }

    pub(super) fn recipients_in_instances(&self) -> Vec<InstanceRecipient> {
        self.link_check()
            .map(&self.document)
            .recipients_in_instances()
    }

    pub(super) fn whole_entities(&self, ids: &[ObjectId]) -> impl Iterator<Item = &Entity> {
        let entities = ids.iter().filter_map(|id| match id {
            ObjectId::Entity(id) => Some(*id),
            ObjectId::Solid(_) => None,
        });
        let entities = entities.collect::<HashSet<_>>();
        let all = self.document.vmf().entities.iter();
        all.filter(move |entity| entities.contains(&entity.id))
    }
}
