use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use source_formats::vmf::{Entity, Vmf};

use super::batch::{Work, in_game};
use super::name_index::{Found, NameIndex};
use super::{Lookup, Recipient, Reference};
use crate::Document;
use crate::connections::link_finds;
use crate::light::{self, Usable};

/// The compiler writes named overlays after all other entities.
type Place = (bool, usize);

#[derive(Clone, Copy)]
pub(super) struct Holder<'a> {
    pub(super) id: u32,
    pub(super) place: Place,
    class: &'a str,
}

/// An entity that a link reaches, with its class in the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target<'a> {
    pub id: u32,
    pub class: &'a str,
}

fn too_many_similar(target: &str) -> String {
    format!("Too many names are similar to {target} to look it up")
}

/// The name and the class of an entity for links in the game.
pub fn seen_in_game(entity: &Entity) -> Option<(&str, &str)> {
    let seen = in_game(entity, None).filter(|seen| !seen.hidden)?;
    Some((seen.name, seen.class))
}

/// Why the build cannot use a link that needs exactly one entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildProblem {
    Missing,
    WithoutPosition,
    Several,
}

/// The entities that the build could use for a link.
type InBuild = Rc<[(u32, Usable)]>;

/// The game looks for the name first and only then for the class. Different
/// targets that find the same entities give the same value.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Reached {
    pub(super) by_class: bool,
    pub(super) found: Found,
}

impl Reached {
    /// Whether nothing has the name, so that the class counts.
    pub fn is_by_class(&self) -> bool {
        self.by_class
    }
}

/// Everything in a map that links can find.
pub struct Findable<'a> {
    names: NameIndex<'a, Holder<'a>>,
    classes: NameIndex<'a, Holder<'a>>,
    /// Everything that the build finds under a name, in any place.
    in_build: NameIndex<'a, &'a Entity>,
    found_by_build: RefCell<HashMap<(Lookup, String), InBuild>>,
    /// Whether anything has a name like this target.
    is_name: RefCell<HashMap<String, bool>>,
    first: HashMap<(bool, Range<usize>), Option<Holder<'a>>>,
}

impl<'a> Findable<'a> {
    pub fn in_map(document: &'a Document) -> Self {
        Self::in_vmf(document.vmf())
    }

    pub fn in_vmf(vmf: &'a Vmf) -> Self {
        Self::in_order(vmf, &vmf.entities)
    }

    pub(super) fn in_order(vmf: &'a Vmf, entities: impl IntoIterator<Item = &'a Entity>) -> Self {
        let visible = entities
            .into_iter()
            .enumerate()
            .filter_map(|(place, entity)| {
                let found = in_game(entity, None).filter(|found| !found.hidden)?;
                let place = (found.is_overlay, place);
                let holder = Holder {
                    id: entity.id,
                    place,
                    class: found.class,
                };
                Some((found, holder))
            });
        let visible = visible.collect::<Vec<_>>();
        let in_build = vmf.entities.iter();
        let in_build = in_build.filter(|entity| !light::is_left_out(entity));
        let named = visible.iter().map(|(found, holder)| (found.name, *holder));
        let classes = visible.iter().map(|(found, holder)| (found.class, *holder));
        Self {
            names: named.collect(),
            classes: classes.collect(),
            in_build: in_build
                .filter_map(|entity| Some((entity.properties.get("targetname")?, entity)))
                .collect(),
            found_by_build: RefCell::default(),
            is_name: RefCell::default(),
            first: HashMap::new(),
        }
    }

    pub(super) fn reached(
        &self,
        target: &str,
        classes: bool,
        work: &mut Work,
    ) -> Result<Reached, String> {
        let named = self.names.find(target, work)?;
        let by_class = named.is_empty() && classes;
        Ok(Reached {
            by_class,
            found: if by_class {
                self.classes.find(target, work)?
            } else {
                named
            },
        })
    }

    pub(super) fn holders<'s>(
        &'s self,
        reached: &'s Reached,
    ) -> impl Iterator<Item = &'s Holder<'a>> + use<'s, 'a> {
        let index = if reached.by_class {
            &self.classes
        } else {
            &self.names
        };
        index.holders(&reached.found)
    }

    pub(super) fn classes_found(&self, target: &str, work: &mut Work) -> Result<Found, String> {
        self.classes.find(target, work)
    }

    pub(super) fn first(
        &mut self,
        reached: &Reached,
        work: &mut Work,
    ) -> Result<Option<Holder<'a>>, String> {
        let mut first: Option<Holder<'a>> = None;
        for range in &reached.found {
            let question = (reached.by_class, range.clone());
            let in_range = if let Some(&known) = self.first.get(&question) {
                known
            } else {
                let part = Reached {
                    by_class: reached.by_class,
                    found: vec![range.clone()],
                };
                work.charge(self.holders(&part).count())?;
                let first = self.holders(&part).min_by_key(|holder| holder.place);
                let first = first.copied();
                self.first.insert(question, first);
                first
            };
            first = first
                .into_iter()
                .chain(in_range)
                .min_by_key(|holder| holder.place);
        }
        Ok(first)
    }

    /// Who the build finds for a link. For some brush entities only the build
    /// can tell whether they count.
    pub(super) fn build_finds(&self, reference: &Reference) -> InBuild {
        let question = (reference.lookup, reference.target.clone());
        let mut known = self.found_by_build.borrow_mut();
        let found = known.entry(question).or_insert_with(|| {
            let named = self.in_build.named(&reference.target).iter();
            let found = named.map(|entity| {
                let recipient = Recipient::of(entity);
                (entity.id, reference.lookup.use_of(recipient))
            });
            found.filter(|(_, usable)| *usable != Usable::No).collect()
        });
        Rc::clone(found)
    }

    pub fn problem_in_build(&self, reference: &Reference) -> Option<BuildProblem> {
        let found = self.build_finds(reference);
        let mut certain = found
            .iter()
            .filter(|(_, usable)| *usable != Usable::BuildDecides);
        match (certain.next(), certain.next()) {
            (Some(_), Some(_)) => Some(BuildProblem::Several),
            (Some((_, Usable::WithoutPosition)), None) => Some(BuildProblem::WithoutPosition),
            (None, _) if found.is_empty() => Some(BuildProblem::Missing),
            _ => None,
        }
    }

    /// What an output with this target reaches.
    pub fn by_output(&self, target: &str) -> Result<Reached, String> {
        let reached = self.reached(target, true, &mut Work::new());
        reached.map_err(|_| too_many_similar(target))
    }

    pub fn count(&self, reached: &Reached) -> usize {
        let entries = match reached.by_class {
            true => self.classes.entries(&reached.found),
            false => self.names.entries(&reached.found),
        };
        entries.map(|(_, holders)| holders.len()).sum()
    }

    /// The reached entities in the order of the map.
    pub fn targets(&self, reached: &Reached) -> Vec<Target<'a>> {
        let mut holders = self.holders(reached).collect::<Vec<_>>();
        holders.sort_unstable_by_key(|holder| holder.place.1);
        let targets = holders.into_iter().map(|holder| Target {
            id: holder.id,
            class: holder.class,
        });
        targets.collect()
    }

    /// Every name that outputs can find, with everyone who has it.
    pub fn names(&self) -> impl Iterator<Item = (&'a str, Target<'a>)> {
        let names = self.names.all();
        names.flat_map(|(name, holders)| {
            holders.iter().map(move |holder| {
                let target = Target {
                    id: holder.id,
                    class: holder.class,
                };
                (name, target)
            })
        })
    }

    /// What a link could reach in the game.
    pub fn by_link(&self, reference: &Reference) -> Result<Reached, String> {
        let target = &reference.target;
        let reached = self.reached(target, reference.finds_classes, &mut Work::new());
        reached.map_err(|_| too_many_similar(target))
    }

    /// Whether a link that also looks for classes finds this class: the game
    /// does so only if nothing has such a name.
    fn finds_class(&self, class: &str, target: &str, work: &mut Work) -> Result<bool, String> {
        Ok(link_finds(class, target) && !self.finds_name(target, work)?)
    }

    fn finds_name(&self, target: &str, work: &mut Work) -> Result<bool, String> {
        if let Some(&known) = self.is_name.borrow().get(target) {
            return Ok(known);
        }
        let finds = !self.names.find(target, work)?.is_empty();
        self.is_name.borrow_mut().insert(target.to_owned(), finds);
        Ok(finds)
    }
}

/// An entity that links may lead to.
pub(crate) struct Destination<'a> {
    pub(super) id: u32,
    pub(super) name: &'a str,
    pub(super) recipient: Recipient,
    /// Nothing finds a hidden entity by its class.
    class: Option<&'a str>,
    is_built: bool,
}

impl<'a> Destination<'a> {
    pub(crate) fn of(entity: &'a Entity) -> Self {
        let visible = in_game(entity, None).filter(|found| !found.hidden);
        Self {
            id: entity.id,
            name: entity.properties.get("targetname").unwrap_or_default(),
            recipient: Recipient::of(entity),
            class: visible.map(|found| found.class),
            is_built: !light::is_left_out(entity),
        }
    }

    pub(super) fn is_built(&self) -> bool {
        self.is_built
    }

    pub(crate) fn is_in_game(&self) -> bool {
        self.class.is_some()
    }

    pub(super) fn is_found_by_class(
        &self,
        findable: &Findable<'_>,
        target: &str,
        work: &mut Work,
    ) -> Result<bool, String> {
        self.class
            .map_or(Ok(false), |class| findable.finds_class(class, target, work))
    }

    /// Whether an output with this target reaches the entity.
    pub(crate) fn is_reached(
        &self,
        findable: &Findable<'_>,
        target: &str,
        work: &mut Work,
    ) -> Result<bool, String> {
        Ok(self.is_in_game() && link_finds(self.name, target)
            || self.is_found_by_class(findable, target, work)?)
    }
}
