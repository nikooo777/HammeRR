use std::collections::{HashMap, HashSet};

use source_formats::fgd::Catalog;
use source_formats::vmf::Entity;

use super::batch::{Work, in_game, source_label};
use super::findable::{Findable, Holder, Reached};
use super::name_index::{Found, NameIndex};
use super::{CompiledMap, InstanceRecipient, Lookup, Reference, needs_own_name, shared_path_name};
use crate::connections::{link_finds, native_name_key};
use crate::light::Usable;
use crate::{EditError, Newcomer, instance_order};

/// The built map before an edit.
pub struct MapBefore<'a> {
    pub map: CompiledMap<'a>,
    /// Which entity of an instance an earlier one is now.
    pub now_in_instances: HashMap<u32, u32>,
}

/// An entity whose instance gives it another name now.
#[derive(Clone, Copy)]
struct Renamed<'a> {
    before: &'a str,
    name: &'a str,
    class_in_game: Option<&'a str>,
}

struct Comparison<'a> {
    map_before: &'a MapBefore<'a>,
    map_after: &'a CompiledMap<'a>,
    before: Findable<'a>,
    after: Findable<'a>,
    entities_after: HashMap<u32, &'a Entity>,
    newcomers: HashMap<u32, Newcomer<'a>>,
    renamed: NameIndex<'a, Renamed<'a>>,
    /// What outputs reached before and reach now, together with what decides
    /// whether that is a problem.
    kept_by_outputs: HashSet<(Reached, Reached, Found)>,
    work: Work,
}

impl<'a> Comparison<'a> {
    /// The same entity after the edit, if it is still there.
    fn now(&self, before: u32) -> Option<&'a Entity> {
        let id = if self.map_before.map.is_in_instance(before) {
            *self.map_before.now_in_instances.get(&before)?
        } else {
            Some(before).filter(|id| !self.map_after.is_in_instance(*id))?
        };
        self.entities_after.get(&id).copied()
    }

    fn label(&self, id: u32) -> String {
        let Some(newcomer) = self.newcomers.get(&id) else {
            return self.old_label(id);
        };
        if newcomer.before.is_none() {
            "the new one".into()
        } else {
            self.old_label(id)
        }
    }

    fn old_label(&self, id: u32) -> String {
        let entity = self.entities_after.get(&id);
        let name = entity.and_then(|entity| entity.properties.get("targetname"));
        match name.filter(|_| self.map_after.is_in_instance(id)) {
            Some(name) => format!("{name} in an instance"),
            None => format!("entity {id}"),
        }
    }

    fn advice(&self, id: u32) -> &'static str {
        let newcomer = self.newcomers.get(&id);
        if newcomer.is_some_and(|newcomer| newcomer.before.is_none()) {
            "Give the new one another name, as Copy and Paste do"
        } else {
            "Give one of them another name first"
        }
    }

    fn cut_off(reference: &Reference, renamed: Renamed<'_>) -> String {
        format!(
            "{} uses {} in an instance, which would then be named {}. Change that link first",
            source_label(reference),
            renamed.before,
            renamed.name,
        )
    }

    /// The new name that an entity gets from its instance.
    fn renamed(&self, before: u32) -> Option<Renamed<'a>> {
        if !self.map_before.map.is_in_instance(before) {
            return None;
        }
        let now = self.now(before)?;
        renamed(now, self.newcomers.get(&now.id)?.before?)
    }

    /// The build needs exactly one entity with the name.
    fn problem_in_build(&self, reference: &Reference) -> Option<String> {
        let before = self.before.build_finds(reference);
        let mut certain = before
            .iter()
            .filter(|(_, usable)| *usable != Usable::BuildDecides);
        let only = certain.next();
        let could_work = !before.is_empty()
            && certain.next().is_none()
            && only.is_none_or(|(_, usable)| *usable == Usable::Yes);
        if !could_work {
            return None;
        }
        let after = self.after.build_finds(reference);
        let usable_after = after.iter().copied().collect::<HashMap<_, _>>();
        let left = before.iter().filter_map(|(id, usable)| {
            let now = self.now(*id)?;
            Some((now.id, *usable))
        });
        let left = left.collect::<HashMap<_, _>>();
        let is_usable = |id: &u32| {
            let usable = usable_after.get(id);
            usable.is_some_and(|usable| *usable != Usable::WithoutPosition)
        };
        let is_lost = match only {
            Some((id, _)) => {
                let now = self.now(*id);
                now.is_some_and(|now| usable_after.get(&now.id) != Some(&Usable::Yes))
            }
            None => !left.is_empty() && !left.keys().any(is_usable),
        };
        let is_doubtful = left.keys().any(is_usable);
        if is_lost {
            let renamed = before.iter().find_map(|(id, _)| self.renamed(*id));
            return Some(renamed.map_or_else(
                || {
                    let use_it = if is_doubtful {
                        "it would no longer be certain that the build can use it"
                    } else {
                        "the build could no longer use it"
                    };
                    format!(
                        "{} needs {}, and {use_it} there. Change that link first",
                        source_label(reference),
                        reference.target,
                    )
                },
                |renamed| Self::cut_off(reference, renamed),
            ));
        }
        if after.len() < 2 {
            return None;
        }
        let is_added = |(id, usable): &&(u32, Usable)| left.get(id) != Some(usable);
        let (added, _) = after.iter().find(is_added)?;
        Some(format!(
            "{} can use only one entity named {}, and there would be several. {}",
            source_label(reference),
            reference.target,
            self.advice(*added),
        ))
    }

    /// The same entity after the edit, if this link could still use it.
    fn could_reach(&self, before: Holder<'_>, target: &str, by_class: bool) -> Option<&'a Entity> {
        self.now(before.id).filter(|entity| {
            let found = in_game(entity, None).filter(|found| !found.hidden);
            found.is_some_and(|found| {
                link_finds(if by_class { found.class } else { found.name }, target)
            })
        })
    }

    /// An output reaches every entity with the name, or else with the class.
    fn problem_of_output(
        &mut self,
        reference: &Reference,
        reached_before: &Reached,
        reached_after: &Reached,
    ) -> Result<Option<String>, String> {
        if reached_before.by_class && reached_after.by_class {
            return self.nobody_left_in_class(reference, reached_before, reached_after);
        }
        let target = &reference.target;
        let decisive = if reached_before.by_class {
            self.after.classes_found(target, &mut self.work)?
        } else {
            self.renamed.find(target, &mut self.work)?
        };
        let question = (reached_before.clone(), reached_after.clone(), decisive);
        if self.kept_by_outputs.contains(&question) {
            return Ok(None);
        }
        let problem = if reached_before.by_class {
            self.hidden_by_a_name(reference, reached_before)?
        } else {
            self.cut_off_from(reference, &question.2, reached_after)?
        };
        if problem.is_none() {
            self.kept_by_outputs.insert(question);
        }
        Ok(problem)
    }

    fn cut_off_from(
        &mut self,
        reference: &Reference,
        renamed: &Found,
        reached_after: &Reached,
    ) -> Result<Option<String>, String> {
        let target = &reference.target;
        for renamed in self.renamed.holders(renamed) {
            self.work.charge(renamed.name.len() + 1)?;
            let is_cut_off = renamed.class_in_game.is_some_and(|class| {
                !link_finds(renamed.name, target)
                    && !(reached_after.by_class && link_finds(class, target))
            });
            if is_cut_off {
                return Ok(Some(Self::cut_off(reference, *renamed)));
            }
        }
        Ok(None)
    }

    /// A link that finds its target by the class may lose some, but not all.
    fn nobody_left_in_class(
        &mut self,
        reference: &Reference,
        reached_before: &Reached,
        reached_after: &Reached,
    ) -> Result<Option<String>, String> {
        if !reached_after.found.is_empty() {
            return Ok(None);
        }
        for before in self.before.holders(reached_before) {
            self.work.charge(1)?;
            if self.now(before.id).is_some() {
                return Ok(Some(format!(
                    "{} finds its target by the class {} and would reach nothing. Change that link first",
                    source_label(reference),
                    reference.target,
                )));
            }
        }
        Ok(None)
    }

    fn hidden_by_a_name(
        &mut self,
        reference: &Reference,
        found_by_class: &Reached,
    ) -> Result<Option<String>, String> {
        let target = &reference.target;
        for before in self.before.holders(found_by_class) {
            self.work.charge(target.len() + 1)?;
            let Some(entity) = self.could_reach(*before, target, true) else {
                continue;
            };
            let found = in_game(entity, None);
            if !found.is_some_and(|found| link_finds(found.name, target)) {
                return Ok(Some(format!(
                    "{} finds its target by the class {target}. It would then reach only what has that name. Use another name",
                    source_label(reference)
                )));
            }
        }
        Ok(None)
    }

    /// Everything else uses only the first entity.
    fn problem_of_first(
        &mut self,
        reference: &Reference,
        reached_before: &Reached,
        reached_after: &Reached,
    ) -> Result<Option<String>, String> {
        let Some(before) = self.before.first(reached_before, &mut self.work)? else {
            return Ok(None);
        };
        let target = &reference.target;
        let Some(left) = self.could_reach(before, target, reached_before.by_class) else {
            if reached_before.by_class {
                return self.nobody_left_in_class(reference, reached_before, reached_after);
            }
            let renamed = self.renamed(before.id);
            return Ok(renamed.map(|renamed| Self::cut_off(reference, renamed)));
        };
        let after = self.after.first(reached_after, &mut self.work)?;
        let Some(after) = after.filter(|after| after.id != left.id) else {
            return Ok(None);
        };
        Ok(Some(format!(
            "{} uses only the first entity named {target}. In the game that would be {} instead of {}. {}",
            source_label(reference),
            self.label(after.id),
            self.old_label(left.id),
            self.advice(after.id),
        )))
    }

    fn problem(&mut self, reference: &Reference) -> Result<Option<String>, String> {
        if reference.lookup != Lookup::Game {
            return Ok(self.problem_in_build(reference));
        }
        let before =
            self.before
                .reached(&reference.target, reference.finds_classes, &mut self.work)?;
        let after =
            self.after
                .reached(&reference.target, reference.finds_classes, &mut self.work)?;
        if reference.picks_one() {
            self.problem_of_first(reference, &before, &after)
        } else {
            self.problem_of_output(reference, &before, &after)
        }
    }
}

fn renamed<'a>(now: &'a Entity, before: &'a Entity) -> Option<Renamed<'a>> {
    let name = |entity: &'a Entity| entity.properties.get("targetname").unwrap_or_default();
    let is_other = !name(before).is_empty() && name(before) != name(now);
    is_other.then(|| Renamed {
        before: name(before),
        name: name(now),
        class_in_game: in_game(now, None).map(|found| found.class),
    })
}

fn is_checked(reference: &Reference) -> bool {
    reference.lookup != Lookup::Game || reference.read_as_name && !reference.is_resolved_in_game()
}

fn findable<'a>(map: &'a CompiledMap<'_>) -> Result<Findable<'a>, EditError> {
    let document = map.document();
    let entities = instance_order::compiled_entities(document)?;
    Ok(Findable::in_order(document.vmf(), entities))
}

fn too_many(_: String) -> EditError {
    EditError::Invalid("Too many links with similar names to check a new name".into())
}

/// Links that worked before must still lead to the same entities, although some
/// have another name or class now.
pub fn keep_recipients<'a>(
    map: &CompiledMap<'_>,
    catalog: &Catalog,
    newcomers: &[Newcomer<'_>],
    made: &HashSet<u32>,
    before: impl FnOnce() -> MapBefore<'a>,
) -> Result<(), EditError> {
    let entities_after = map.document().vmf().entities.iter();
    let entities_after = entities_after
        .map(|entity| (entity.id, entity))
        .collect::<HashMap<_, _>>();
    let renamed = newcomers
        .iter()
        .filter(|newcomer| map.is_in_instance(newcomer.entity));
    let renamed = renamed.filter_map(|newcomer| {
        let renamed = renamed_by(&entities_after, newcomer)?;
        Some((renamed.before, renamed))
    });
    let renamed = renamed.collect::<NameIndex<'_, _>>();
    let names = newcomers.iter().filter_map(|newcomer| {
        let entity = entities_after.get(&newcomer.entity)?;
        entity.properties.get("targetname")
    });
    let classes = newcomers.iter().flat_map(|newcomer| {
        let after = entities_after.get(&newcomer.entity).copied();
        let classes = [newcomer.before, after]
            .map(|entity| Some(in_game(entity?, None)?.class))
            .into_iter();
        classes.flatten()
    });
    let affected = names
        .chain(renamed.names())
        .chain(classes)
        .map(|text| (text, ()))
        .collect::<NameIndex<'_, ()>>();
    if affected.is_empty() {
        return Ok(());
    }
    let mut references = map.scan_targets(catalog, &affected).map_err(too_many)?;
    references.retain(|reference| is_checked(reference) && !made.contains(&reference.source));
    if references.is_empty() {
        return Ok(());
    }
    let map_before = before();
    let mut comparison = Comparison {
        before: findable(&map_before.map)?,
        after: findable(map)?,
        map_before: &map_before,
        map_after: map,
        entities_after,
        newcomers: newcomers
            .iter()
            .map(|newcomer| (newcomer.entity, *newcomer))
            .collect(),
        renamed,
        kept_by_outputs: HashSet::new(),
        work: Work::new(),
    };
    let mut checked = HashSet::new();
    for reference in &references {
        let link = (
            reference.lookup,
            reference.picks_one(),
            reference.finds_classes,
            &reference.target,
        );
        if !checked.insert(link) {
            continue;
        }
        let problem = comparison.problem(reference).map_err(too_many)?;
        if let Some(message) = problem {
            return Err(EditError::Link {
                message,
                link: Box::new(reference.clone()),
            });
        }
    }
    Ok(())
}

/// What links can look for to find these entities.
fn found_as<'a>(
    map: &'a CompiledMap<'_>,
    ids: &'a HashSet<u32>,
) -> impl Iterator<Item = (&'a str, ())> {
    let entities = map.document().vmf().entities.iter();
    let entities = entities.filter(|entity| ids.contains(&entity.id));
    let found = entities.flat_map(|entity| {
        let name = entity.properties.get("targetname");
        let class = in_game(entity, None).map(|found| found.class);
        [name, class].into_iter().flatten()
    });
    found.map(|text| (text, ()))
}

struct RestoredLinks<'a> {
    findable: Findable<'a>,
    restored: NameIndex<'a, ()>,
    came_since: &'a HashSet<u32>,
    work: Work,
}

impl RestoredLinks<'_> {
    fn is_new(&self, id: u32) -> bool {
        self.came_since.contains(&id)
    }

    fn reaches_new(&mut self, reference: &Reference) -> Result<bool, String> {
        if reference.lookup != Lookup::Game {
            let found = self.findable.build_finds(reference);
            self.work.charge(found.len())?;
            return Ok(found.iter().any(|(id, _)| self.is_new(*id)));
        }
        let (target, classes) = (&reference.target, reference.finds_classes);
        let reached = self.findable.reached(target, classes, &mut self.work)?;
        if reference.picks_one() {
            let first = self.findable.first(&reached, &mut self.work)?;
            return Ok(first.is_some_and(|first| self.is_new(first.id)));
        }
        self.work.charge(self.findable.holders(&reached).count())?;
        let mut holders = self.findable.holders(&reached);
        Ok(holders.any(|holder| self.came_since.contains(&holder.id)))
    }

    fn could_reach_restored(&mut self, target: &str) -> Result<bool, String> {
        Ok(!self.restored.find(target, &mut self.work)?.is_empty())
    }
}

/// Links from or to cut objects that come back may not reach what came into
/// an instance since the cut. The cut instances had `cut_with_instances`.
pub fn keep_restored_links<'a>(
    map: &'a CompiledMap<'_>,
    catalog: &Catalog,
    restored: &'a HashSet<u32>,
    cut_with_instances: impl Iterator<Item = &'a InstanceRecipient>,
    came_since: &'a HashSet<u32>,
) -> Result<(), EditError> {
    let new_ones = found_as(map, came_since).collect::<NameIndex<'_, ()>>();
    if new_ones.is_empty() {
        return Ok(());
    }
    let references = map.scan_targets(catalog, &new_ones).map_err(too_many)?;
    let in_instances = cut_with_instances.flat_map(InstanceRecipient::found_as);
    let in_instances = in_instances.map(|text| (text, ()));
    let mut links = RestoredLinks {
        findable: findable(map)?,
        restored: found_as(map, restored).chain(in_instances).collect(),
        came_since,
        work: Work::new(),
    };
    let mut checked = HashSet::new();
    for reference in &references {
        let comes_back = restored.contains(&reference.source);
        let link = (
            comes_back,
            reference.lookup,
            reference.picks_one(),
            reference.finds_classes,
            &reference.target,
        );
        if !is_checked(reference) || !checked.insert(link) {
            continue;
        }
        let is_restored = comes_back
            || links
                .could_reach_restored(&reference.target)
                .map_err(too_many)?;
        if is_restored && links.reaches_new(reference).map_err(too_many)? {
            return Err(EditError::Link {
                message: format!(
                    "The file of an instance changed since the cut. {} would now reach a new entity there. Paste with new names",
                    source_label(reference)
                ),
                link: Box::new(reference.clone()),
            });
        }
    }
    Ok(())
}

fn renamed_by<'a>(
    entities_after: &HashMap<u32, &'a Entity>,
    newcomer: &Newcomer<'a>,
) -> Option<Renamed<'a>> {
    renamed(entities_after.get(&newcomer.entity)?, newcomer.before?)
}

/// A path node or train may not share its name with an entity in an instance.
pub fn keep_path_names(map: &CompiledMap<'_>, newcomers: &[Newcomer<'_>]) -> Result<(), EditError> {
    fn name(entity: &Entity) -> &str {
        entity.properties.get("targetname").unwrap_or_default()
    }
    if !map.has_instances() || newcomers.is_empty() {
        return Ok(());
    }
    let newcomers = newcomers
        .iter()
        .map(|newcomer| (newcomer.entity, newcomer.before))
        .collect::<HashMap<_, _>>();
    let mut holders = HashMap::<_, [[Option<&str>; 2]; 2]>::new();
    let mut new = Vec::new();
    for entity in &map.document().vmf().entities {
        if name(entity).is_empty() {
            continue;
        }
        let key = native_name_key(name(entity));
        let joins_path = |before: &Entity| needs_own_name(entity) && !needs_own_name(before);
        if newcomers.get(&entity.id).is_some_and(|before| {
            before.is_none_or(|before| native_name_key(name(before)) != key || joins_path(before))
        }) {
            new.push((entity, key.clone()));
        }
        let side = usize::from(map.is_in_instance(entity.id));
        let kind = usize::from(needs_own_name(entity));
        holders.entry(key).or_default()[side][kind].get_or_insert(name(entity));
    }
    for (entity, key) in new {
        let other_side = usize::from(!map.is_in_instance(entity.id));
        let [any, on_path] = holders
            .get(&key)
            .map_or([None; 2], |sides| sides[other_side]);
        if let Some(other) = on_path.or(any.filter(|_| needs_own_name(entity))) {
            return Err(EditError::Invalid(shared_path_name(name(entity), other)));
        }
    }
    Ok(())
}
