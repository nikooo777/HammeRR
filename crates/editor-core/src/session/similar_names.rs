use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use map_core::Document;
use map_core::references::CompiledMap;

/// Comparing every wrong name with every other one could take very long.
const MAX_EFFORT: usize = 50_000_000;
const MAX_EDITS: usize = 2;

fn edits(left: &[char], right: &[char]) -> usize {
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = previous.clone();
    for (row, left) in left.iter().enumerate() {
        current[0] = row + 1;
        for (column, right) in right.iter().enumerate() {
            let substitution = previous[column] + usize::from(left != right);
            current[column + 1] = substitution
                .min(previous[column + 1] + 1)
                .min(current[column] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

fn in_lowercase(name: &str) -> Vec<char> {
    name.to_lowercase().chars().collect()
}

/// Names in lowercase, by their number of letters.
type ByLength<'a> = BTreeMap<usize, Vec<(Vec<char>, &'a str)>>;

/// Says that nothing has a name, and which one could be meant.
pub(super) struct MissingNames<'a> {
    names: BTreeSet<&'a str>,
    in_lowercase: OnceCell<ByLength<'a>>,
    is_certain: bool,
    messages: RefCell<HashMap<String, String>>,
    effort_left: Cell<usize>,
}

impl<'a> MissingNames<'a> {
    pub(super) fn in_map(map: &CompiledMap<'_>, open: &'a Document) -> Self {
        let entities = open.vmf().entities.iter();
        let visible = entities.filter(|entity| !entity.hidden);
        Self {
            names: visible
                .filter_map(|entity| entity.properties.get("targetname"))
                .collect(),
            in_lowercase: OnceCell::new(),
            is_certain: map.is_complete(),
            messages: RefCell::default(),
            effort_left: Cell::new(MAX_EFFORT),
        }
    }

    pub(super) fn is_used(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// Whether nothing in the built map has a name that was not found.
    pub(super) fn is_certain(&self) -> bool {
        self.is_certain
    }

    fn closest(&self, typed: &str) -> Option<&'a str> {
        let typed = in_lowercase(typed);
        let allowed = MAX_EDITS.min(typed.len() / 3);
        if allowed == 0 {
            return None;
        }
        let by_length = self.in_lowercase.get_or_init(|| {
            let mut by_length = ByLength::new();
            for name in &self.names {
                let letters = in_lowercase(name);
                let names = by_length.entry(letters.len()).or_default();
                names.push((letters, *name));
            }
            by_length
        });
        let lengths = typed.len() - allowed..=typed.len() + allowed;
        let mut closest = None;
        for (letters, name) in by_length.range(lengths).flat_map(|(_, names)| names) {
            let effort = letters.len() * typed.len();
            self.effort_left
                .set(self.effort_left.get().checked_sub(effort)?);
            let found = (edits(&typed, letters), *name);
            let is_similar = (1..=allowed).contains(&found.0);
            if is_similar && closest.is_none_or(|closest| found < closest) {
                closest = Some(found);
            }
        }
        closest.map(|(_, name)| name)
    }

    pub(super) fn message(&self, target: &str) -> String {
        if let Some(known) = self.messages.borrow().get(target) {
            return known.clone();
        }
        let message = if !self.is_certain {
            format!(
                "Nothing in this map is named {target}, and not all of its instances could be read"
            )
        } else if self.is_used(target) {
            format!("Only the build uses {target}. Nothing in the game has this name.")
        } else if let Some(name) = self.closest(target) {
            format!("Nothing is named {target}. Did you mean {name}?")
        } else {
            format!("Nothing is named {target}, unless the game creates it later")
        };
        let mut messages = self.messages.borrow_mut();
        messages.insert(target.to_owned(), message.clone());
        message
    }
}
