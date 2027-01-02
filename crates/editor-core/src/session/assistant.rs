use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::{Actor, Session, outside_changes::EditTarget};

mod edit;
mod plan;
mod provider;
pub use edit::Edit;
pub use plan::Plan;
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
    /// Replace a completed plan with this follow-up. Include any desired text in prompt.
    pub results_token: Option<String>,
    /// Send the completed plan's PNG previews to the provider. Requires results_token.
    #[serde(default)]
    pub include_images: bool,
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
    saved: u64,
    settings: compiler::Options,
    drafts: super::document_close::Drafts,
}

impl Target {
    fn capture(session: &Session) -> Self {
        let mut drafts = session.visible_drafts();
        drafts.remove(DRAFT);
        Self {
            edit: session.edit_target(),
            faces: session.face_mode(),
            grid: session.spatial().grid_size,
            content: session.materials().generation(),
            definitions: session.definitions_serial(),
            saved: session.history_save_serial,
            settings: session.build_options(),
            drafts,
        }
    }

    fn check(&self, session: &Session) -> Result<(), String> {
        if self != &Self::capture(session) {
            return Err(
                "The map, selection, draft, save, settings or content changed. Ask again.".into(),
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
    Plan {
        plan: Plan,
        text: String,
        review: String,
    },
    Running(plan::Running),
    Done(plan::Output),
    Failed(String),
}

impl State {
    pub(super) fn replace_document(&mut self) {
        self.keys.clear();
        if let Some(Turn {
            stage: Stage::Running(running),
            ..
        }) = &self.current
        {
            running.stop();
            if running.owns_step() {
                return;
            }
        }
        self.current = None;
    }

    pub(super) fn close_draft(&self) -> Option<Value> {
        let turn = self.current.as_ref()?;
        match turn.stage {
            Stage::Waiting(_) | Stage::Proposed { .. } | Stage::Plan { .. } => Some(json!({
                "token":turn.token, "waiting":matches!(turn.stage, Stage::Waiting(_))
            })),
            Stage::Running(_) | Stage::Done(_) | Stage::Answer(_) | Stage::Failed(_) => None,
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
    pub plan: Option<&'a Plan>,
    pub running: bool,
    pub stopping: bool,
    pub completed: usize,
    pub total: usize,
    #[serde(skip)]
    pub attachments: &'a [rmcp::model::ContentBlock],
    #[serde(skip)]
    pub images: &'a [source_formats::vtf::RgbaImage],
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
            Stage::Plan { plan, text, review } => {
                report.plan = Some(plan);
                report.total = plan.steps.len();
                report.review = review;
                report.answer = text;
            }
            Stage::Running(running) => running.report(&mut report),
            Stage::Done(output) => {
                report.answer = &output.text;
                report.error = &output.error;
                report.completed = output.completed;
                report.total = output.total;
                report.attachments = &output.media;
                report.images = &output.images;
            }
        }
        report
    }
}

impl Session {
    fn ai_step(&self) -> Option<(&Target, &plan::Running)> {
        let turn = self.assistant.current.as_ref()?;
        match &turn.stage {
            Stage::Running(running) if running.owns_step() => Some((&turn.target, running)),
            _ => None,
        }
    }

    pub(super) fn begin_ai_step_lock(&mut self) {
        if let Some((target, running)) = self.ai_step()
            && target.check(self).is_err()
        {
            running.invalidate();
        }
    }

    pub(super) fn check_ai_mutation(&self) -> Result<(), String> {
        if let Some((_, running)) = self.ai_step() {
            running.check()?;
        }
        Ok(())
    }

    pub(super) fn finish_ai_step_lock(&mut self) {
        if self
            .ai_step()
            .is_some_and(|(_, running)| running.check().is_ok())
        {
            let target = Target::capture(self);
            self.assistant.current.as_mut().unwrap().target = target;
        }
    }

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
        let mut images = Vec::new();
        if let Some(token) = &args.results_token {
            self.check_ai_turn(actor, token)?;
            let Stage::Done(output) = &self.assistant.current.as_ref().unwrap().stage else {
                return Err("Wait for the plan to finish before using its results.".into());
            };
            if args.include_images {
                images = output
                    .media
                    .iter()
                    .filter_map(|p| p.as_image())
                    .map(|p| p.data.clone())
                    .collect();
                if images.is_empty() {
                    return Err("This plan has no images to send.".into());
                }
            }
        } else {
            self.ai_available()?;
            if args.include_images {
                return Err("Choose a completed plan before you send its images.".into());
            }
        }
        if args.prompt.trim().is_empty() || args.prompt.len() > 24 * 1024 {
            return Err("Enter a request of 1 byte to 24 KiB.".into());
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
        let receiver = provider::start(&args, context, key.clone(), images)?;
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

    pub fn propose_ai_plan(&mut self, plan: Plan) -> Result<String, String> {
        self.ai_available()?;
        let review = plan.review()?;
        Ok(self.begin_ai_turn(
            Actor::Agent,
            "External MCP agent".into(),
            Stage::Plan {
                plan,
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
        if let Stage::Running(running) = &mut turn.stage {
            if let Some(output) = running.poll() {
                turn.stage = Stage::Done(output);
            }
        } else if let Stage::Waiting(receiver) = &mut turn.stage {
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
                        if let Some(plan) = answer.plan {
                            let review = plan.review()?;
                            Ok(Stage::Plan {
                                plan,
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

    pub fn dismiss_ai(&mut self, actor: Actor, token: &str) -> Result<bool, String> {
        self.check_ai_turn(actor, token)?;
        if let Stage::Running(running) = &self.assistant.current.as_ref().unwrap().stage {
            running.stop();
            return Ok(false);
        }
        self.assistant.current = None;
        Ok(true)
    }

    pub fn run_ai_plan(&mut self, actor: Actor, token: &str) -> Result<(), String> {
        self.check_ai_turn(actor, token)?;
        let turn = self.assistant.current.as_ref().unwrap();
        let Stage::Plan { plan, .. } = &turn.stage else {
            return Err("No plan is ready for approval.".into());
        };
        turn.target.check(self)?;
        if actor != Actor::User && crate::mcp::plans::terminal(&plan.steps[0].tool) {
            return Err("Approve Close, Quit or Restore workspace in the editor. From MCP, discard the plan and use the original tool with a fresh review token.".into());
        }
        let route = self
            .ai_route
            .clone()
            .ok_or("The editor workspace is unavailable.")?;
        let running = plan::Running::start(route, plan.clone(), token.into())?;
        self.assistant.current.as_mut().unwrap().stage = Stage::Running(running);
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
