use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::{Actor, Session, outside_changes::EditTarget};

mod edit;
mod provider;
pub use edit::Edit;
pub use provider::Provider;

pub(super) const DRAFT: &str = "ask_ai";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub provider: Provider,
    /// A model ID from this provider that supports chat and function calls.
    pub model: String,
    /// One request. A map summary and the current selection travel with this text.
    pub prompt: String,
}

#[derive(Default)]
pub(super) struct State {
    keys: BTreeMap<Provider, Zeroizing<String>>,
    serial: u64,
    current: Option<Turn>,
}

struct Turn {
    token: String,
    source: String,
    actor: Actor,
    target: Target,
    stage: Stage,
}

#[derive(PartialEq)]
struct Target {
    edit: EditTarget,
    faces: bool,
    grid: f64,
    content: u64,
    definitions: u64,
}

impl Target {
    fn capture(session: &Session) -> Self {
        Self {
            edit: session.edit_target(),
            faces: session.face_mode(),
            grid: session.spatial().grid_size,
            content: session.materials().generation(),
            definitions: session.definitions_serial(),
        }
    }

    fn check(&self, session: &Session) -> Result<(), String> {
        if self != &Self::capture(session) {
            return Err(
                "The map, selection, grid or content changed. Discard this reply and ask again."
                    .into(),
            );
        }
        Ok(())
    }
}

enum Stage {
    Waiting(oneshot::Receiver<Result<provider::Answer, String>>),
    Answer(String),
    Proposed {
        edit: Edit,
        text: String,
        review: String,
    },
    Failed(String),
}

impl State {
    pub(super) fn close_draft(&self) -> Option<Value> {
        let turn = self.current.as_ref()?;
        match turn.stage {
            Stage::Waiting(_) | Stage::Proposed { .. } => Some(json!({
                "token":turn.token, "waiting":matches!(turn.stage, Stage::Waiting(_))
            })),
            Stage::Answer(_) | Stage::Failed(_) => None,
        }
    }
}

#[derive(Serialize, Default)]
pub struct Report<'a> {
    pub token: &'a str,
    pub source: &'a str,
    pub waiting: bool,
    pub error: &'a str,
    pub answer: &'a str,
    pub review: &'a str,
    pub edit: Option<&'a Edit>,
}

impl Turn {
    fn report(&self) -> Report<'_> {
        let mut report = Report {
            token: &self.token,
            source: &self.source,
            ..Report::default()
        };
        match &self.stage {
            Stage::Waiting(_) => report.waiting = true,
            Stage::Answer(text) => report.answer = text,
            Stage::Failed(error) => report.error = error,
            Stage::Proposed { edit, text, review } => {
                report.answer = text;
                report.review = review;
                report.edit = Some(edit);
            }
        }
        report
    }
}

impl Session {
    pub fn has_ai_key(&self, provider: Provider) -> bool {
        self.assistant.keys.contains_key(&provider)
    }

    pub fn forget_ai_key(&mut self, provider: Provider) {
        self.assistant.keys.remove(&provider);
    }

    fn ai_available(&self) -> Result<(), String> {
        self.ensure_not_closing()?;
        if self.assistant.current.is_some() {
            return Err("Finish or dismiss the current AI request first.".into());
        }
        Ok(())
    }

    fn begin_ai_turn(&mut self, actor: Actor, source: String, stage: Stage) -> String {
        self.assistant.serial += 1;
        let token = format!(
            "ai:{}:{}:{}",
            self.buffer_review_scope, self.document_generation, self.assistant.serial
        );
        self.assistant.current = Some(Turn {
            token: token.clone(),
            source,
            actor,
            target: Target::capture(self),
            stage,
        });
        token
    }

    pub fn ask_ai(
        &mut self,
        actor: Actor,
        args: Ask,
        desktop_key: Option<&str>,
    ) -> Result<String, String> {
        self.ai_available()?;
        if args.prompt.trim().is_empty() || args.prompt.len() > 8192 {
            return Err("Enter a request of 1 to 8192 bytes.".into());
        }
        if args.model.is_empty()
            || args.model.len() > 128
            || !args
                .model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_:/".contains(&b))
        {
            return Err("Enter the exact model ID, without spaces.".into());
        }
        let provider = args.provider;
        let key = match desktop_key {
            Some(_) if actor != Actor::User => return Err("Desktop keys are private.".into()),
            Some("") => self
                .assistant
                .keys
                .get(&provider)
                .cloned()
                .ok_or("Enter an API key for this provider.")?,
            Some(value) => Zeroizing::new(value.to_owned()),
            None => {
                let variable = provider.variable();
                Zeroizing::new(std::env::var(variable).map_err(|_| {
                    format!("Set {variable} before starting HammeRR to authorize requests.")
                })?)
            }
        };
        let context = edit::context(self)?;
        let receiver = provider::start(&args, context, key.clone())?;
        if desktop_key.is_some() {
            self.assistant.keys.insert(provider, key);
        }
        let source = format!("{} · {}", provider.name(), args.model);
        Ok(self.begin_ai_turn(actor, source, Stage::Waiting(receiver)))
    }

    pub fn propose_ai_edit(&mut self, edit: Edit) -> Result<String, String> {
        self.ai_available()?;
        let review = edit.review(self)?;
        Ok(self.begin_ai_turn(
            Actor::Agent,
            "External MCP agent".into(),
            Stage::Proposed {
                edit,
                text: String::new(),
                review,
            },
        ))
    }

    fn ai_owner(&self, actor: Actor) -> Result<(), String> {
        if actor == Actor::Agent
            && self
                .assistant
                .current
                .as_ref()
                .is_some_and(|turn| turn.actor != actor)
        {
            return Err("A private desktop request is open. Finish it in Ask AI.".into());
        }
        Ok(())
    }

    pub fn ai_report(&mut self, actor: Actor) -> Result<Report<'_>, String> {
        self.ai_owner(actor)?;
        let Some(turn) = self.assistant.current.as_mut() else {
            return Ok(Report::default());
        };
        if let Stage::Waiting(receiver) = &mut turn.stage {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(oneshot::error::TryRecvError::Closed) => {
                    Some(Err("The AI worker stopped without a reply.".into()))
                }
                Err(oneshot::error::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                let mut turn = self.assistant.current.take().unwrap();
                turn.stage = result
                    .and_then(|answer| {
                        turn.target.check(self)?;
                        if let Some(edit) = answer.edit {
                            let review = edit.review(self)?;
                            Ok(Stage::Proposed {
                                edit,
                                text: answer.text,
                                review,
                            })
                        } else {
                            Ok(Stage::Answer(answer.text))
                        }
                    })
                    .unwrap_or_else(Stage::Failed);
                self.assistant.current = Some(turn);
            }
        }
        Ok(self.assistant.current.as_ref().unwrap().report())
    }

    fn check_ai_turn(&self, actor: Actor, token: &str) -> Result<(), String> {
        self.ensure_not_closing()?;
        self.ai_owner(actor)?;
        if self
            .assistant
            .current
            .as_ref()
            .is_none_or(|turn| turn.token != token)
        {
            return Err("The AI request changed or ended. Check Ask AI again.".into());
        }
        self.require_seen_draft(actor, DRAFT)
    }

    pub fn dismiss_ai(&mut self, actor: Actor, token: &str) -> Result<(), String> {
        self.check_ai_turn(actor, token)?;
        self.assistant.current = None;
        Ok(())
    }

    pub fn apply_ai_edit(&mut self, actor: Actor, token: &str) -> Result<Actor, String> {
        self.check_ai_turn(actor, token)?;
        let turn = self.assistant.current.take().unwrap();
        let result = (|| {
            let Stage::Proposed { edit, .. } = &turn.stage else {
                return Err("No edit is ready for review.".into());
            };
            turn.target.check(self)?;
            if !self.drafts().is_empty() {
                return Err(
                    "Finish or cancel the active editor draft before applying an AI edit.".into(),
                );
            }
            edit.review(self)?;
            let previous = self.log_tool.replace("apply_ai_edit".into());
            let result = edit.apply(self);
            self.log_tool = previous;
            result.map(|()| turn.actor)
        })();
        if result.is_err() {
            self.assistant.current = Some(turn);
        }
        result
    }
}
