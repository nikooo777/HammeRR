use std::collections::{BTreeMap, BTreeSet};

use source_formats::vmf::Entity;

use super::batch::Work;
use super::{Change, Lookup, Reach, Recipient, Reference};
use crate::{Document, light};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct BuildLink {
    pub(super) replacement: String,
    pub(super) reach: Reach,
    recipients_before: usize,
    pub(super) build_decides: bool,
    pub(super) breaks_the_build: bool,
}

impl BuildLink {
    pub(super) fn into_change(self, reference: Reference, had_name: bool) -> Change {
        let mut after = reference.value.clone();
        after.replace_range(reference.span.clone(), &self.replacement);
        let gains_first = self.reach == Reach::Added && self.recipients_before == 0;
        let review = match self.reach {
            _ if self.build_decides => true,
            Reach::Same | Reach::Left { .. } | Reach::Fewer => false,
            Reach::Wider { .. } | Reach::Lost => true,
            Reach::Added if gains_first => had_name,
            Reach::Added => self.recipients_before == 1,
        };
        let reason = if self.build_decides {
            "Only the build can tell which entities with this name have an origin. Check where this should lead.".into()
        } else if self.reach == Reach::Same {
            reference.reason.clone()
        } else if gains_first {
            format!(
                "It already uses {}, so it will reach this entity.",
                self.replacement
            )
        } else {
            self.reach.reason(&reference, &self.replacement)
        };
        Change {
            changed: after != reference.value,
            reference,
            replacement: self.replacement,
            after,
            review,
            reach: self.reach,
            reason,
        }
    }
}

fn name_before(entity: &Entity) -> &str {
    entity.properties.get("targetname").unwrap_or_default()
}

struct Candidate {
    id: u32,
    hidden: bool,
    recipient: Recipient,
}

type Candidates<'a> = BTreeMap<&'a str, Vec<Candidate>>;

#[derive(PartialEq, Eq)]
struct Recipients {
    sure: BTreeSet<u32>,
    doubtful: BTreeSet<u32>,
}

impl Recipients {
    fn is_empty(&self) -> bool {
        self.sure.is_empty() && self.doubtful.is_empty()
    }

    fn with(&self, doubtful: Doubtful) -> BTreeSet<u32> {
        match doubtful {
            Doubtful::Counted => self.sure.union(&self.doubtful).copied().collect(),
            Doubtful::Ignored => self.sure.clone(),
        }
    }
}

/// The build refuses a name that several entities have, so links with more
/// than one sure recipient do not work before the change either.
fn build_decides(before: &Recipients, after: &Recipients) -> bool {
    match before.sure.len() {
        0 => !before.doubtful.is_empty() && before != after,
        1 => before.sure == after.sure && !after.doubtful.is_subset(&before.doubtful),
        _ => false,
    }
}

type Question = (Lookup, bool, String);

const BEFORE: usize = 0;
const AFTER: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Doubtful {
    Counted,
    Ignored,
}

pub(super) struct BuildLinks<'a> {
    document: &'a Document,
    names: &'a BTreeMap<u32, &'a str>,
    changed: Option<&'a Entity>,
    changed_names: BTreeSet<&'a str>,
    candidates: Option<[Candidates<'a>; 2]>,
    loses_position: Option<u32>,
    planned: BTreeMap<Question, Option<BuildLink>>,
}

impl<'a> BuildLinks<'a> {
    pub(super) fn new(
        document: &'a Document,
        names: &'a BTreeMap<u32, &'a str>,
        changed: Option<&'a Entity>,
    ) -> Self {
        let renamed = names.iter().filter_map(|(&id, &name)| {
            let before = name_before(document.entity(id)?);
            (before != name || changed.is_some()).then_some([before, name])
        });
        Self {
            document,
            names,
            changed,
            changed_names: renamed.flatten().filter(|name| !name.is_empty()).collect(),
            candidates: None,
            loses_position: changed
                .filter(|changed| !light::has_position(changed))
                .filter(|changed| document.entity(changed.id).is_some_and(light::has_position))
                .map(|changed| changed.id),
            planned: BTreeMap::new(),
        }
    }

    pub(super) fn plan(
        &mut self,
        reference: &Reference,
        work: &mut Work,
    ) -> Result<Option<BuildLink>, String> {
        let link = self.resolve(reference, work)?;
        if reference.accepts_parameter
            && let Some(link) = &link
            && light::parameter_name(&link.replacement).is_some()
        {
            return Err(format!(
                "Renaming {} to {} would turn the link from entity {} into an instance parameter. Choose another name.",
                reference.target, link.replacement, reference.source
            ));
        }
        Ok(link)
    }

    fn resolve(
        &mut self,
        reference: &Reference,
        work: &mut Work,
    ) -> Result<Option<BuildLink>, String> {
        if !self.changed_names.contains(reference.target.as_str()) {
            return Ok(None);
        }
        let question = (
            reference.lookup,
            reference.certain,
            reference.target.clone(),
        );
        if let Some(known) = self.planned.get(&question) {
            return Ok(known.clone());
        }
        if self.candidates.is_none() {
            self.candidates = Some(self.find_candidates(work)?);
        }
        let visible = self.recipients(BEFORE, reference, &reference.target, false, work)?;
        let only_hidden = visible.is_empty();
        let before = if only_hidden {
            self.recipients(BEFORE, reference, &reference.target, true, work)?
        } else {
            visible
        };
        let counted = self.find(reference, &before, only_hidden, Doubtful::Counted, work)?;
        let ignored = self.find(reference, &before, only_hidden, Doubtful::Ignored, work)?;
        let mut link = match (counted, ignored) {
            (Some(counted), Some(_)) if before.sure.is_empty() => Some(counted),
            (counted, ignored) => ignored.or(counted),
        };
        if let Some(link) = &mut link {
            let after = self.recipients(AFTER, reference, &link.replacement, only_hidden, work)?;
            link.build_decides = build_decides(&before, &after);
            link.breaks_the_build = before.sure.len() == 1 && after.sure.len() > 1;
        }
        self.planned.insert(question, link.clone());
        Ok(link)
    }

    fn find_candidates(&self, work: &mut Work) -> Result<[Candidates<'a>; 2], String> {
        let entities = &self.document.vmf().entities;
        work.charge(entities.len().saturating_mul(2))?;
        let mut candidates = [Candidates::new(), Candidates::new()];
        for entity in entities {
            let before = name_before(entity);
            let after = self.names.get(&entity.id).copied().unwrap_or(before);
            let changed = self
                .changed
                .filter(|changed| changed.id == entity.id)
                .unwrap_or(entity);
            for (moment, name, entity) in [(BEFORE, before, entity), (AFTER, after, changed)] {
                if !self.changed_names.contains(name) {
                    continue;
                }
                let sides = entity.solids.iter().map(|solid| solid.sides.len());
                work.charge(sides.sum::<usize>().saturating_add(1))?;
                candidates[moment].entry(name).or_default().push(Candidate {
                    id: entity.id,
                    hidden: light::is_left_out(entity),
                    recipient: Recipient::named(entity, name),
                });
            }
        }
        Ok(candidates)
    }

    fn recipients(
        &self,
        moment: usize,
        reference: &Reference,
        name: &str,
        with_hidden: bool,
        work: &mut Work,
    ) -> Result<Recipients, String> {
        let candidates = self
            .candidates
            .as_ref()
            .ok_or("Rename candidates are missing")?;
        let named = candidates[moment].get(name).map_or(&[][..], Vec::as_slice);
        work.charge(named.len().saturating_add(1))?;
        let accepted = named
            .iter()
            .filter(|candidate| with_hidden || !candidate.hidden)
            .filter(|candidate| reference.lookup.accepts(candidate.recipient));
        let (sure, doubtful): (Vec<_>, Vec<_>) =
            accepted.partition(|candidate| reference.lookup.surely_accepts(candidate.recipient));
        let ids = |found: Vec<&Candidate>| found.iter().map(|candidate| candidate.id).collect();
        Ok(Recipients {
            sure: ids(sure),
            doubtful: ids(doubtful),
        })
    }

    fn find(
        &self,
        reference: &Reference,
        before: &Recipients,
        only_hidden: bool,
        doubtful: Doubtful,
        work: &mut Work,
    ) -> Result<Option<BuildLink>, String> {
        let target = reference.target.as_str();
        let mut recipients_after = |name: &str| {
            self.recipients(AFTER, reference, name, only_hidden, work)
                .map(|found| found.with(doubtful))
        };
        let before = before.with(doubtful);
        let after = recipients_after(target)?;
        if before == after {
            return Ok(None);
        }
        let needs_position = reference.lookup == Lookup::LightingOrigin;
        if needs_position && self.loses_position.is_some_and(|id| before.contains(&id)) {
            return Ok(Some(BuildLink {
                replacement: target.into(),
                reach: Reach::Lost,
                recipients_before: before.len(),
                build_decides: false,
                breaks_the_build: false,
            }));
        }
        let mut new_names = before
            .iter()
            .map(|id| self.names.get(id).copied().unwrap_or(target));
        let common = new_names
            .next()
            .filter(|name| !name.is_empty() && *name != target && reference.certain)
            .filter(|name| new_names.all(|other| other == *name));
        let reached = common
            .map(&mut recipients_after)
            .transpose()?
            .filter(|reached| before.iter().any(|id| reached.contains(id)));
        let (replacement, reach) = if let Some((name, reached)) = common.zip(reached) {
            let others = reached.len() - 1;
            let reach = if others == 0 {
                Reach::Same
            } else {
                Reach::Wider { others }
            };
            (name, reach)
        } else {
            let kept = before.intersection(&after).count();
            let reach = if kept == before.len() {
                Reach::Added
            } else if kept == 0 {
                Reach::Lost
            } else {
                Reach::Left {
                    others: kept,
                    joined: after.len() - kept,
                }
            };
            (target, reach)
        };
        Ok(Some(BuildLink {
            replacement: replacement.into(),
            reach,
            recipients_before: before.len(),
            build_decides: false,
            breaks_the_build: false,
        }))
    }
}
