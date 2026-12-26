use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use source_formats::fgd::{Catalog, Class};
use source_formats::vmf::Entity;

mod batch;
mod build_links;
mod checked;
mod compiled_map;
mod findable;
mod kept_links;
mod name_index;
pub(crate) use batch::Work;
pub use batch::{
    BulkRenamePlan, EntityNameChange, MAX_BULK_RENAME_ENTITIES, MAX_BULK_RENAME_MAP_ENTITIES,
    apply_many, plan_many,
};
use build_links::BuildLinks;
pub use checked::{
    CollapseCatalog, admit_collapse_snapshot, admit_snapshot_storage, has_incoming_checked,
    is_too_large_to_copy,
};
pub use compiled_map::{CompiledMap, Expansion, InstanceRecipient, Placement};
pub(crate) use findable::Destination;
pub use findable::{BuildProblem, Findable, Reached, Target, seen_in_game};
pub use kept_links::{MapBefore, keep_path_names, keep_recipients, keep_restored_links};
use name_index::Found;
pub(crate) use name_index::NameIndex;

use crate::light::{self, Usable};
use crate::{Document, EditError, Transaction, connections, instance_order};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Location {
    Property {
        index: usize,
        key: String,
    },
    Connection {
        index: usize,
        output: String,
        field: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lookup {
    Game,
    LightAim,
    LightingOrigin,
}

impl Lookup {
    fn of(classname: Option<&str>, key: &str) -> Self {
        let is = |known: &str| classname.is_some_and(|name| name.eq_ignore_ascii_case(known));
        if key.eq_ignore_ascii_case("target") && (is("light_spot") || is("light_environment")) {
            Self::LightAim
        } else if key.eq_ignore_ascii_case("lightingorigin")
            && (is("prop_static") || is("prop_detail") || is("detail_prop"))
        {
            Self::LightingOrigin
        } else {
            Self::Game
        }
    }

    fn use_of(self, recipient: Recipient) -> Usable {
        match self {
            Self::Game if recipient.exists_in_game => Usable::Yes,
            Self::Game => Usable::No,
            Self::LightAim => recipient.as_aim,
            Self::LightingOrigin => recipient.as_lighting_origin,
        }
    }

    fn accepts(self, recipient: Recipient) -> bool {
        self.use_of(recipient) != Usable::No
    }

    /// Whether a link with this text finds the name.
    fn reaches(self, name: &str, target: &str) -> bool {
        if self != Self::Game {
            return !name.is_empty() && name == target;
        }
        connections::link_finds(name, target)
    }

    fn surely_accepts(self, recipient: Recipient) -> bool {
        matches!(
            self.use_of(recipient),
            Usable::Yes | Usable::WithoutPosition
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) struct Recipient {
    exists_in_game: bool,
    as_aim: Usable,
    as_lighting_origin: Usable,
}

impl Recipient {
    pub(crate) fn of(entity: &Entity) -> Self {
        Self::named(
            entity,
            entity.properties.get("targetname").unwrap_or_default(),
        )
    }

    fn named(entity: &Entity, name: &str) -> Self {
        let class = entity.classname().unwrap_or_default();
        Self {
            exists_in_game: light::class_in_game(class, name).is_some(),
            as_aim: light::usable_as_aim(entity),
            as_lighting_origin: light::usable_as_lighting_origin(entity),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub source: u32,
    pub location: Location,
    pub value: String,
    pub target: String,
    pub span: Range<usize>,
    pub declared: bool,
    /// At least one recipient takes the text as a name.
    pub read_as_name: bool,
    /// The game also looks for a class if nothing has the name.
    pub finds_classes: bool,
    pub certain: bool,
    pub reason: String,
    pub hidden: bool,
    pub lookup: Lookup,
    accepts_parameter: bool,
}

impl Reference {
    pub(crate) fn picks_one(&self) -> bool {
        !matches!(self.location, Location::Connection { field: 0, .. })
    }

    pub(crate) fn is_property(&self, name: &str) -> bool {
        matches!(&self.location, Location::Property { key, .. } if key.eq_ignore_ascii_case(name))
    }

    pub(crate) fn accepts(&self, recipient: Recipient) -> bool {
        self.lookup.accepts(recipient)
    }

    pub(crate) fn surely_accepts(&self, recipient: Recipient) -> bool {
        self.lookup.surely_accepts(recipient)
    }

    pub fn is_resolved_in_game(&self) -> bool {
        self.lookup == Lookup::Game && self.target.starts_with('!')
    }

    pub fn reaches(&self, name: &str) -> bool {
        if self.lookup == Lookup::Game && !self.read_as_name {
            return !name.is_empty() && name.eq_ignore_ascii_case(&self.target);
        }
        self.lookup.reaches(name, &self.target)
    }

    /// Everyone whose name this link uses, whether or not they can be used.
    pub(crate) fn holders_in<'s, T>(
        &self,
        index: &'s NameIndex<'_, T>,
        work: &mut Work,
    ) -> Result<Vec<&'s T>, String> {
        let holders = if self.lookup != Lookup::Game {
            index.named(&self.target).iter().collect::<Vec<_>>()
        } else if self.is_resolved_in_game() {
            Vec::new()
        } else {
            let found = index.find(&self.target, work)?;
            work.charge(found.iter().map(ExactSizeIterator::len).sum())?;
            let entries = index.entries(&found);
            let entries = entries.filter(|(name, _)| {
                self.read_as_name
                    || name.len() == self.target.len() && name.eq_ignore_ascii_case(&self.target)
            });
            entries.flat_map(|(_, holders)| holders).collect()
        };
        work.charge(holders.len().saturating_add(1))?;
        Ok(holders)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Same,
    Wider { others: usize },
    Added,
    Left { others: usize, joined: usize },
    Fewer,
    Lost,
}

impl Reach {
    pub fn reason(self, reference: &Reference, name: &str) -> String {
        let named = |count: usize| {
            if count == 1 {
                format!("the other entity named {name}")
            } else {
                format!("the {count} other entities named {name}")
            }
        };
        match self {
            Self::Same => "It reaches the same entities as before.".into(),
            Self::Wider { .. } | Self::Added if reference.lookup != Lookup::Game => {
                format!("Several entities will be named {name}, but the build needs exactly one.")
            }
            Self::Wider { .. } | Self::Added if reference.picks_one() => {
                format!("Several entities will be named {name}. The game may use only one of them.")
            }
            Self::Wider { others } => format!("It will also reach {}.", named(others)),
            Self::Added => format!("It already uses {name}, so it will reach this entity too."),
            Self::Left { others, joined: 0 } => format!("It stays with {}.", named(others)),
            Self::Left { others, joined } => format!(
                "It stays with {} and will also reach {}.",
                named(others),
                if joined == 1 {
                    "1 entity that gets this name".into()
                } else {
                    format!("{joined} entities that get this name")
                }
            ),
            Self::Fewer => {
                format!("It reaches every {name}, so it will no longer reach this entity.")
            }
            Self::Lost if reference.lookup != Lookup::Game => {
                format!("The build would find no entity named {name} that it can use here.")
            }
            Self::Lost => {
                format!("No visible entity would be named {name}, so it would reach nothing.")
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Change {
    pub reference: Reference,
    pub replacement: String,
    pub after: String,
    pub changed: bool,
    pub review: bool,
    pub reach: Reach,
    pub reason: String,
}

impl Change {
    fn unchanged(reference: Reference) -> Self {
        Self {
            replacement: reference.target.clone(),
            after: reference.value.clone(),
            changed: false,
            review: false,
            reach: Reach::Same,
            reason: if reference.read_as_name {
                "Unchanged; this reference continues to resolve".into()
            } else {
                reference.reason.clone()
            },
            reference,
        }
    }

    /// A link that stands in the way of the new names.
    fn in_the_way(reference: Reference) -> Self {
        Self {
            reach: Reach::Lost,
            reason: "This link is in the way of the new name.".into(),
            ..Self::to_check(reference)
        }
    }

    /// A text that may be a link.
    fn to_check(reference: Reference) -> Self {
        Self {
            review: true,
            reason: reference.reason.clone(),
            ..Self::unchanged(reference)
        }
    }
}

#[derive(Debug, Clone)]
pub struct RenamePlan {
    pub revision: u64,
    pub entity: u32,
    pub old_name: String,
    pub new_name: String,
    pub entities: Vec<u32>,
    pub joined: Vec<u32>,
    pub joined_in_instances: usize,
    pub left: Vec<u32>,
    pub left_in_instances: usize,
    pub references: Vec<Change>,
    /// The file of an instance can change while the plan is reviewed.
    pub recipients_in_instances: Vec<InstanceRecipient>,
    pub error: Option<String>,
}

impl RenamePlan {
    pub fn count_joined(&self) -> usize {
        self.joined.len() + self.joined_in_instances
    }

    pub fn count_left(&self) -> usize {
        self.left.len() + self.left_in_instances
    }

    /// Lists the link that is in the way of the new name.
    pub fn show_link(&mut self, link: Option<Reference>) {
        let is_listed = |link: &Reference| {
            let mut listed = self.references.iter().map(|change| &change.reference);
            listed.any(|listed| listed.source == link.source && listed.location == link.location)
        };
        if let Some(link) = link.filter(|link| !is_listed(link)) {
            self.references.push(Change::in_the_way(link));
        }
    }
}

fn name_error(name: &str) -> Option<String> {
    if name.trim().is_empty() || name != name.trim() {
        Some("Enter a nonempty name without leading or trailing whitespace".into())
    } else if name.starts_with('!')
        || name.contains(['*', ',', '"'])
        || name.chars().any(char::is_control)
    {
        Some("Names cannot contain wildcards, commas, quotes or controls, or start with !".into())
    } else {
        None
    }
}

fn follows_path(classname: &str) -> bool {
    ["path_corner", "path_track", "func_train", "func_tracktrain"]
        .iter()
        .any(|known| classname.eq_ignore_ascii_case(known))
}

pub(crate) fn is_path_node(entity: &Entity) -> bool {
    entity.classname().is_some_and(|class| {
        ["path_corner", "path_track"]
            .iter()
            .any(|known| class.eq_ignore_ascii_case(known))
    })
}

pub(crate) fn needs_own_name(entity: &Entity) -> bool {
    entity.classname().is_some_and(follows_path)
}

pub fn check_name_text(name: &str) -> Result<(), String> {
    name_error(name)
        .filter(|_| !name.is_empty())
        .map_or(Ok(()), Err)
}

pub fn check_new_name(document: &Document, classname: &str, name: &str) -> Result<(), String> {
    check_name_text(name)?;
    let mut holders = document.vmf().entities.iter().filter_map(|entity| {
        let mut others = entity.properties.get_all("targetname");
        let other = others.find(|other| batch::one_link_can_reach_both(other, name))?;
        Some((entity, other))
    });
    let clash = if name.is_empty() {
        None
    } else if follows_path(classname) {
        holders.next()
    } else {
        holders.find(|(entity, _)| needs_own_name(entity))
    };
    clash.map_or(Ok(()), |(_, other)| Err(shared_path_name(name, other)))
}

pub fn check_new_classes(
    document: &Document,
    names: &BTreeMap<u32, &str>,
    classes: &BTreeMap<u32, &str>,
) -> Result<(), String> {
    keeps_path_names(document, names, classes)
}

pub(crate) fn shared_path_name(name: &str, other: &str) -> String {
    let clash = if name.eq_ignore_ascii_case(other) {
        format!("{name} would be the name of several entities")
    } else {
        format!("The game can mix up the names {name} and {other}")
    };
    format!("{clash}. Path nodes and trains need a name of their own")
}

fn keeps_path_names(
    document: &Document,
    after_names: &BTreeMap<u32, &str>,
    after_classes: &BTreeMap<u32, &str>,
) -> Result<(), String> {
    let mut similar = BTreeMap::<Vec<u8>, Vec<(&Entity, &str)>>::new();
    for entity in &document.vmf().entities {
        let new_name = after_names.get(&entity.id).copied();
        let stored = entity
            .properties
            .get_all("targetname")
            .filter(|_| new_name.is_none());
        for name in new_name.into_iter().chain(stored) {
            if !name.is_empty() {
                similar
                    .entry(connections::native_name_key(name))
                    .or_default()
                    .push((entity, name));
            }
        }
    }
    let changes_name = |entity: &Entity| {
        after_names
            .get(&entity.id)
            .is_some_and(|name| entity.properties.get("targetname").unwrap_or_default() != *name)
    };
    let will_need_own_name = |entity: &Entity| {
        after_classes
            .get(&entity.id)
            .map_or_else(|| needs_own_name(entity), |class| follows_path(class))
    };
    let joins_path = |entity: &Entity| will_need_own_name(entity) && !needs_own_name(entity);
    for holders in similar.values().filter(|holders| holders.len() > 1) {
        let renamed = holders
            .iter()
            .filter(|(entity, _)| changes_name(entity))
            .take(2)
            .collect::<Vec<_>>();
        for &(path, name) in holders
            .iter()
            .filter(|(entity, _)| will_need_own_name(entity))
        {
            let is_other = |(other, _): &&(&Entity, &str)| other.id != path.id;
            let clash = if changes_name(path) || joins_path(path) {
                holders.iter().find(is_other)
            } else {
                renamed.iter().copied().find(is_other)
            };
            if let Some((_, other_name)) = clash {
                return Err(shared_path_name(name, other_name));
            }
        }
    }
    Ok(())
}

pub fn reference_kind(kind: &str) -> bool {
    matches!(kind, "target_destination" | "target_name_or_class")
}

pub fn is_bomb_mount(classname: Option<&str>, key: &str) -> bool {
    key.eq_ignore_ascii_case("bomb_mount_target")
        && classname.is_some_and(|name| name.eq_ignore_ascii_case("func_bomb_target"))
}

pub fn is_script_group(class: &str, key: &str) -> bool {
    // CS:S exposes group slot 15 as Group16.
    class.eq_ignore_ascii_case("logic_script")
        && key.split_at_checked(5).is_some_and(|(prefix, slot)| {
            prefix.eq_ignore_ascii_case("group")
                && matches!(
                    slot.as_bytes(),
                    [b'0', b'0'..=b'9'] | [b'1', b'0'..=b'4' | b'6']
                )
        })
}

pub fn builtin_target(classname: Option<&str>, key: &str) -> Option<&'static str> {
    if key.eq_ignore_ascii_case("target") && classname.is_some_and(follows_path) {
        Some("Built-in linked path target")
    } else if key.eq_ignore_ascii_case("altpath")
        && classname.is_some_and(|name| name.eq_ignore_ascii_case("path_track"))
    {
        Some("Built-in path branch target")
    } else if is_bomb_mount(classname, key) {
        Some("Bomb mount target")
    } else if classname.is_some_and(|class| is_script_group(class, key)) {
        Some("Script group target")
    } else if key.eq_ignore_ascii_case("BackgroundBModel")
        && classname.is_some_and(|class| class.eq_ignore_ascii_case("func_areaportalwindow"))
    {
        Some("Foreground window model")
    } else {
        match Lookup::of(classname, key) {
            Lookup::Game => None,
            Lookup::LightAim => Some("Light target"),
            Lookup::LightingOrigin => Some("Lighting origin"),
        }
    }
}

#[derive(Clone, Copy)]
enum BorrowedLocation<'a> {
    Property {
        index: usize,
        key: &'a str,
    },
    Connection {
        index: usize,
        output: &'a str,
        field: usize,
    },
}

struct BorrowedReference<'a> {
    source: u32,
    location: BorrowedLocation<'a>,
    value: &'a str,
    target: &'a str,
    span: Range<usize>,
    declared: bool,
    read_as_name: bool,
    finds_classes: bool,
    certain: bool,
    reason: &'a str,
    hidden: bool,
    lookup: Lookup,
    accepts_parameter: bool,
}

impl BorrowedReference<'_> {
    fn to_owned(&self) -> Reference {
        Reference {
            source: self.source,
            location: match self.location {
                BorrowedLocation::Property { index, key } => Location::Property {
                    index,
                    key: key.into(),
                },
                BorrowedLocation::Connection {
                    index,
                    output,
                    field,
                } => Location::Connection {
                    index,
                    output: output.into(),
                    field,
                },
            },
            value: self.value.into(),
            target: self.target.into(),
            span: self.span.clone(),
            declared: self.declared,
            read_as_name: self.read_as_name,
            finds_classes: self.finds_classes,
            certain: self.certain,
            reason: self.reason.into(),
            hidden: self.hidden,
            lookup: self.lookup,
            accepts_parameter: self.accepts_parameter,
        }
    }
}

impl BorrowedReference<'_> {
    fn leads_to(
        &self,
        destination: &Destination<'_>,
        findable: &Findable<'_>,
        work: &mut Work,
    ) -> Result<bool, String> {
        let is_name_used = self.uses_name_of(destination);
        if self.lookup != Lookup::Game {
            return Ok(is_name_used && destination.is_built());
        }
        if !self.read_as_name {
            return Ok(is_name_used);
        }
        Ok(is_name_used && destination.is_in_game()
            || self.finds_classes && destination.is_found_by_class(findable, self.target, work)?)
    }

    /// Also counts what the game cannot reach at the moment.
    fn may_lead_to(
        &self,
        destination: &Destination<'_>,
        findable: &Findable<'_>,
        work: &mut Work,
    ) -> Result<bool, String> {
        Ok(self.uses_name_of(destination)
            || self.lookup == Lookup::Game
                && self.read_as_name
                && self.finds_classes
                && destination.is_found_by_class(findable, self.target, work)?)
    }

    fn uses_name_of(&self, destination: &Destination<'_>) -> bool {
        let name = destination.name;
        if self.lookup != Lookup::Game {
            return self.lookup.accepts(destination.recipient)
                && self.lookup.reaches(name, self.target);
        }
        if self.declared && self.target == "!self" {
            return self.source == destination.id;
        }
        if !self.read_as_name {
            return !name.is_empty() && self.target.eq_ignore_ascii_case(name);
        }
        self.lookup.reaches(name, self.target)
    }
}

fn properties_work(entity: &Entity, key: &str) -> usize {
    entity.properties.0.iter().fold(0usize, |work, (name, _)| {
        work.saturating_add(name.len())
            .saturating_add(key.len())
            .saturating_add(1)
    })
}

struct ScanWork<'a> {
    remaining: usize,
    checkpoint: Option<&'a mut dyn FnMut() -> Result<(), String>>,
}

impl ScanWork<'_> {
    fn properties(&mut self, entity: &Entity, key: &str) -> Result<(), String> {
        if self.checkpoint.is_some() {
            self.charge(properties_work(entity, key))?;
        }
        Ok(())
    }

    fn charge(&mut self, amount: usize) -> Result<(), String> {
        if let Some(checkpoint) = &mut self.checkpoint {
            checkpoint()?;
            self.remaining = self
                .remaining
                .checked_sub(amount)
                .ok_or("Reference inspection exceeds its work limit")?;
        }
        Ok(())
    }
}

/// Recipients that are not in the scanned map itself.
#[derive(Default)]
pub(crate) struct Others<'a> {
    /// The name and the class of each one.
    entities: Vec<(&'a str, &'a str)>,
    /// The scanned entities get names of their own beside them.
    are_separate: bool,
}

impl<'a> Others<'a> {
    pub(crate) fn in_instances(in_instances: &'a [InstanceRecipient]) -> Self {
        let entities = in_instances.iter().filter_map(|child| {
            let class = child.class_in_game.as_deref()?;
            Some((child.name.as_str(), class))
        });
        Self {
            entities: entities.collect(),
            are_separate: false,
        }
    }

    /// Everything in the map that the scanned objects come to.
    pub(crate) fn at_destination(
        destination: &'a Document,
        in_instances: &'a [InstanceRecipient],
        keeps_names: bool,
    ) -> Self {
        let mut others = Self::in_instances(in_instances);
        let entities = destination.vmf().entities.iter();
        let in_game = entities.filter_map(|entity| batch::in_game(entity, None));
        let in_game = in_game.filter(|entity| !entity.hidden);
        others
            .entities
            .extend(in_game.map(|entity| (entity.name, entity.class)));
        others.are_separate = !keeps_names;
        others
    }
}

/// What the scan has to know about the entities that links lead to.
struct LinkTargets<'a> {
    document: &'a Document,
    others: &'a Others<'a>,
    all_classes: Option<HashSet<String>>,
    in_game: Option<InGameEntities<'a>>,
    search: Work,
    classes: HashMap<(Place, Range<usize>), Rc<BTreeSet<&'a str>>>,
    recipients: HashMap<FoundIn, Rc<Recipients<'a>>>,
    names_taken: HashMap<(FoundIn, String), NameTakers>,
}

/// Where the game looks for a target, in this order. Every entry holds a class.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Names,
    OtherNames,
    Classes,
}

#[derive(Default)]
struct InGameEntities<'a> {
    names: NameIndex<'a, &'a str>,
    other_names: NameIndex<'a, &'a str>,
    classes: NameIndex<'a, &'a str>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FoundIn {
    place: Place,
    found: Found,
}

impl<'a> InGameEntities<'a> {
    fn new(document: &'a Document, others: &Others<'a>) -> Self {
        let entities = document.vmf().entities.iter();
        let in_game = entities.filter_map(|entity| batch::in_game(entity, None));
        let in_game = in_game.filter(|entity| !entity.hidden);
        let mut own = in_game
            .map(|entity| (entity.name, entity.class))
            .collect::<Vec<_>>();
        let are_separate = others.are_separate;
        let mut others = others.entities.clone();
        if !are_separate {
            own.append(&mut others);
        }
        let classes = own.iter().chain(&others).map(|(_, class)| *class);
        let classes = classes.collect::<BTreeSet<_>>().into_iter();
        let named = |entities: Vec<(&'a str, &'a str)>| {
            let named = entities.into_iter().filter(|(name, _)| !name.is_empty());
            named.collect()
        };
        Self {
            classes: classes.map(|class| (class, class)).collect(),
            names: named(own),
            other_names: named(others),
        }
    }

    fn place(&self, place: Place) -> &NameIndex<'a, &'a str> {
        match place {
            Place::Names => &self.names,
            Place::OtherNames => &self.other_names,
            Place::Classes => &self.classes,
        }
    }

    fn reached(&self, target: &str, search: &mut Work) -> Result<FoundIn, String> {
        for place in [Place::Names, Place::OtherNames] {
            let found = self.place(place).find(target, search)?;
            if !found.is_empty() {
                return Ok(FoundIn { place, found });
            }
        }
        let place = Place::Classes;
        let found = self.classes.find(target, search)?;
        Ok(FoundIn { place, found })
    }
}

/// The definitions of all recipients.
#[derive(Default)]
struct Recipients<'a> {
    known: Vec<&'a Class>,
    all_known: bool,
}

/// Which recipients of an output take the parameter as a name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NameTakers {
    None,
    Some,
    All,
}

impl<'a> LinkTargets<'a> {
    fn new(document: &'a Document, others: &'a Others<'a>) -> Self {
        Self {
            document,
            others,
            all_classes: None,
            in_game: None,
            search: Work::new(),
            classes: HashMap::new(),
            recipients: HashMap::new(),
            names_taken: HashMap::new(),
        }
    }

    fn charge_all(&self, key: &str, work: &mut ScanWork<'_>) -> Result<(), String> {
        for entity in &self.document.vmf().entities {
            work.properties(entity, key)?;
        }
        Ok(())
    }

    fn has_class(&mut self, class: &str, work: &mut ScanWork<'_>) -> Result<bool, String> {
        if self.all_classes.is_none() {
            self.charge_all("classname", work)?;
            let entities = self.document.vmf().entities.iter();
            let classes = entities.filter_map(|entity| entity.classname());
            self.all_classes = Some(classes.map(str::to_ascii_lowercase).collect());
        }
        work.charge(class.len())?;
        let classes = self.all_classes.as_ref();
        Ok(classes.is_some_and(|classes| classes.contains(&class.to_ascii_lowercase())))
    }

    fn prepare(&mut self, work: &mut ScanWork<'_>) -> Result<(), String> {
        if self.in_game.is_none() {
            self.charge_all("targetname", work)?;
            self.charge_all("classname", work)?;
            work.charge(self.others.entities.len())?;
            self.in_game = Some(InGameEntities::new(self.document, self.others));
        }
        Ok(())
    }

    fn reached(&mut self, target: &str) -> Result<FoundIn, String> {
        let in_game = self.in_game.as_ref();
        let in_game = in_game.ok_or("The entities of the map are missing")?;
        in_game.reached(target, &mut self.search)
    }

    fn classes(&mut self, reached: &FoundIn) -> Result<BTreeSet<&'a str>, String> {
        let mut classes = BTreeSet::new();
        let in_game = self.in_game.as_ref();
        let in_game = in_game.ok_or("The entities of the map are missing")?;
        for range in &reached.found {
            let question = (reached.place, range.clone());
            let in_range = if let Some(known) = self.classes.get(&question) {
                known.clone()
            } else {
                let index = in_game.place(reached.place);
                let range = std::slice::from_ref(range);
                for (_, holders) in index.entries(range) {
                    self.search.charge(holders.len() + 1)?;
                }
                let in_range = Rc::new(index.holders(range).copied().collect::<BTreeSet<_>>());
                self.classes.insert(question, in_range.clone());
                in_range
            };
            self.search.charge(in_range.len() + 1)?;
            classes.extend(in_range.iter().copied());
        }
        Ok(classes)
    }

    fn recipients(
        &mut self,
        reached: &FoundIn,
        classes: BTreeSet<&'a str>,
        lookup: &impl Fn(&str, &mut ScanWork<'_>) -> Result<Option<&'a Class>, String>,
        work: &mut ScanWork<'_>,
    ) -> Result<Rc<Recipients<'a>>, String> {
        if let Some(recipients) = self.recipients.get(reached) {
            return Ok(recipients.clone());
        }
        let mut known = Vec::new();
        let total = classes.len();
        for class in classes {
            known.extend(lookup(class, work)?);
        }
        let recipients = Rc::new(Recipients {
            all_known: known.len() == total,
            known,
        });
        self.recipients.insert(reached.clone(), recipients.clone());
        Ok(recipients)
    }

    /// Which recipients of an output declare that this input takes a name.
    fn name_takers(
        &mut self,
        source: &Entity,
        (target, input): (&str, &str),
        lookup: &impl Fn(&str, &mut ScanWork<'_>) -> Result<Option<&'a Class>, String>,
        work: &mut ScanWork<'_>,
    ) -> Result<NameTakers, String> {
        work.charge(target.len().saturating_add(input.len()))?;
        if target.starts_with('!') {
            let class = source.classname().filter(|_| !source.hidden);
            let class = class.filter(|_| target == "!self");
            let class = class.map(|class| lookup(class, work)).transpose()?;
            let recipients = Recipients {
                known: class.into_iter().flatten().collect(),
                all_known: true,
            };
            return takers_among(&recipients, input, work);
        }
        self.prepare(work)?;
        let Ok(reached) = self.reached(target) else {
            return Ok(NameTakers::Some);
        };
        let question = (reached, input.to_ascii_lowercase());
        if let Some(&known) = self.names_taken.get(&question) {
            return Ok(known);
        }
        let Ok(classes) = self.classes(&question.0) else {
            return Ok(NameTakers::Some);
        };
        let recipients = self.recipients(&question.0, classes, lookup, work)?;
        let takers = takers_among(&recipients, input, work)?;
        self.names_taken.insert(question, takers);
        Ok(takers)
    }
}

fn takers_among(
    recipients: &Recipients<'_>,
    input: &str,
    work: &mut ScanWork<'_>,
) -> Result<NameTakers, String> {
    let mut takers = 0;
    for class in &recipients.known {
        work.charge(class.inputs.iter().fold(0usize, |sum, known| {
            sum.saturating_add(known.name.len())
                .saturating_add(input.len())
                .saturating_add(1)
        }))?;
        let mut inputs = class.inputs.iter();
        let known = inputs.find(|known| known.name.eq_ignore_ascii_case(input));
        takers += usize::from(known.is_some_and(|known| reference_kind(&known.kind)));
    }
    Ok(if takers == 0 {
        NameTakers::None
    } else if recipients.all_known && takers == recipients.known.len() {
        NameTakers::All
    } else {
        NameTakers::Some
    })
}

const SOMETIMES_A_NAME: &str =
    "Only some of the recipients take this text as a name. It stays unchanged; check it.";

fn scan_visit<'a>(
    document: &'a Document,
    others: &'a Others<'a>,
    class: &impl Fn(&str) -> Option<&'a Class>,
    catalog_work: (usize, usize),
    work: &mut ScanWork<'_>,
    wanted: &dyn Fn(&str) -> bool,
    visit: &mut impl FnMut(BorrowedReference<'_>, &mut ScanWork<'_>) -> Result<bool, String>,
) -> Result<bool, String> {
    let lookup = |name: &str, work: &mut ScanWork<'_>| {
        work.charge(
            catalog_work
                .0
                .saturating_add(catalog_work.1.saturating_mul(name.len())),
        )?;
        Ok::<_, String>(class(name))
    };
    let checked = work.checkpoint.is_some();
    let mut targets = LinkTargets::new(document, others);
    for entity in &document.vmf().entities {
        work.properties(entity, "classname")?;
        let classname = entity.classname();
        let class = classname
            .map(|name| lookup(name, work))
            .transpose()?
            .flatten();
        for (index, (key, value)) in entity.properties.0.iter().enumerate() {
            if let Some(class) = class.filter(|_| checked) {
                work.charge(class.properties.iter().fold(0usize, |sum, property| {
                    sum.saturating_add(property.name.len())
                        .saturating_add(key.len())
                        .saturating_add(1)
                }))?;
            } else {
                work.charge(1)?;
            }
            let property = class.and_then(|class| class.property(key));
            let builtin = builtin_target(classname, key);
            if key.eq_ignore_ascii_case("targetname")
                || key.eq_ignore_ascii_case("classname")
                || builtin.is_none()
                    && property.is_some_and(|property| property.kind == "target_source")
                || value.is_empty()
            {
                continue;
            }
            work.charge(value.len().saturating_add(key.len()))?;
            let accepts_parameter = builtin.is_some()
                && classname.is_some_and(|class| {
                    crate::instance_parameters::accepts_target_parameter(class, key)
                });
            if accepts_parameter && light::parameter_name(value).is_some() {
                continue;
            }
            let parent = key.eq_ignore_ascii_case("parentname");
            let target = if parent {
                value
                    .split_once(',')
                    .map_or(value.as_str(), |(name, _)| name)
            } else {
                value
            };
            if !wanted(target) {
                continue;
            }
            let finds_classes =
                property.is_some_and(|property| property.kind == "target_name_or_class");
            let declared = parent
                || builtin.is_some()
                || property.is_some_and(|property| reference_kind(&property.kind));
            let mut certain = declared;
            let mut reason = if let Some(label) = builtin {
                label
            } else if certain {
                property.map_or("Parent reference", |property| property.label.as_str())
            } else {
                "Text match; this property is not declared as an entity reference"
            };
            if builtin.is_some() {
                work.properties(entity, "classname")?;
                work.properties(entity, key)?;
                if entity.properties.get_all("classname").count() != 1
                    || entity.properties.get_all(key).count() != 1
                {
                    certain = false;
                    reason = "Duplicate classname or target field; review manually";
                }
            }
            if property.is_some_and(|property| property.read_only) {
                certain = false;
                reason = "Read-only FGD property; review manually";
            }
            if finds_classes && targets.has_class(target, work)? {
                certain = false;
                reason = "May address an entity class rather than a name; review manually";
            }
            if visit(
                BorrowedReference {
                    source: entity.id,
                    location: BorrowedLocation::Property { index, key },
                    value,
                    target,
                    span: 0..target.len(),
                    declared,
                    read_as_name: declared,
                    finds_classes,
                    certain,
                    reason,
                    hidden: entity.hidden,
                    lookup: Lookup::of(classname, key),
                    accepts_parameter,
                },
                work,
            )? {
                return Ok(true);
            }
        }
        for (index, connection) in entity.connections.iter().flatten().enumerate() {
            work.charge(
                connection
                    .value
                    .len()
                    .saturating_add(connection.output.len())
                    .saturating_add(1),
            )?;
            let separator = connections::separator(connection);
            let fields: Vec<_> = connection.value.split(separator).take(6).collect();
            for field in [0, 2] {
                let Some(target) = fields
                    .get(field)
                    .filter(|target| !target.is_empty() && wanted(target))
                else {
                    continue;
                };
                let takers = if fields.len() != 5 {
                    NameTakers::None
                } else if field == 0 || fields[1].eq_ignore_ascii_case("SetParent") {
                    NameTakers::All
                } else {
                    targets.name_takers(entity, (fields[0], fields[1]), &lookup, work)?
                };
                let certain = takers == NameTakers::All;
                let start = fields[..field]
                    .iter()
                    .map(|value| value.len() + separator.len_utf8())
                    .sum();
                if visit(
                    BorrowedReference {
                        source: entity.id,
                        location: BorrowedLocation::Connection {
                            index,
                            output: &connection.output,
                            field,
                        },
                        value: &connection.value,
                        target,
                        span: start..start + target.len(),
                        declared: field == 0 || certain,
                        read_as_name: field == 0 || takers != NameTakers::None,
                        finds_classes: field == 0,
                        certain,
                        reason: if fields.len() != 5 {
                            "Malformed imported connection; review manually"
                        } else if field == 0 {
                            "Output target"
                        } else if certain {
                            "Entity reference in the input parameter"
                        } else if takers == NameTakers::Some {
                            SOMETIMES_A_NAME
                        } else {
                            "Parameter text match; its reference semantics are unknown"
                        },
                        hidden: entity.hidden,
                        lookup: Lookup::Game,
                        accepts_parameter: false,
                    },
                    work,
                )? {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

pub fn scan(document: &Document, catalog: &Catalog) -> Vec<Reference> {
    scan_beside(document, &Others::default(), catalog)
}

/// Outputs of the document can also lead to the others.
pub(crate) fn scan_beside(
    document: &Document,
    others: &Others<'_>,
    catalog: &Catalog,
) -> Vec<Reference> {
    collect(document, others, catalog, &|_| true, &|_| true)
}

fn scan_targets(
    document: &Document,
    catalog: &Catalog,
    wanted: &dyn Fn(&str) -> bool,
) -> Vec<Reference> {
    collect(document, &Others::default(), catalog, wanted, &|_| true)
}

fn collect(
    document: &Document,
    others: &Others<'_>,
    catalog: &Catalog,
    wanted: &dyn Fn(&str) -> bool,
    keep: &dyn Fn(&BorrowedReference<'_>) -> bool,
) -> Vec<Reference> {
    let mut references = Vec::new();
    let mut work = ScanWork {
        remaining: 0,
        checkpoint: None,
    };
    scan_visit(
        document,
        others,
        &|name| catalog.class(name),
        (0, 0),
        &mut work,
        wanted,
        &mut |reference, _| {
            if keep(&reference) {
                references.push(reference.to_owned());
            }
            Ok(false)
        },
    )
    .expect("Unbounded reference collection is infallible");
    references
}

pub(crate) const TOO_MANY_INCOMING: &str =
    "Too many links with similar names to find the ones that lead here";

pub fn incoming(
    map: &CompiledMap<'_>,
    catalog: &Catalog,
    target: u32,
) -> Result<Vec<Reference>, String> {
    let entity = map.own_entity(target).ok_or("Entity no longer exists")?;
    let findable = map.findable();
    let destination = Destination::of(entity);
    let work = RefCell::new(Work::new());
    let failed = Cell::new(false);
    let leads_here = |reference: &BorrowedReference<'_>| {
        let leads = reference.leads_to(&destination, &findable, &mut work.borrow_mut());
        leads.unwrap_or_else(|_| {
            failed.set(true);
            false
        })
    };
    let others = Others::default();
    let references = collect(map.document(), &others, catalog, &|_| true, &leads_here);
    if failed.get() {
        return Err(TOO_MANY_INCOMING.into());
    }
    Ok(map.own_links(references))
}

pub fn plan(
    map: &CompiledMap<'_>,
    catalog: &Catalog,
    entity: u32,
    new_name: &str,
    group: bool,
) -> Result<RenamePlan, String> {
    plan_with_changes(map, catalog, entity, new_name, group, None)
}

pub fn plan_with_changes(
    map: &CompiledMap<'_>,
    catalog: &Catalog,
    entity: u32,
    new_name: &str,
    group: bool,
    changed: Option<&Entity>,
) -> Result<RenamePlan, String> {
    let document = map.document();
    let source = map.own_entity(entity).ok_or("Entity no longer exists")?;
    let old_name = source
        .properties
        .get("targetname")
        .unwrap_or_default()
        .to_owned();
    let shared: Vec<_> = document
        .vmf()
        .entities
        .iter()
        .filter_map(|entity| {
            entity
                .properties
                .get("targetname")
                .filter(|name| !name.is_empty() && name.eq_ignore_ascii_case(&old_name))
                .map(|name| (entity.id, name))
        })
        .collect();
    let members = if group && !shared.is_empty() {
        let own = shared.iter().filter(|(id, _)| !map.is_in_instance(*id));
        own.copied().collect::<Vec<_>>()
    } else {
        vec![(entity, old_name.as_str())]
    };
    let entities = members.iter().map(|&(id, _)| id).collect::<Vec<_>>();
    let after_names = entities
        .iter()
        .map(|&id| (id, new_name))
        .collect::<BTreeMap<_, _>>();
    let after_classes: BTreeMap<_, _> = changed
        .and_then(Entity::classname)
        .filter(|class| source.classname() != Some(class))
        .map(|class| (entity, class))
        .into_iter()
        .collect();
    let changing = members.iter().any(|&(_, name)| name != new_name);
    let clearing = new_name.is_empty();
    let mut error = if let Some(error) = name_error(new_name).filter(|_| !clearing) {
        Some(error)
    } else if entities.iter().any(|id| {
        let entity = document.entity(*id).unwrap();
        entity.properties.get_all("targetname").count() > 1
            || entity
                .classname()
                .and_then(|name| catalog.class(name))
                .and_then(|class| class.property("targetname"))
                .is_some_and(|property| {
                    property.read_only || !clearing && property.validate(new_name).is_err()
                })
    }) {
        Some("An entity has duplicate name fields or a name its definition does not allow. Fix it before renaming.".into())
    } else if changing && !clearing {
        keeps_path_names(document, &after_names, &after_classes).err()
    } else {
        None
    };
    let others_with_old_name = shared
        .iter()
        .map(|&(id, _)| id)
        .filter(|id| !after_names.contains_key(id))
        .collect::<Vec<_>>();
    let keeps_group = !others_with_old_name.is_empty() && batch::names_collide(&old_name, new_name);
    let joined = if changing && !clearing && error.is_none() {
        document
            .vmf()
            .entities
            .iter()
            .filter(|entity| !after_names.contains_key(&entity.id))
            .filter(|entity| {
                entity
                    .properties
                    .get_all("targetname")
                    .any(|name| batch::names_collide(name, new_name))
            })
            .map(|entity| entity.id)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let left = if keeps_group || !changing {
        Vec::new()
    } else {
        others_with_old_name.clone()
    };
    let joining = !joined.is_empty() && !keeps_group;
    let same_spelling = members.iter().all(|&(_, name)| name == members[0].1);
    let in_game = |ids: &[u32]| {
        let ids = ids.iter().copied().collect::<BTreeSet<_>>();
        let entities = document.vmf().entities.iter();
        entities
            .filter(|entity| ids.contains(&entity.id) && light::exists_in_game(entity))
            .map(|entity| (entity.id, light::is_left_out(entity)))
            .collect::<BTreeMap<_, _>>()
    };
    let reached_others = in_game(&others_with_old_name);
    let reached_left = if left.is_empty() {
        BTreeMap::new()
    } else {
        reached_others.clone()
    };
    let reached_joined = in_game(&joined);
    let reached_members = in_game(&entities);
    let joins_reached = joining && !reached_joined.is_empty();
    let enters_game = reached_members.is_empty()
        && light::class_in_game(
            changed.unwrap_or(source).classname().unwrap_or_default(),
            new_name,
        )
        .is_some();
    let is_reached = !reached_members.is_empty() || enters_game;
    let links_lose_everyone =
        !light::is_left_out(source) && reached_left.values().all(|&hidden| hidden);
    let member_ids = entities.iter().copied().collect::<BTreeSet<_>>();
    let mut joined_ids = reached_joined.keys().copied().collect::<BTreeSet<_>>();
    if enters_game {
        joined_ids.insert(entity);
    }
    let mut references = Vec::new();
    let mut needed_by = 0;
    let mut work = batch::Work::new();
    let mut build_links = BuildLinks::new(document, &after_names, changed);
    let after_plan = batch::After {
        names: &after_names,
        classes: &after_classes,
    };
    let class_moves = batch::ClassMoves::find(document, after_plan, &mut work)?;
    let compiled =
        instance_order::compiled_entities(document).map_err(|error| error.to_string())?;
    for reference in map.scan(catalog) {
        if reference.lookup != Lookup::Game {
            if !changing || error.is_some() {
                if members.iter().any(|&(_, name)| reference.reaches(name)) {
                    references.push(Change::unchanged(reference));
                }
            } else if let Some(link) = build_links.plan(&reference, &mut work)? {
                needed_by += usize::from(clearing && link.reach == Reach::Lost);
                references.push(link.into_change(reference, !old_name.is_empty()));
            }
            continue;
        }
        let exact = !old_name.is_empty() && reference.target.eq_ignore_ascii_case(&old_name);
        let is_loose_end = exact && reached_others.is_empty() && reached_joined.is_empty();
        if changing && !is_reached && reference.read_as_name && (clearing || !is_loose_end) {
            continue;
        }
        let old_match = connections::name_matches(&old_name, &reference.target);
        let new_match = connections::name_matches(new_name, &reference.target);
        let is_unchanged_alias =
            !changing && reference.read_as_name && reference.reaches(&old_name);
        let self_match = reference.declared
            && reference.target == "!self"
            && after_names.contains_key(&reference.source);
        let listed = exact
            || (reference.read_as_name && (old_match || new_match))
            || self_match
            || is_unchanged_alias;
        let check = changing
            && error.is_none()
            && reference.read_as_name
            && !reference.target.starts_with('!')
            && batch::affected(
                members.iter().map(|&(_, old)| (old, new_name)),
                &reference.target,
                &mut work,
            )?;
        if error.is_none() && !check && changing {
            match class_moves.plan(document, &reference, &mut work) {
                Ok(change) => references.extend(change),
                Err(refusal) => {
                    error = Some(refusal);
                    references.push(Change::in_the_way(reference));
                    continue;
                }
            }
        }
        if !listed && !check {
            continue;
        }
        let mut after = reference.value.clone();
        let mut review = false;
        let mut reach = Reach::Same;
        let mut reason = if reference.certain
            && exact
            && !reference.target.contains('*')
            && !reference.target.starts_with('!')
            && new_name != old_name
            && !clearing
            && reached_others.is_empty()
        {
            after.replace_range(reference.span.clone(), new_name);
            if joins_reached {
                review = true;
                reach = Reach::Wider {
                    others: reached_joined.len(),
                };
                reach.reason(&reference, new_name)
            } else if !same_spelling && reference.picks_one() && reached_members.len() > 1 {
                review = true;
                reach = Reach::Wider {
                    others: reached_members.len() - 1,
                };
                reach.reason(&reference, new_name)
            } else {
                reference.reason.clone()
            }
        } else if new_name == old_name || self_match {
            "Unchanged; this reference continues to resolve".into()
        } else if !reached_left.is_empty() && (exact || old_match) && !new_match {
            review = links_lose_everyone;
            reach = if links_lose_everyone {
                Reach::Lost
            } else {
                Reach::Left {
                    others: reached_left.len(),
                    joined: 0,
                }
            };
            let needed = exact && reference.certain && links_lose_everyone;
            needed_by += usize::from(clearing && needed);
            reach.reason(&reference, &old_name)
        } else if !reference.certain {
            review = true;
            reference.reason.clone()
        } else if clearing && exact {
            review = true;
            reach = Reach::Lost;
            needed_by += 1;
            reach.reason(&reference, &old_name)
        } else if old_match && new_match {
            if reference.target.contains('*') {
                "Wildcard left unchanged; it still matches the renamed group".into()
            } else {
                "Unchanged; this reference continues to resolve".into()
            }
        } else if joins_reached && new_match {
            let visible = reached_joined.values().filter(|&&hidden| !hidden).count();
            review = reference.picks_one() && visible <= 1;
            reach = Reach::Added;
            reach.reason(&reference, new_name)
        } else if reference.target.contains('*') {
            review = old_match != new_match;
            format!(
                "Wildcard left unchanged; the renamed group will {} this match",
                if new_match { "join" } else { "leave" }
            )
        } else {
            review = !old_name.is_empty();
            reach = Reach::Added;
            format!("It already uses {new_name}, so it will reach this entity.")
        };
        let changed = after != reference.value;
        let replacement = if changed { new_name } else { &reference.target };
        if check
            && !review
            && batch::first_recipient_moves(
                &compiled,
                after_plan,
                &reference,
                replacement,
                &mut work,
            )?
        {
            review = true;
            reason = batch::uses_another_first(replacement);
        }
        if check {
            let expected = if changed {
                &joined_ids
            } else if listed && (review || reach != Reach::Same) {
                &member_ids
            } else {
                &BTreeSet::new()
            };
            error = batch::check_recipients(
                document,
                after_plan,
                &reference,
                replacement,
                expected,
                &mut work,
            )
            .err();
        }
        let is_refused = check && error.is_some();
        if is_refused && !review {
            review = true;
            reason = reference.reason.clone();
        }
        if listed || is_refused {
            references.push(Change {
                replacement: replacement.into(),
                changed,
                reference,
                after,
                review,
                reach,
                reason,
            });
        }
    }
    if needed_by > 0 && error.is_none() {
        error = Some(format!(
            "{old_name} is still used by {needed_by} {}. Change {} first, or type another name.",
            if needed_by == 1 { "link" } else { "links" },
            if needed_by == 1 { "it" } else { "them" },
        ));
    }
    let mut final_values = BTreeMap::new();
    for change in references.iter().rev().filter(|change| change.changed) {
        let key = record_key(&change.reference);
        final_values
            .entry(key)
            .or_insert_with(|| change.reference.value.clone())
            .replace_range(change.reference.span.clone(), &change.replacement);
    }
    for change in &mut references {
        if let Some(value) = final_values.get(&record_key(&change.reference)) {
            change.after = value.clone();
        }
    }
    let own_and_others = |ids: Vec<u32>| {
        let is_own = |id: &u32| !map.is_in_instance(*id);
        let (own, others): (Vec<_>, Vec<_>) = ids.into_iter().partition(is_own);
        (own, others.len())
    };
    let (joined, joined_in_instances) = own_and_others(joined);
    let (left, left_in_instances) = own_and_others(left);
    Ok(RenamePlan {
        revision: document.revision(),
        entity,
        old_name,
        new_name: new_name.into(),
        entities,
        joined,
        joined_in_instances,
        left,
        left_in_instances,
        references,
        recipients_in_instances: map.recipients_in_instances(),
        error,
    })
}

fn record_key(reference: &Reference) -> (u32, bool, usize) {
    match reference.location {
        Location::Property { index, .. } => (reference.source, true, index),
        Location::Connection { index, .. } => (reference.source, false, index),
    }
}

fn checked_changes<'a>(
    document: &Document,
    changes: &'a [Change],
) -> Result<Vec<&'a Change>, EditError> {
    let mut records = BTreeMap::<_, &Change>::new();
    for change in changes.iter().filter(|change| change.changed) {
        if let Some(previous) = records.insert(record_key(&change.reference), change)
            && (previous.reference.value != change.reference.value
                || previous.after != change.after)
        {
            return Err(EditError::Invalid(
                "Reference plan contains inconsistent record changes".into(),
            ));
        }
        let entity = document
            .entity(change.reference.source)
            .ok_or_else(|| EditError::Invalid("Reference source no longer exists".into()))?;
        let value = match &change.reference.location {
            Location::Property { index, key } => entity
                .properties
                .0
                .get(*index)
                .filter(|(name, _)| name == key)
                .map(|(_, value)| value.as_str()),
            Location::Connection { index, output, .. } => entity
                .connections
                .as_ref()
                .and_then(|connections| connections.get(*index))
                .filter(|connection| &connection.output == output)
                .map(|connection| connection.value.as_str()),
        };
        if value != Some(change.reference.value.as_str()) {
            return Err(EditError::Invalid(
                "Reference changed; refresh the rename preview".into(),
            ));
        }
    }
    Ok(records.into_values().collect())
}

fn apply_changes(tx: &mut Transaction, changes: &[&Change]) -> Result<(), EditError> {
    for change in changes {
        let entity = tx.entity_mut(change.reference.source)?;
        let value = match &change.reference.location {
            Location::Property { index, key } => entity
                .properties
                .0
                .get_mut(*index)
                .filter(|(name, _)| name == key)
                .map(|(_, value)| value),
            Location::Connection { index, output, .. } => entity
                .connections
                .as_mut()
                .and_then(|connections| connections.get_mut(*index))
                .filter(|connection| &connection.output == output)
                .map(|connection| &mut connection.value),
        }
        .ok_or_else(|| {
            EditError::Invalid("Reference changed; refresh the rename preview".into())
        })?;
        value.clone_from(&change.after);
    }
    Ok(())
}

pub fn apply(
    tx: &mut Transaction,
    plan: &RenamePlan,
    accept_review: bool,
) -> Result<(), EditError> {
    if tx.document().revision() != plan.revision {
        return Err(EditError::Invalid(
            "Map changed; refresh the rename preview".into(),
        ));
    }
    if let Some(error) = &plan.error {
        return Err(EditError::Invalid(error.clone()));
    }
    if !accept_review && plan.references.iter().any(|change| change.review) {
        return Err(EditError::Invalid(
            "Review the marked references before applying".into(),
        ));
    }
    let changes = checked_changes(tx.document(), &plan.references)?;
    for id in &plan.entities {
        let entity = tx.entity_mut(*id)?;
        if !entity
            .properties
            .get("targetname")
            .unwrap_or_default()
            .eq_ignore_ascii_case(&plan.old_name)
        {
            return Err(EditError::Invalid(
                "Entity name changed; refresh the preview".into(),
            ));
        }
        if plan.new_name.is_empty() {
            entity.properties.remove("targetname");
        } else if entity.properties.get("targetname") != Some(plan.new_name.as_str()) {
            entity.properties.set("targetname", plan.new_name.clone());
        }
    }
    apply_changes(tx, &changes)
}
