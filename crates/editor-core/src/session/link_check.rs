use std::cell::{Cell, LazyCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use compiler::instances::{self, DependencyGuard, PreparedInstances};
use compiler::{Control, Diagnostic, DiagnosticCode, Report};
use map_core::references::{
    self, CompiledMap, Expansion, InstanceRecipient, MapBefore, Placement, Reference,
};
use map_core::{Document, EditError, NameChanges, Newcomer, ObjectId, Transaction};
use source_formats::vmf::{Entity, Vmf};

use super::Session;
use super::outside_changes::CHANGED_JUST_NOW;
use super::save_all::MapFile;

/// Looks at a map together with the entities of its live instances.
#[derive(Clone, Copy)]
pub(super) struct LinkCheck<'a> {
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
    /// The map was too large to look.
    is_unknown: bool,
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

pub(super) const DIFFERS_FROM_PREVIEW: &str = "This differs from its preview. Preview it again";

const CHANGED_DURING_CHECK: &str = "An instance changed while its links were checked. Try again";

const TOO_LARGE: &str = "The map is too large to look into its instances.";

const RETRY_TIME: Duration = Duration::from_secs(1);
/// How much longer than a try to read the instances the pause after it is.
const RETRY_PAUSE: u32 = 20;

const LISTED_PROBLEMS: usize = 3;

/// The entities that the build makes from a map and its instances.
#[derive(Default)]
struct Built {
    entities: Vec<Entity>,
    in_instances: Arc<BTreeMap<u32, Placement>>,
    files: Option<DependencyGuard>,
    /// The instances that the build cannot use, and why.
    unusable: BTreeMap<u32, Diagnostic>,
    /// Why nothing is known about any instance.
    failure: Option<Diagnostic>,
    /// Another copy of the map would need too much memory.
    is_too_large: bool,
    /// The failure has nothing to do with the files.
    fails_until_edited: bool,
}

/// What the views show of the live instances until the map or a file changes.
#[derive(Default)]
pub(super) struct ShownInstances {
    shown: RefCell<Option<Shown>>,
    /// Counts what changed without an edit of the map.
    serial: Cell<u64>,
    watched: Cell<Option<Instant>>,
    /// How many views keep to one look at the moment, and which look it is.
    views: Arc<AtomicUsize>,
    look: Cell<u64>,
    /// The last look that also compared what the files contain.
    certain_look: Cell<Option<u64>>,
}

/// While it lives, all that a view tells about instances comes from one look.
#[must_use]
pub struct OneLook(Arc<AtomicUsize>);

impl Drop for OneLook {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

struct Shown {
    map: (u64, u64, Option<PathBuf>),
    definitions: u64,
    looked: Cell<Instant>,
    /// How long to wait before another try to read what could not be read.
    retry_after: Duration,
    is_outdated: bool,
    /// The last look that found it current.
    look: Option<u64>,
    files: Option<DependencyGuard>,
    /// Another try can read more although no file changed.
    is_uncertain: bool,
    unusable: Vec<u32>,
    expansion: Option<Expansion>,
    problem: Option<String>,
}

impl ShownInstances {
    pub(super) fn serial(&self) -> u64 {
        self.serial.get()
    }

    fn kept_look(&self) -> Option<u64> {
        (self.views.load(Ordering::Relaxed) > 0).then(|| self.look.get())
    }
}

impl Shown {
    fn is_current(&self) -> bool {
        if self.looked.get().elapsed() >= self.retry_after {
            if self.is_uncertain || !are_still_refused(self.files.as_ref()) {
                return false;
            }
            self.looked.set(Instant::now());
        }
        are_unchanged(self.files.as_ref())
    }

    fn is_certain(&self) -> bool {
        let files = self.files.as_ref();
        let has_same_contents =
            || files.is_none_or(|files| files.verify_contents(&Control::default()).is_ok());
        !self.is_uncertain && has_same_contents()
    }

    /// Some maps are refused until they are edited.
    fn can_change(&self) -> bool {
        self.retry_after != Duration::MAX
    }

    /// Whether links of the same map still find the same.
    fn leads_to_same(&self, before: &Self, document: &Document) -> bool {
        let recipients = |shown: &Self| {
            CompiledMap::new(document, shown.expansion.clone()).recipients_in_instances()
        };
        let contents = |shown: &Self| shown.files.as_ref().map(DependencyGuard::contents);
        self.definitions == before.definitions
            && self.problem == before.problem
            && self.unusable == before.unusable
            && contents(self) == contents(before)
            && recipients(self) == recipients(before)
    }
}

impl Built {
    fn of(prepared: &PreparedInstances<'_>) -> Self {
        let unusable = prepared.unusable();
        let entities = prepared.vmf().entities.iter();
        let entities = entities.filter(|entity| {
            let origin = prepared.entity_origin(entity.id);
            origin.is_none_or(|(instance, ..)| !unusable.contains_key(&instance))
        });
        let entities = entities.cloned().collect::<Vec<_>>();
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
            unusable: unusable.clone(),
            failure: None,
            is_too_large: false,
            fails_until_edited: false,
            entities,
        }
    }

    fn problem(&self) -> Option<String> {
        if let Some(failure) = &self.failure {
            return Some(failure.message.clone());
        }
        let first = &self.unusable.values().next()?.message;
        let mut problems = Vec::new();
        for problem in self.unusable.values() {
            let problem = problem.message.trim_end_matches('.');
            if !problems.contains(&problem) {
                problems.push(problem);
            }
            if problems.len() == LISTED_PROBLEMS {
                break;
            }
        }
        let listed = problems.join(". ");
        Some(match self.unusable.len() - problems.len() {
            0 if problems.len() == 1 => first.clone(),
            0 => format!("{listed}."),
            1 => format!("{listed}. Another instance has a problem too."),
            more => format!("{listed}. {more} more instances have problems too."),
        })
    }

    fn is_uncertain(&self) -> bool {
        let files = self.files.as_ref();
        self.failure.is_some() || files.is_some_and(|files| !files.is_complete())
    }

    fn pause_after(&self, duration: Duration) -> Duration {
        match self.fails_until_edited {
            true => Duration::MAX,
            false => RETRY_TIME.max(duration * RETRY_PAUSE),
        }
    }

    fn read(&self) -> InstancesRead {
        let problems = self.failure.iter().chain(self.unusable.values());
        InstancesRead {
            files: self.files.as_ref().map(DependencyGuard::contents),
            problems: problems.map(|problem| problem.message.clone()).collect(),
        }
    }

    fn expansion(&self, document: &Document) -> Option<Expansion> {
        (!self.in_instances.is_empty())
            .then(|| Expansion::new(document, &self.entities, self.in_instances.clone()))
    }

    fn with<'d>(&self, document: &'d Document) -> CompiledMap<'d> {
        let map = CompiledMap::new(document, self.expansion(document));
        match self.failure.is_none() && self.unusable.is_empty() {
            true => map,
            false => map.with_unknown_entities(),
        }
    }

    /// The name of another entity can decide whether an instance is usable.
    fn uses_same_instances(&self, before: &Self) -> bool {
        self.unusable.keys().eq(before.unusable.keys())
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
        let mut around = InstancesAtCut {
            is_unknown: self.is_too_large,
            ..InstancesAtCut::default()
        };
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

fn are_unchanged(files: Option<&DependencyGuard>) -> bool {
    files.is_none_or(|files| files.verify_metadata().is_ok())
}

fn are_still_refused(files: Option<&DependencyGuard>) -> bool {
    files.is_none_or(|files| files.verify_refused_contents(&Control::default()).is_ok())
}

fn is_about_names(error: &Diagnostic) -> bool {
    error.code == Some(DiagnosticCode::InstanceName)
}

fn is_instance(entity: &Entity) -> bool {
    let class = entity.classname();
    class.is_some_and(|class| class.eq_ignore_ascii_case("func_instance"))
}

impl InstancesAtCut {
    /// The entities that came into instances since the cut, or that links find
    /// in another way than then.
    fn changed_until(&self, now: Self) -> HashSet<u32> {
        if self.is_unknown {
            return HashSet::new();
        }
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

/// Who links can find in instances before and after an edit that copies them.
/// Nobody is known in a map that is too large, which an edit can change.
#[derive(Clone)]
pub(super) struct Reach {
    before: Vec<InstanceRecipient>,
    after: Vec<InstanceRecipient>,
    pub(super) problem: Option<String>,
    read: InstancesRead,
    watch: RefCell<Watch>,
}

/// What the instances of a map with an edit were made from, also those that the
/// edit copies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstancesRead {
    files: Option<String>,
    problems: BTreeSet<String>,
}

#[derive(Clone)]
struct Watch {
    noticed: InstancesRead,
    files: Option<DependencyGuard>,
    is_uncertain: bool,
    looked: Instant,
    pause: Duration,
}

impl Watch {
    fn after(built: &Built, duration: Duration) -> Self {
        Self {
            noticed: built.read(),
            files: built.files.clone(),
            is_uncertain: built.is_uncertain(),
            looked: Instant::now(),
            pause: built.pause_after(duration),
        }
    }
}

impl Reach {
    /// Whether the user, who sees this now, has `seen` something that was made
    /// from other instances. Nobody knows when they see the first one.
    pub(super) fn is_new_to(&self, seen: &mut Option<InstancesRead>) -> Option<bool> {
        let before = seen.replace(self.read.clone())?;
        Some(before != self.read)
    }

    /// Whether the instances changed since the last question.
    fn changed_again(&self, build_again: impl FnOnce() -> Built) -> bool {
        let mut watch = self.watch.borrow_mut();
        if watch.looked.elapsed() < watch.pause {
            return false;
        }
        let files = watch.files.as_ref();
        if !watch.is_uncertain && are_unchanged(files) && are_still_refused(files) {
            watch.looked = Instant::now();
            return false;
        }
        let start = Instant::now();
        let built = build_again();
        let now = Watch::after(&built, start.elapsed());
        let before = std::mem::replace(&mut *watch, now);
        before.noticed != watch.noticed
    }
}

/// The map in a preview, and who the links of its copies find in instances.
#[derive(Clone, Copy)]
pub(super) struct Previewed<'a> {
    pub(super) map: &'a Vmf,
    pub(super) reach: Option<&'a Reach>,
}

/// An edit in a copy of the map.
pub(super) struct Tried<R> {
    pub(super) document: Document,
    pub(super) result: R,
    pub(super) reach: Option<Reach>,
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
    fn build(self, vmf: &Vmf) -> Built {
        self.build_with(vmf, None)
    }

    fn build_with(self, vmf: &Vmf, changed_file: Option<(&str, &str)>) -> Built {
        let built = self.try_build(vmf, changed_file);
        built.unwrap_or_else(|failure| Built {
            failure: Some(failure),
            fails_until_edited: instances::exceeds_limits(vmf),
            ..Built::default()
        })
    }

    fn try_build(self, vmf: &Vmf, changed_file: Option<(&str, &str)>) -> Result<Built, Diagnostic> {
        if !instances::requires_source(vmf) {
            return Ok(Built::default());
        }
        let failed = |message: String| Diagnostic::error(message, None, None);
        if references::is_too_large_to_copy(vmf) {
            return Ok(Built {
                failure: Some(failed(TOO_LARGE.into())),
                is_too_large: true,
                fails_until_edited: true,
                ..Built::default()
            });
        }
        let control = Control::default();
        let mut report = Report::default();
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
        if let Some(failure) = before.failure {
            return Err(format!(
                "{}. The links of the open map into this file cannot be checked. Open the file itself to edit it.",
                failure.message.trim_end_matches('.')
            ));
        }
        let map = after.with(document);
        let newcomers = after.newcomers_since(&before);
        let nothing_made = HashSet::new();
        let catalog = self.file.definitions;
        references::keep_path_names(&map, &newcomers)
            .and_then(|()| {
                references::keep_recipients(&map, catalog, &newcomers, &nothing_made, || {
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
        self.build(document.vmf()).around_cut(document, instances)
    }

    pub(super) fn map(self, document: &Document) -> CompiledMap<'_> {
        self.build(document.vmf()).with(document)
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
        let mut reach = None;
        let result = document.edit_with_finalizer(label, edit, |tx, _| {
            reach = self.check(tx, new_names, None)?;
            Ok(())
        })?;
        Ok(Tried {
            document,
            result,
            reach,
        })
    }

    fn keep_usable(
        after: (&Document, &Built),
        before: (&Document, &Built),
        changes: &NameChanges<'_>,
    ) -> Result<(), EditError> {
        let (document, after) = after;
        let (document_before, before) = before;
        let is_new = before.failure.is_none() && before.files.is_some() && !after.is_too_large;
        if let Some(failure) = after.failure.as_ref().filter(|_| is_new) {
            return Err(EditError::Invalid(format!(
                "The build could no longer use the instances. {}",
                failure.message
            )));
        }
        let has_same_file = |id: u32| {
            let versions = document_before.entity(id).zip(document.entity(id));
            versions.is_some_and(|(before, after)| {
                is_instance(before)
                    && !before.hidden
                    && before.properties.get("file") == after.properties.get("file")
            })
        };
        for (id, problem) in &after.unusable {
            if changes.instances.contains(id)
                && let Some(entity) = document.entity(*id)
                && is_instance(entity)
                && instances::unresolved_parameter(entity).is_some()
            {
                instances::helper_template_admission(entity).map_err(EditError::Invalid)?;
                continue;
            }
            let earlier = before.unusable.get(id);
            if is_about_names(problem) && !earlier.is_some_and(is_about_names) {
                return Err(EditError::Invalid(format!(
                    "The build would refuse this name. {}",
                    problem.message
                )));
            }
            if earlier.is_none() && changes.instances.contains(id) && has_same_file(*id) {
                return Err(EditError::Invalid(format!(
                    "The build could no longer use this instance. {}",
                    problem.message
                )));
            }
        }
        Ok(())
    }

    /// An edit may not take over or cut off links that worked before it, or
    /// give names that the build refuses. A copy leads to the same entities in
    /// instances as when it was planned and `shown`.
    pub(super) fn check(
        self,
        tx: &Transaction<'_>,
        new_names: NewNames<'_>,
        shown: Option<&Reach>,
    ) -> Result<Option<Reach>, EditError> {
        let changes = tx.name_changes();
        let planned = tx.planned_recipients();
        let is_restored = matches!(new_names, NewNames::Restored(_));
        if changes.is_empty() && planned.is_none() && !is_restored {
            return Ok(None);
        }
        let document_before = LazyCell::new(|| tx.document_before());
        let before = LazyCell::new(|| self.build(document_before.vmf()));
        let after = self.build(tx.document().vmf());
        if after.problem().is_some() {
            let before = (&*document_before, &*before);
            Self::keep_usable((tx.document(), &after), before, &changes)?;
        }
        let map = after.with(tx.document());
        let changes_instances = !changes.instances.is_empty();
        let reach = planned.map(|planned| Reach {
            before: planned.to_vec(),
            after: map.recipients_in_instances(),
            problem: after.problem(),
            watch: RefCell::new(Watch::after(&after, Duration::ZERO)),
            read: after.read(),
        });
        if let Some(reach) = &reach {
            let is_changed = |id: u32| changes.instances.contains(&id);
            let others = reach.after.iter();
            let others = others.filter(|recipient| !is_in_one_of(recipient, is_changed));
            let is_as_planned = if after.is_too_large {
                let now = || before.with(&document_before).recipients_in_instances();
                before.is_too_large || are_same(reach.before.iter(), now().iter())
            } else {
                are_same(reach.before.iter(), others) || before.is_too_large
            };
            if !is_as_planned {
                return Err(EditError::Invalid(CHANGED_DURING_CHECK.into()));
            }
            let is_as_shown =
                |shown: &Reach| shown.read == reach.read && shown.after == reach.after;
            if !shown.is_none_or(is_as_shown) {
                return Err(EditError::Invalid(INSTANCE_CHANGED.into()));
            }
        }
        if let NewNames::Planned(seen) = new_names {
            let shows_same = |map: &CompiledMap<'_>| map.recipients_in_instances() == seen;
            let is_current = !changes_instances && shows_same(&map)
                || shows_same(&before.with(&document_before));
            if !is_current {
                return Err(EditError::Invalid(CHANGED_DURING_CHECK.into()));
            }
        }
        let in_instances = if after.in_instances.is_empty() {
            Vec::new()
        } else if before.failure.is_some() {
            after.newcomers_in(&changes.instances)
        } else if changes_instances || !after.uses_same_instances(&before) {
            after.newcomers_since(&before)
        } else {
            Vec::new()
        };
        let own = changes.newcomers.iter().copied();
        let everyone = own.chain(in_instances.iter().copied()).collect::<Vec<_>>();
        references::keep_path_names(&map, &everyone)?;
        let catalog = self.file.definitions;
        let unplanned = match new_names {
            NewNames::Unplanned => everyone,
            NewNames::Planned(_) => in_instances,
            NewNames::Restored(at_cut) => {
                let now = after.around_cut(tx.document(), &changes.instances);
                let came_since = at_cut.changed_until(now);
                let cut = at_cut.cut.iter().map(|entity| &entity.recipient);
                let made = &changes.made;
                references::keep_restored_links(&map, catalog, made, cut, &came_since)?;
                let mut newcomers = in_instances;
                newcomers.retain(|newcomer| came_since.contains(&newcomer.entity));
                newcomers
            }
        };
        references::keep_recipients(&map, catalog, &unplanned, &changes.made, || MapBefore {
            map: before.with(&document_before),
            now_in_instances: before.now_in(&after),
        })?;
        Ok(reach)
    }
}

impl Session {
    pub(super) fn link_check(&self) -> LinkCheck<'_> {
        LinkCheck {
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
        let look = self.shown_instances.kept_look();
        let is_kept = |old: &Shown| look.is_some() && old.look == look;
        let is_usable = |old: &Shown| {
            old.map == map
                && old.definitions == self.definitions_serial
                && !old.is_outdated
                && (is_kept(old) || old.is_current())
        };
        let mut shown = self.shown_instances.shown.borrow_mut();
        let old = shown.take();
        let shown = shown.insert(match old {
            Some(old) if is_usable(&old) => Shown { look, ..old },
            old => {
                let start = Instant::now();
                let built = self.link_check().build(self.document.vmf());
                let now = Shown {
                    map,
                    definitions: self.definitions_serial,
                    looked: Cell::new(Instant::now()),
                    retry_after: built.pause_after(start.elapsed()),
                    is_outdated: false,
                    look,
                    expansion: built.expansion(&self.document),
                    problem: built.problem(),
                    is_uncertain: built.is_uncertain(),
                    unusable: built.unusable.into_keys().collect(),
                    files: built.files,
                };
                let edits = |shown: &Shown| (shown.map.0, shown.map.1);
                let is_same = |old: Shown| {
                    edits(&old) != edits(&now) || now.leads_to_same(&old, &self.document)
                };
                if !old.is_none_or(is_same) {
                    let serial = &self.shown_instances.serial;
                    serial.set(serial.get() + 1);
                }
                now
            }
        });
        let map = CompiledMap::new(&self.document, shown.expansion.clone());
        match shown.problem {
            None => map,
            Some(_) => map.with_unknown_entities(),
        }
    }

    /// Why links may lead to entities of instances that nothing shows.
    pub fn instances_problem(&self) -> Option<String> {
        if self.shown_map().is_complete() {
            return None;
        }
        let shown = self.shown_instances.shown.borrow();
        shown.as_ref()?.problem.clone()
    }

    /// The same for the user.
    pub fn instances_notice(&self) -> Option<String> {
        self.instances_problem()
            .map(|problem| Self::notice_of(&problem))
    }

    pub fn notice_of(problem: &str) -> String {
        format!(
            "Links may lead to other entities, because not all instances could be read. {problem}"
        )
    }

    /// Notices about once a second when the files of instances changed.
    pub fn look_at_instances(&self) {
        let looked = &self.shown_instances.watched;
        let is_due = looked
            .get()
            .is_none_or(|looked| looked.elapsed() >= RETRY_TIME);
        if is_due {
            self.shown_map();
            looked.set(Some(Instant::now()));
        }
    }

    /// Whether the instances that a preview was made with changed. Tells each
    /// change once and looks about once a second.
    pub(super) fn has_other_instances(&self, map: &Document, reach: Option<&Reach>) -> bool {
        let build_again = || self.link_check().build(map.vmf());
        reach.is_some_and(|reach| reach.changed_again(build_again))
    }

    /// The built map for what depends on it now. An instance that could not be
    /// read a moment ago is read again, and so is one with other content.
    pub(super) fn map_now(&self) -> CompiledMap<'_> {
        let look = self.shown_instances.kept_look();
        let last = self.shown_instances.certain_look.replace(look);
        if (look.is_none() || last != look)
            && let Some(shown) = &mut *self.shown_instances.shown.borrow_mut()
            && shown.can_change()
            && !shown.is_certain()
        {
            shown.is_outdated = true;
        }
        self.shown_map()
    }

    /// Files can change, and be read again, between two parts of one answer.
    pub fn one_look(&self) -> OneLook {
        let ShownInstances { views, look, .. } = &self.shown_instances;
        if views.fetch_add(1, Ordering::Relaxed) == 0 {
            look.set(look.get() + 1);
        }
        OneLook(views.clone())
    }

    /// Whether the files of instances still are what someone has `seen`. They can
    /// change between two looks, just before something is applied.
    pub(super) fn keep_seen_instances(&self, seen: u64) -> Result<(), String> {
        self.map_now();
        match self.shown_instances.serial() == seen {
            true => Ok(()),
            false => Err(CHANGED_JUST_NOW.into()),
        }
    }

    /// Another number when the files of instances changed.
    pub(super) fn instances_serial_now(&self) -> u64 {
        self.shown_map();
        self.shown_instances.serial.get()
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

    /// The same for views of what could be pasted, without another try to read
    /// what could not be read.
    pub(super) fn shown_to_copies(&self, copies: &Document) -> Vec<InstanceRecipient> {
        match copies.vmf().entities.is_empty() {
            true => Vec::new(),
            false => self.shown_map().recipients_in_instances(),
        }
    }

    /// Why their links may lead elsewhere than these views show.
    pub(super) fn problem_for_copies(&self, copies: &Document) -> Option<String> {
        match copies.vmf().entities.is_empty() {
            true => None,
            false => self.instances_problem(),
        }
    }

    /// What links of an applied copy find, if it still is what its preview showed.
    pub(super) fn still_reached(
        &self,
        shown: Option<&Reach>,
    ) -> Result<Option<Vec<InstanceRecipient>>, String> {
        let Some(shown) = shown else {
            return Ok(None);
        };
        let now = self.recipients_in_instances();
        if !are_same(shown.before.iter(), now.iter()) {
            return Err(INSTANCE_CHANGED.into());
        }
        Ok(Some(now))
    }

    pub(super) fn recipients_in_instances(&self) -> Vec<InstanceRecipient> {
        self.map_now().recipients_in_instances()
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
