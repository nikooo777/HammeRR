use std::collections::BTreeMap;

use map_core::connections::{self, Spec};
use serde::Serialize;
use source_formats::fgd::{Io, Property};

use super::{Actor, Session};
use source_formats::vmf::Connection;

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
    pub targets: Vec<u32>,
    pub warnings: Vec<String>,
    pub identity: String,
}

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

    pub fn connection_inputs(&self, source: u32, target: &str) -> Vec<Io> {
        let mut inputs = BTreeMap::new();
        for id in connections::targets(&self.document, source, target) {
            if let Some(class) = self
                .document
                .entity(id)
                .and_then(|entity| entity.classname())
                .and_then(|name| self.definitions.class(name))
            {
                for input in &class.inputs {
                    inputs
                        .entry(input.name.to_ascii_lowercase())
                        .or_insert_with(|| input.clone());
                }
            }
        }
        inputs.into_values().collect()
    }

    pub(super) fn missing_target_message(&self, target: &str) -> String {
        let names = self
            .document
            .vmf()
            .entities
            .iter()
            .filter(|entity| !entity.hidden)
            .filter_map(|entity| entity.properties.get("targetname"));
        match super::similar_names::closest(target, names) {
            Some(name) => format!("Nothing is named {target}. Did you mean {name}?"),
            None => format!("Nothing is named {target}, unless the game creates it later"),
        }
    }

    pub fn connection_targets(&self, query: &str) -> Vec<(String, String)> {
        let mut names: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for entity in &self.document.vmf().entities {
            let name = entity.properties.get("targetname").unwrap_or_default();
            if !entity.hidden && !name.is_empty() {
                names.entry(name.into()).or_default().push(format!(
                    "{} · entity:{}",
                    entity.classname().unwrap_or("unknown class"),
                    entity.id
                ));
            }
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
        self.connection_feedback(source, spec, true)
    }

    pub(super) fn connection_problems(&self, source: u32, spec: &Spec) -> Vec<String> {
        self.connection_feedback(source, spec, false)
    }

    fn connection_feedback(&self, source: u32, spec: &Spec, include_context: bool) -> Vec<String> {
        let targets = connections::targets(&self.document, source, &spec.target);
        self.connection_feedback_with_targets(source, spec, include_context, &targets)
    }

    fn connection_feedback_with_targets(
        &self,
        source: u32,
        spec: &Spec,
        include_context: bool,
        targets: &[u32],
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
        } else if targets.is_empty() {
            warnings.push(self.missing_target_message(&spec.target));
        }
        for &id in targets {
            if !check_definitions {
                continue;
            }
            let class = self
                .document
                .entity(id)
                .and_then(|entity| entity.classname())
                .and_then(|name| self.definitions.class(name));
            let input = class.and_then(|class| {
                class
                    .inputs
                    .iter()
                    .find(|input| input.name.eq_ignore_ascii_case(&spec.input))
            });
            let Some(input) = input else {
                warnings.push(format!(
                    "{} is not a known input of {}; check the spelling unless the game adds it",
                    spec.input,
                    self.document
                        .entity(id)
                        .and_then(|entity| entity.classname())
                        .unwrap_or("the target")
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
        Ok(entity
            .connections
            .iter()
            .flatten()
            .enumerate()
            .map(|(index, raw)| self.connection_record(source, index, raw))
            .collect())
    }

    fn connection_record(&self, source: u32, index: usize, raw: &Connection) -> ConnectionRecord {
        let mut warnings = Vec::new();
        let targets = raw
            .fields()
            .next()
            .map(|target| connections::targets(&self.document, source, target))
            .unwrap_or_default();
        let spec = match connections::parse(raw) {
            Ok(spec) => {
                if let Err(error) = spec.validate(connections::separator(raw)) {
                    warnings.push(error);
                }
                warnings.extend(self.connection_warnings(source, &spec));
                Some(spec)
            }
            Err(error) => {
                warnings.push(format!(
                    "Imported connection: {error}. Edit to repair it, or leave it unchanged."
                ));
                None
            }
        };
        ConnectionRecord {
            source,
            index,
            raw: raw.clone(),
            spec,
            targets,
            warnings,
            identity: self.connection_row_identity(source, index, raw),
        }
    }

    pub fn incoming_connections(&self, target: u32) -> Result<Vec<ConnectionRecord>, String> {
        self.document
            .entity(target)
            .ok_or("Target entity no longer exists")?;
        connections::incoming(&self.document, target)
            .into_iter()
            .map(|(source, index)| {
                let raw = self
                    .document
                    .entity(source)
                    .and_then(|entity| entity.connections.as_ref())
                    .and_then(|connections| connections.get(index))
                    .ok_or("Connection no longer exists")?;
                Ok(self.connection_record(source, index, raw))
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
