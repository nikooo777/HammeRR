use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use map_core::Document;
use map_core::connections::{self, Spec};
use map_core::references::{self, CompiledMap, Findable, Target};
use serde::Serialize;
use source_formats::fgd::{Io, Property};

use super::similar_names::MissingNames;
use super::{Actor, Session};
use source_formats::vmf::{Connection, Entity};

mod batch;
pub use batch::{
    ConnectionBatchAction, ConnectionBatchDraft, ConnectionPatch, ConnectionRowTarget,
};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConnectionFields {
    pub output: String,
    pub target: String,
    pub input: String,
    pub parameter: String,
    pub delay: String,
    pub times: String,
}

impl ConnectionFields {
    fn from_raw(raw: &Connection) -> Self {
        let fields = raw.fields().collect::<Vec<_>>();
        let field = |index: usize| fields.get(index).copied().unwrap_or_default().to_owned();
        Self {
            output: raw.output.clone(),
            target: field(0),
            input: field(1),
            parameter: field(2),
            delay: field(3),
            times: field(4),
        }
    }

    pub fn spec(&self) -> Result<Spec, String> {
        Ok(Spec {
            output: self.output.trim().into(),
            target: self.target.trim().into(),
            input: self.input.trim().into(),
            parameter: self.parameter.clone(),
            delay: self
                .delay
                .trim()
                .parse()
                .map_err(|_| "Enter a delay in seconds")?,
            times: self
                .times
                .trim()
                .parse()
                .map_err(|_| "Enter -1 (unlimited) or a positive firing count")?,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionDraft {
    pub token: u64,
    pub source: u32,
    pub index: Option<usize>,
    pub fields: ConnectionFields,
    pub generation: u64,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch: Option<ConnectionBatchDraft>,
}

pub struct ConnectionRecord {
    pub source: u32,
    pub index: usize,
    pub raw: source_formats::vmf::Connection,
    pub spec: Option<Spec>,
    /// The first ones in the map.
    pub targets: Arc<[u32]>,
    pub target_count: usize,
    pub targets_in_instances: usize,
    pub warnings: Vec<String>,
    pub identity: String,
}

const MAX_LISTED_TARGETS: usize = 256;
const MAX_CLASS_WARNINGS: usize = 8;

/// How many entities all outputs together may reach in one look.
const MAX_REACHED: usize = 20_000_000;

const USUAL_OUTPUTS: [&str; 6] = [
    "OnPressed",
    "OnTrigger",
    "OnStartTouch",
    "OnMapSpawn",
    "OnOpen",
    "OnBreak",
];

fn usual_output(outputs: Vec<Io>) -> String {
    let usual = USUAL_OUTPUTS
        .iter()
        .find_map(|name| outputs.iter().find(|io| io.name.eq_ignore_ascii_case(name)));
    let own = || outputs.iter().find(|io| !io.name.starts_with("OnUser"));
    usual
        .or_else(own)
        .or(outputs.first())
        .map(|io| io.name.clone())
        .unwrap_or_default()
}

/// Who an output reaches.
#[derive(Default)]
pub(super) struct Reached<'a> {
    listed: Arc<[u32]>,
    own: usize,
    in_instances: usize,
    /// Each with the first entity that has it.
    classes: BTreeMap<&'a str, u32>,
}

impl<'a> Reached<'a> {
    fn of(map: &CompiledMap<'_>, targets: &[Target<'a>]) -> Self {
        let mut classes = BTreeMap::new();
        for target in targets {
            classes.entry(target.class).or_insert(target.id);
        }
        let ids = targets.iter().map(|target| target.id);
        let own = ids.filter(|id| !map.is_in_instance(*id));
        let count = own.clone().count();
        Self {
            listed: own.take(MAX_LISTED_TARGETS).collect(),
            own: count,
            in_instances: targets.len() - count,
            classes,
        }
    }

    pub(super) fn count(&self) -> usize {
        self.own + self.in_instances
    }
}

type Found<'a> = Result<Arc<Reached<'a>>, String>;

/// Looks up targets of outputs. Many outputs often reach the same entities.
pub(super) struct OutputTargets<'a> {
    map: &'a CompiledMap<'a>,
    findable: Findable<'a>,
    missing: MissingNames<'a>,
    known: RefCell<HashMap<String, Found<'a>>>,
    groups: RefCell<HashMap<references::Reached, Arc<Reached<'a>>>>,
    reached: Cell<usize>,
}

impl<'a> OutputTargets<'a> {
    pub(super) fn in_map(map: &'a CompiledMap<'a>, open: &'a Document) -> Self {
        Self {
            map,
            findable: map.findable(),
            missing: MissingNames::in_map(map, open),
            known: RefCell::default(),
            groups: RefCell::default(),
            reached: Cell::new(0),
        }
    }

    pub(super) fn findable(&self) -> &Findable<'a> {
        &self.findable
    }

    pub(super) fn missing(&self) -> &MissingNames<'a> {
        &self.missing
    }

    fn look_up(&self, target: &str) -> Found<'a> {
        let group = self.findable.by_output(target)?;
        if let Some(known) = self.groups.borrow().get(&group) {
            return Ok(known.clone());
        }
        let reached = self.reached.get() + self.findable.count(&group);
        if reached > MAX_REACHED {
            return Err(format!(
                "The outputs reach too many entities in all to look up {target}"
            ));
        }
        self.reached.set(reached);
        let targets = self.findable.targets(&group);
        let found = Arc::new(Reached::of(self.map, &targets));
        self.groups.borrow_mut().insert(group, found.clone());
        Ok(found)
    }

    pub(super) fn reached(&self, source: &'a Entity, target: &str) -> Found<'a> {
        if target.starts_with('!') {
            let itself = connections::itself(source).filter(|_| target == "!self");
            let itself = itself.into_iter().collect::<Vec<_>>();
            return Ok(Arc::new(Reached::of(self.map, &itself)));
        }
        if let Some(found) = self.known.borrow().get(target) {
            return found.clone();
        }
        let found = self.look_up(target);
        let mut known = self.known.borrow_mut();
        known.insert(target.to_owned(), found.clone());
        found
    }
}

impl Session {
    pub fn connection_serial(&self) -> u64 {
        self.connection_serial
    }

    pub fn connection_draft(&self) -> Option<&ConnectionDraft> {
        self.connection_draft.as_ref()
    }

    pub fn connection_draft_report(&self) -> serde_json::Value {
        if self
            .connection_draft
            .as_ref()
            .is_some_and(|draft| draft.batch.is_some())
        {
            return self.connection_batch_report();
        }
        let (error, warnings) = self.connection_draft_feedback();
        self.connection_draft().map_or(serde_json::Value::Null, |draft| {
            serde_json::json!({
                "handle": Self::edit_handle("connection_edit", self.check_connection_snapshot(draft.generation, draft.revision).is_ok().then_some(draft.token)),
                "source": crate::identity::id_string(map_core::ObjectId::Entity(draft.source)),
                "index": draft.index, "token": draft.token,
                "fields": draft.fields, "generation": draft.generation, "revision": draft.revision,
                "error": error, "warnings": warnings,
            })
        })
    }

    pub fn connection_outputs(&self, source: u32) -> Vec<Io> {
        self.document
            .entity(source)
            .and_then(|entity| entity.classname())
            .and_then(|name| self.definitions.class(name))
            .map(|class| class.outputs.clone())
            .unwrap_or_default()
    }

    pub fn connection_inputs(&self, source: u32, target: &str) -> Result<Vec<Io>, String> {
        let mut inputs = BTreeMap::new();
        let map = self.shown_map();
        let targets = OutputTargets::in_map(&map, &self.document);
        let reached = self.reached_by(&targets, source, target)?;
        for class in reached.classes.keys() {
            if let Some(class) = self.definitions.class(class) {
                for input in &class.inputs {
                    inputs
                        .entry(input.name.to_ascii_lowercase())
                        .or_insert_with(|| input.clone());
                }
            }
        }
        Ok(inputs.into_values().collect())
    }

    fn reached_by<'a>(
        &'a self,
        targets: &OutputTargets<'a>,
        source: u32,
        target: &str,
    ) -> Found<'a> {
        let source = self.document.entity(source);
        source.map_or_else(
            || Ok(Arc::default()),
            |source| targets.reached(source, target),
        )
    }

    pub fn connection_targets(&self, query: &str) -> Vec<(String, String)> {
        let map = self.shown_map();
        let own = self.document.vmf().entities.iter();
        let own = own
            .map(|entity| (entity.id, entity))
            .collect::<HashMap<_, _>>();
        let mut names: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, target) in map.findable().names() {
            let holder = match own
                .get(&target.id)
                .filter(|_| !map.is_in_instance(target.id))
            {
                Some(entity) => format!(
                    "{} · entity:{}",
                    entity.classname().unwrap_or("unknown class"),
                    entity.id
                ),
                None => format!("{} · in an instance", target.class),
            };
            names.entry(name.into()).or_default().push(holder);
        }
        let mut choices: Vec<_> = names
            .into_iter()
            .map(|(name, entities)| (name, entities.join("; ")))
            .collect();
        choices.extend([
            ("!self".into(), "The entity sending this output".into()),
            (
                "!activator".into(),
                "The entity that activated this event; resolved in game".into(),
            ),
            (
                "!caller".into(),
                "The caller of this event; resolved in game".into(),
            ),
            (
                "!player".into(),
                "The local player; resolved in game".into(),
            ),
        ]);
        let query = query.to_ascii_lowercase();
        choices.retain(|(name, description)| {
            name.to_ascii_lowercase().contains(&query)
                || description.to_ascii_lowercase().contains(&query)
        });
        choices
    }

    fn connection_warnings(&self, source: u32, spec: &Spec) -> Vec<String> {
        let map = self.shown_map();
        let targets = OutputTargets::in_map(&map, &self.document);
        let reached = self.reached_by(&targets, source, &spec.target);
        self.connection_feedback(&targets, source, spec, &reached)
    }

    fn connection_feedback(
        &self,
        targets: &OutputTargets<'_>,
        source: u32,
        spec: &Spec,
        reached: &Found<'_>,
    ) -> Vec<String> {
        let failed = reached.as_ref().err().cloned();
        let reached = reached.as_ref().ok().map(|reached| (targets, &**reached));
        let mut warnings = self.connection_feedback_with_targets(source, spec, true, reached);
        warnings.extend(failed);
        warnings
    }

    /// The problems of an output with their codes.
    pub(super) fn connection_problems<'a>(
        &'a self,
        targets: &OutputTargets<'a>,
        source: u32,
        spec: &Spec,
    ) -> Vec<(&'static str, String)> {
        let is_unknown = |reached: &Reached<'_>| {
            reached.count() == 0 && !targets.missing().is_certain() && !spec.target.starts_with('!')
        };
        let reached = match self.reached_by(targets, source, &spec.target) {
            Ok(reached) if is_unknown(&reached) => Err(targets.missing().message(&spec.target)),
            reached => reached,
        };
        let known = reached.as_ref().ok().map(|reached| (targets, &**reached));
        let warnings = self.connection_feedback_with_targets(source, spec, false, known);
        let warnings = warnings.into_iter().map(|warning| ("connection", warning));
        let unchecked = reached.err().map(|error| ("reference_unchecked", error));
        warnings.chain(unchecked).collect()
    }

    fn connection_feedback_with_targets(
        &self,
        source: u32,
        spec: &Spec,
        include_context: bool,
        reached: Option<(&OutputTargets<'_>, &Reached<'_>)>,
    ) -> Vec<String> {
        let check_definitions = include_context || self.definitions.classes().next().is_some();
        let mut warnings = Vec::new();
        if check_definitions
            && !self
                .connection_outputs(source)
                .iter()
                .any(|output| output.name.eq_ignore_ascii_case(&spec.output))
        {
            warnings.push(format!(
                "{} is not a known output of {}; check the spelling unless the game adds it",
                spec.output,
                self.document
                    .entity(source)
                    .and_then(|entity| entity.classname())
                    .unwrap_or("this entity")
            ));
        }
        if spec.target.starts_with('!') && spec.target != "!self" {
            if include_context {
                warnings.push(
                    "The game finds this target while playing, so its inputs cannot be checked here"
                        .into(),
                );
            }
        } else if let Some((targets, _)) = reached.filter(|(_, reached)| reached.count() == 0) {
            warnings.push(targets.missing().message(&spec.target));
        }
        let about_target = warnings.len();
        let classes = reached.iter().flat_map(|(_, reached)| &reached.classes);
        for (class, id) in classes.filter(|_| check_definitions) {
            let input = self.definitions.class(class).and_then(|class| {
                class
                    .inputs
                    .iter()
                    .find(|input| input.name.eq_ignore_ascii_case(&spec.input))
            });
            let Some(input) = input else {
                warnings.push(format!(
                    "{} is not a known input of {class}; check the spelling unless the game adds it",
                    spec.input,
                ));
                continue;
            };
            if !spec.parameter.is_empty() {
                if input.kind == "void" {
                    warnings.push(format!("{} takes no parameter (entity:{id})", input.name));
                } else {
                    let property = Property {
                        name: input.name.clone(),
                        kind: input.kind.clone(),
                        label: input.name.clone(),
                        description: input.description.clone(),
                        default: None,
                        choices: Vec::new(),
                        read_only: false,
                    };
                    if let Err(error) = property.validate(&spec.parameter) {
                        warnings.push(format!("entity:{id}: {error}"));
                    }
                }
            }
        }
        let about_classes = warnings.len() - about_target;
        if about_classes > MAX_CLASS_WARNINGS {
            warnings.truncate(about_target + MAX_CLASS_WARNINGS);
            warnings.push(format!(
                "{} more classes that {} reaches have the same problem",
                about_classes - MAX_CLASS_WARNINGS,
                spec.target
            ));
        }
        if include_context
            && self
                .document
                .entity(source)
                .is_some_and(|entity| entity.hidden)
        {
            warnings.push("This entity is hidden, so it is not in the compiled map".into());
        }
        warnings
    }

    pub fn connection_records(&self, source: u32) -> Result<Vec<ConnectionRecord>, String> {
        let entity = self
            .document
            .entity(source)
            .ok_or("Source entity no longer exists")?;
        let map = self.shown_map();
        let targets = OutputTargets::in_map(&map, &self.document);
        Ok(entity
            .connections
            .iter()
            .flatten()
            .enumerate()
            .map(|(index, raw)| self.connection_record(&targets, source, index, raw))
            .collect())
    }

    pub fn connection_record_at(
        &self,
        source: u32,
        index: usize,
    ) -> Result<ConnectionRecord, String> {
        let entity = self.document.entity(source);
        let connections = entity.and_then(|entity| entity.connections.as_ref());
        let raw = connections
            .and_then(|connections| connections.get(index))
            .ok_or("Connection no longer exists")?;
        let map = self.shown_map();
        let targets = OutputTargets::in_map(&map, &self.document);
        Ok(self.connection_record(&targets, source, index, raw))
    }

    fn connection_record<'a>(
        &'a self,
        targets: &OutputTargets<'a>,
        source: u32,
        index: usize,
        raw: &Connection,
    ) -> ConnectionRecord {
        let mut warnings = Vec::new();
        let target = raw.fields().next().unwrap_or_default();
        let reached = self.reached_by(targets, source, target);
        let spec = match connections::parse(raw) {
            Ok(spec) => {
                if let Err(error) = spec.validate(connections::separator(raw)) {
                    warnings.push(error);
                }
                warnings.extend(self.connection_feedback(targets, source, &spec, &reached));
                Some(spec)
            }
            Err(error) => {
                warnings.push(format!(
                    "Imported connection: {error}. Edit to repair it, or leave it unchanged."
                ));
                None
            }
        };
        let reached = reached.unwrap_or_default();
        ConnectionRecord {
            source,
            index,
            raw: raw.clone(),
            spec,
            targets: reached.listed.clone(),
            target_count: reached.own,
            targets_in_instances: reached.in_instances,
            warnings,
            identity: self.connection_row_identity(source, index, raw),
        }
    }

    pub fn incoming_connections(&self, target: u32) -> Result<Vec<ConnectionRecord>, String> {
        self.document
            .entity(target)
            .ok_or("Target entity no longer exists")?;
        let map = self.shown_map();
        let targets = OutputTargets::in_map(&map, &self.document);
        connections::incoming(&self.document, targets.findable(), target)?
            .into_iter()
            .map(|(source, index)| {
                let raw = self
                    .document
                    .entity(source)
                    .and_then(|entity| entity.connections.as_ref())
                    .and_then(|connections| connections.get(index))
                    .ok_or("Connection no longer exists")?;
                Ok(self.connection_record(&targets, source, index, raw))
            })
            .collect()
    }

    pub fn begin_connection_edit(
        &mut self,
        source: u32,
        index: Option<usize>,
    ) -> Result<(), String> {
        let entity = self
            .document
            .entity(source)
            .ok_or("Source entity no longer exists")?;
        let fields = if let Some(index) = index {
            let raw = entity
                .connections
                .as_deref()
                .unwrap_or_default()
                .get(index)
                .ok_or("Connection no longer exists")?;
            ConnectionFields::from_raw(raw)
        } else {
            ConnectionFields {
                output: usual_output(self.connection_outputs(source)),
                target: String::new(),
                input: String::new(),
                parameter: String::new(),
                delay: "0".into(),
                times: "-1".into(),
            }
        };
        self.connection_draft = Some(ConnectionDraft {
            token: self.connection_serial + 1,
            source,
            index,
            fields,
            generation: self.document_generation,
            revision: self.document.revision(),
            batch: None,
        });
        self.connection_serial += 1;
        Ok(())
    }

    pub fn update_connection_draft(&mut self, fields: ConnectionFields) -> Result<(), String> {
        if self
            .connection_draft
            .as_ref()
            .is_some_and(|draft| draft.batch.is_some())
        {
            return Err("Use the captured connection batch controls for this draft".into());
        }
        self.connection_draft
            .as_mut()
            .ok_or("Begin a connection edit first")?
            .fields = fields;
        self.connection_serial += 1;
        Ok(())
    }

    pub fn connection_draft_feedback(&self) -> (Option<String>, Vec<String>) {
        if self
            .connection_draft
            .as_ref()
            .is_some_and(|draft| draft.batch.is_some())
        {
            return self.connection_batch_feedback();
        }
        let Some(draft) = &self.connection_draft else {
            return (None, Vec::new());
        };
        let result = self
            .check_connection_snapshot(draft.generation, draft.revision)
            .and_then(|()| {
                let spec = draft.fields.spec()?;
                let separator = draft
                    .index
                    .and_then(|index| {
                        self.document
                            .entity(draft.source)?
                            .connections
                            .as_ref()?
                            .get(index)
                    })
                    .map_or(',', connections::separator);
                spec.validate(separator)?;
                Ok(spec)
            });
        match result {
            Ok(spec) => (None, self.connection_warnings(draft.source, &spec)),
            Err(error) => (Some(error), Vec::new()),
        }
    }

    pub fn check_connection_snapshot(&self, generation: u64, revision: u64) -> Result<(), String> {
        if generation != self.document_generation || revision != self.document.revision() {
            return Err(
                "Map changed. Cancel and choose the connection again before editing.".into(),
            );
        }
        Ok(())
    }

    pub fn check_connection_draft(&self, token: u64) -> Result<(), String> {
        if self
            .connection_draft
            .as_ref()
            .is_none_or(|draft| draft.token != token)
        {
            return Err("Connection draft changed. Choose the connection again.".into());
        }
        Ok(())
    }

    pub fn set_entity_connection(
        &mut self,
        actor: Actor,
        source: u32,
        index: Option<usize>,
        spec: &Spec,
    ) -> Result<usize, String> {
        self.edit(
            actor,
            if index.is_some() {
                "edit entity connection"
            } else {
                "add entity connection"
            },
            |tx| connections::set(tx, source, index, spec),
        )
    }

    pub fn delete_entity_connection(
        &mut self,
        actor: Actor,
        source: u32,
        index: usize,
    ) -> Result<(), String> {
        self.edit(actor, "delete entity connection", |tx| {
            connections::delete(tx, source, index)
        })
    }

    pub fn commit_connection_edit(&mut self, actor: Actor) -> Result<usize, String> {
        self.require_seen_draft(actor, "connections")?;
        let draft = self
            .connection_draft
            .clone()
            .ok_or("Begin a connection edit first")?;
        if draft.batch.is_some() {
            return Err("Use Apply captured connections for this draft".into());
        }
        self.check_connection_snapshot(draft.generation, draft.revision)?;
        let index =
            self.set_entity_connection(actor, draft.source, draft.index, &draft.fields.spec()?)?;
        self.cancel_connection_edit();
        Ok(index)
    }

    pub fn cancel_connection_edit(&mut self) {
        if self.connection_draft.take().is_some() {
            self.connection_serial += 1;
        }
    }
}
