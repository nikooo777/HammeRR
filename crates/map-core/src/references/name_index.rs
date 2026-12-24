use std::collections::BTreeMap;
use std::ops::Range;

use super::batch::Work;
use crate::connections::{bytes_taken_for, until_zero};

const STEP_WORK: usize = 4;

/// The names that a link reaches, as places in a [`NameIndex`].
pub(crate) type Found = Vec<Range<usize>>;

/// Finds the names that a link reaches without comparing it with all of them.
pub(crate) struct NameIndex<'a, T> {
    names: Vec<(&'a str, Vec<T>)>,
}

impl<T> Default for NameIndex<'_, T> {
    fn default() -> Self {
        Self { names: Vec::new() }
    }
}

impl<'a, T> FromIterator<(&'a str, T)> for NameIndex<'a, T> {
    fn from_iter<I: IntoIterator<Item = (&'a str, T)>>(holders: I) -> Self {
        let mut names = BTreeMap::<_, Vec<_>>::new();
        for (name, holder) in holders {
            let name = until_zero(name);
            if !name.is_empty() {
                names.entry(name).or_default().push(holder);
            }
        }
        Self {
            names: names.into_iter().collect(),
        }
    }
}

impl<'a, T> NameIndex<'a, T> {
    pub(super) fn names(&self) -> impl Iterator<Item = &'a str> {
        self.names.iter().map(|(name, _)| *name)
    }

    pub(super) fn all(&self) -> impl Iterator<Item = (&'a str, &[T])> {
        let names = self.names.iter();
        names.map(|(name, holders)| (*name, holders.as_slice()))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Finds the same names as [`crate::connections::event_name_matches`]. The game
    /// stops at a `*`, but it also takes one for a `J` or a line break.
    pub(crate) fn find(&self, target: &str, work: &mut Work) -> Result<Found, String> {
        let target = until_zero(target).as_bytes();
        let mut found = Vec::new();
        let all = 0..self.names.len();
        let mut open = vec![all];
        for (depth, &wanted) in target.iter().enumerate() {
            let mut continued = Vec::new();
            for range in open {
                let mut others = range.start;
                for byte in bytes_taken_for(wanted) {
                    work.charge(STEP_WORK)?;
                    let taken = self.continued(&range, depth, byte);
                    if wanted == b'*' {
                        found.push(others..taken.start);
                        others = taken.end;
                    }
                    if !taken.is_empty() {
                        continued.push(taken);
                    }
                }
                if wanted == b'*' {
                    found.push(others..range.end);
                }
            }
            open = continued;
            if open.is_empty() {
                break;
            }
        }
        for range in open {
            let ends_here = self.names[range.clone()].first();
            if ends_here.is_some_and(|(name, _)| name.len() == target.len()) {
                found.push(range.start..range.start + 1);
            }
        }
        found.retain(|range| !range.is_empty());
        found.sort_unstable_by_key(|range| range.start);
        Ok(found)
    }

    /// The part of `range`, whose names all begin alike, that goes on with `byte`.
    fn continued(&self, range: &Range<usize>, depth: usize, byte: u8) -> Range<usize> {
        let names = &self.names[range.clone()];
        let next = |(name, _): &(&str, Vec<T>)| name.as_bytes().get(depth).copied();
        let start = names.partition_point(|name| next(name) < Some(byte));
        let end = names.partition_point(|name| next(name) <= Some(byte));
        range.start + start..range.start + end
    }

    /// The names that were found, each with everyone who has it.
    pub(crate) fn entries<'s, 'f>(
        &'s self,
        found: &'f [Range<usize>],
    ) -> impl Iterator<Item = (&'a str, &'s [T])> + use<'s, 'f, 'a, T> {
        let all = &self.names;
        let names = found.iter().flat_map(|range| &all[range.clone()]);
        names.map(|(name, holders)| (*name, holders.as_slice()))
    }

    pub(super) fn holders<'s>(&'s self, found: &'s [Range<usize>]) -> impl Iterator<Item = &'s T> {
        self.entries(found).flat_map(|(_, holders)| holders)
    }

    /// Who has exactly this name.
    pub(super) fn named(&self, name: &str) -> &[T] {
        let place = self.names.binary_search_by_key(&name, |(name, _)| *name);
        place.map_or(&[], |place| &self.names[place].1)
    }
}
