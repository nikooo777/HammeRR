use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use base64::Engine;
use rmcp::model::{CallToolResult, ContentBlock, JsonObject};

use super::*;
use crate::mcp::plans;
use crate::runtime::BackgroundSession;

pub(super) const MAX_STEPS: usize = 12;
const MAX_PLAN: usize = 32 * 1024;
const MAX_OUTPUT: usize = 16 * 1024;
pub(super) const MAX_MEDIA: usize = 8 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub tool: String,
    pub arguments: JsonObject,
    /// JSON pointers to return from the tool's text result. Omit for the whole result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pick: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[schemars(length(min = 1, max = 12))]
    pub steps: Vec<Step>,
}

impl Plan {
    pub(super) fn review(&self) -> Result<String, String> {
        if !(1..=MAX_STEPS).contains(&self.steps.len()) {
            return Err(format!("A plan needs 1 to {MAX_STEPS} steps."));
        }
        let mut review = Vec::new();
        for (index, step) in self.steps.iter().enumerate() {
            let number = index + 1;
            step.validate().map_err(|e| format!("Step {number}: {e}"))?;
            if plans::terminal(&step.tool) && self.steps.len() != 1 {
                return Err(
                    "Close, Quit or Restore workspace needs its own plan and a fresh review token."
                        .into(),
                );
            }
            if matches!(
                step.tool.as_str(),
                "new_map" | "open_map" | "open_recent_map" | "restore_recovery_snapshot"
            ) {
                if number != self.steps.len() {
                    return Err("A step that replaces the map must end the plan.".into());
                }
                if step.arguments.get("discard_changes") == Some(&Value::Bool(true))
                    && step
                        .arguments
                        .get("expected_review")
                        .and_then(Value::as_str)
                        .is_none_or(str::is_empty)
                {
                    return Err(
                        "To discard changes, use the exact replacement_review from get_map_info."
                            .into(),
                    );
                }
            }
            let mut line = format!(
                "{number}. {}\n{}",
                step.tool,
                serde_json::to_string(&step.arguments).map_err(|e| e.to_string())?
            );
            if !step.pick.is_empty() {
                line.push_str(&format!("\nReturn {}", json!(step.pick)));
            }
            review.push(line);
        }
        let text = review.join("\n\n");
        if text.len() > MAX_PLAN {
            return Err("The complete plan exceeds 32 KiB. Ask for fewer steps.".into());
        }
        Ok(text)
    }
}

impl Step {
    fn validate(&self) -> Result<(), String> {
        let tool = plans::definition(&self.tool)?;
        if self.tool != "show_document" && self.arguments.contains_key("document_id") {
            return Err("Omit document_id. The plan stays on the requesting map.".into());
        }
        if self.pick.len() > 12
            || self
                .pick
                .iter()
                .any(|s| !s.starts_with('/') || s.len() > 256)
        {
            return Err("Use up to 12 result paths that start with / and fit in 256 bytes.".into());
        }
        let schema = &tool.input_schema;
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !self.arguments.contains_key(key) {
                    return Err(format!("{} needs {key}.", self.tool));
                }
            }
        }
        for key in self.arguments.keys() {
            let declares =
                |schema: &JsonObject| schema.get("properties").and_then(|p| p.get(key)).is_some();
            let in_variant = ["oneOf", "anyOf", "allOf"].iter().any(|kind| {
                schema
                    .get(*kind)
                    .and_then(Value::as_array)
                    .is_some_and(|v| v.iter().filter_map(Value::as_object).any(declares))
            });
            let allows_extra = schema
                .get("additionalProperties")
                .is_some_and(|p| p != false);
            if !declares(schema) && !in_variant && !allows_extra {
                return Err(format!("{} has no argument {key}.", self.tool));
            }
        }
        Ok(())
    }

    fn text(&self, text: &str) -> Result<String, String> {
        if self.pick.is_empty() {
            return Ok(bounded(text, MAX_OUTPUT));
        }
        let value: Value =
            serde_json::from_str(text).map_err(|_| "The tool result is not JSON.")?;
        let mut output = String::new();
        for pointer in &self.pick {
            let field = value
                .pointer(pointer)
                .ok_or_else(|| format!("No result value at {pointer}."))?;
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(&format!(
                "{pointer} = {}",
                bounded(&field.to_string(), MAX_OUTPUT)
            ));
        }
        Ok(output)
    }
}

fn bounded(text: &str, bytes: usize) -> String {
    if text.len() <= bytes {
        text.to_owned()
    } else {
        format!(
            "{}… [shortened from {} bytes]",
            &text[..text.floor_char_boundary(bytes)],
            text.len()
        )
    }
}

#[derive(Default)]
pub(super) struct Output {
    pub completed: usize,
    pub total: usize,
    pub text: String,
    pub error: String,
    pub media: Vec<ContentBlock>,
    media_size: usize,
    pub images: Vec<source_formats::vtf::RgbaImage>,
}

impl Output {
    fn record(&mut self, step: &Step, result: CallToolResult) -> Result<(), String> {
        if result.is_error == Some(true) {
            let error = result.content.iter().find_map(ContentBlock::as_text);
            return Err(error.map_or_else(
                || "Tool failed without a message.".into(),
                |e| bounded(&e.text, 4096),
            ));
        }
        self.completed += 1;
        let mut text = Vec::new();
        let mut projected = false;
        let mut missing = None;
        for part in result.content {
            if let Some(t) = part.as_text() {
                match step.text(&t.text) {
                    Ok(selected) => text.push(selected),
                    Err(error) => {
                        text.push(bounded(&t.text, MAX_OUTPUT));
                        missing = Some(error);
                    }
                }
                projected = true;
                continue;
            }
            let (size, kind) = if let Some(image) = part.as_image() {
                (image.data.len(), &image.mime_type)
            } else if let Some(audio) = part.as_audio() {
                (audio.data.len(), &audio.mime_type)
            } else {
                return Err("The tool completed but returned an unsupported attachment.".into());
            };
            self.media_size += size;
            if self.media_size > MAX_MEDIA {
                return Err(
                    "The tool completed but its attachments exceed the 8 MiB plan limit.".into(),
                );
            }
            if let Some(image) = part.as_image() {
                if image.mime_type != "image/png" {
                    return Err(format!("Cannot display {} in the plan.", image.mime_type));
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&image.data)
                    .map_err(|e| e.to_string())?;
                let preview = render::reference_images::decode_png(&bytes)?.image;
                let pixels: usize = self.images.iter().map(|i| i.pixels.len() / 4).sum();
                if pixels + preview.pixels.len() / 4
                    > map_core::reference_images::MAX_TOTAL_PIXELS as usize
                {
                    return Err(
                        "The plan exceeds the image pixel limit. Request smaller previews.".into(),
                    );
                }
                self.images.push(preview);
            }
            text.push(format!("Attachment {} · {kind}", self.media.len() + 1));
            self.media.push(part);
        }
        let section = format!("{}. {}\n{}\n", self.completed, step.tool, text.join("\n"));
        self.text
            .push_str(&bounded(&section, MAX_OUTPUT / self.total));
        self.text.push('\n');
        if !step.pick.is_empty() && !projected {
            return Err("The tool completed without a JSON result to select from.".into());
        }
        if let Some(error) = missing {
            return Err(format!(
                "The tool completed. Cannot select the requested result. {error}"
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Progress {
    completed: AtomicUsize,
    stop: AtomicBool,
}

pub(super) struct Running {
    progress: Arc<Progress>,
    owner: std::thread::ThreadId,
    stale: AtomicBool,
    receiver: oneshot::Receiver<Output>,
    total: usize,
}

impl Running {
    pub fn start(route: plans::Route, plan: Plan, token: String) -> Result<Self, String> {
        let progress = Arc::new(Progress::default());
        let worker = progress.clone();
        let total = plan.steps.len();
        let (sender, receiver) = oneshot::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("Cannot start the plan runtime: {e}"))?;
        let handle = std::thread::Builder::new()
            .name("hammerr-plan".into())
            .spawn(move || {
                let mut output = Output { total, ..Default::default() };
                for (index, step) in plan.steps.iter().enumerate() {
                    let result = worker.call(&route, &token, &runtime, step)
                        .and_then(|result| output.record(step, result));
                    worker.completed.store(output.completed, Ordering::Release);
                    if let Err(message) = result {
                        output.error = format!(
                            "Step {} · {} · {message}\n{} of {total} tools completed. Check their effects before retrying.",
                            index + 1, step.tool, output.completed
                        );
                        break;
                    }
                }
                let _ = sender.send(output);
            })
            .map_err(|e| format!("Cannot start the plan: {e}"))?;
        Ok(Self {
            progress,
            owner: handle.thread().id(),
            stale: AtomicBool::new(false),
            receiver,
            total,
        })
    }

    pub fn owns_step(&self) -> bool {
        self.owner == std::thread::current().id()
    }

    pub fn invalidate(&self) {
        self.stale.store(true, Ordering::Relaxed);
    }

    pub fn check(&self) -> Result<(), String> {
        if self.stale.load(Ordering::Relaxed) {
            return Err(
                "The editor changed during the plan. Review the current map and ask again.".into(),
            );
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Output> {
        match self.receiver.try_recv() {
            Ok(output) => Some(output),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => Some(Output {
                completed: self.progress.completed.load(Ordering::Acquire),
                total: self.total,
                error: "The plan worker exited unexpectedly. Check the map before retrying.".into(),
                ..Default::default()
            }),
        }
    }

    pub fn report(&self, report: &mut Report<'_>) {
        report.waiting = true;
        report.running = true;
        report.total = self.total;
        report.completed = self.progress.completed.load(Ordering::Acquire);
        report.stopping = self.progress.stop.load(Ordering::Acquire);
    }

    pub fn stop(&self) {
        self.progress.stop.store(true, Ordering::Release);
    }
}

impl Progress {
    fn call(
        &self,
        route: &plans::Route,
        token: &str,
        runtime: &tokio::runtime::Runtime,
        step: &Step,
    ) -> Result<CallToolResult, String> {
        let session = route.session()?;
        {
            let session = BackgroundSession::lock(&session);
            session.ensure_not_closing()?;
            if self.stop.load(Ordering::Acquire) {
                return Err("Stopped before the next tool.".into());
            }
            let turn = session
                .assistant
                .current
                .as_ref()
                .filter(|turn| turn.token == token)
                .ok_or("The requesting map or plan changed.")?;
            session.check_ai_mutation()?;
            turn.target.check(&session)?;
        }
        runtime.block_on(route.call(step.tool.clone(), step.arguments.clone()))
    }
}
