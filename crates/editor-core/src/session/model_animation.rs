use std::collections::BTreeMap;
use std::time::Instant;

use map_core::{Document, ObjectId};
use render::models::{AnimationStart, Instance};
use serde::Deserialize;
use serde_json::{Value, json};

use super::model_attachments::{parent_model_sequence, validate_model_view};
use super::model_motion::{self, Motion};
use super::worker::{Slot, Ticket};
use super::{Actor, Session};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum Action {
    Prepare {},
    Preview {
        token: String,
        sequence: String,
    },
    Transition {
        token: String,
        sequence: String,
    },
    Pose {
        token: String,
        values: BTreeMap<String, f64>,
    },
    Play {
        token: String,
    },
    Pause {
        token: String,
    },
    Seek {
        token: String,
        seconds: f64,
    },
    Apply {
        token: String,
    },
    Cancel {
        token: String,
    },
}

#[derive(Default)]
pub(super) struct State {
    pub(super) serial: u64,
    frame: u64,
    draft: Option<Draft>,
    clock: Slot,
}

pub(crate) struct Clock {
    _ticket: Ticket,
}

struct Draft {
    owner: Actor,
    entity: u32,
    generation: u64,
    revision: u64,
    content: u64,
    original: Instance,
    sequences: Vec<String>,
    default_animation: Option<String>,
    clip: Option<Clip>,
    error: Option<String>,
}

struct Clip {
    name: String,
    motion: Motion,
    start: AnimationStart,
    pose: Instance,
    seconds: f64,
    started: Option<Instant>,
}

impl Clip {
    fn transition_time(&self) -> Result<f64, String> {
        if self.started.is_some() {
            return Err("Pause before previewing a transition".into());
        }
        match &self.start {
            AnimationStart::Initial(values) if !values.is_empty() => {
                Err("Reset pose before previewing a transition".into())
            }
            AnimationStart::Initial(_) => Ok(self.seconds),
            AnimationStart::Transition { .. } => self.motion.transition_goal_time(self.seconds),
        }
    }

    fn handoff(&self, target: &str) -> Result<AnimationStart, String> {
        if target == self.name {
            return Err("Choose a different target sequence".into());
        }
        Ok(AnimationStart::Transition {
            from: self.name.clone(),
            seconds: self.transition_time()?,
        })
    }

    fn seek(&mut self, seconds: f64) -> Result<(), String> {
        self.pose = self.motion.at(seconds)?;
        self.seconds = seconds;
        Ok(())
    }

    fn advance(&mut self, now: Instant) -> Result<(), String> {
        let Some(last) = self.started else {
            return Ok(());
        };
        let duration = self.motion.duration();
        let elapsed = self.seconds + now.duration_since(last).as_secs_f64();
        let seconds = if self.motion.looping() {
            elapsed.rem_euclid(duration)
        } else {
            elapsed.min(duration)
        };
        self.seek(seconds)?;
        self.started = (seconds < duration).then_some(now);
        Ok(())
    }
}

impl Draft {
    fn check(&self, session: &Session) -> Result<(), String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if self.generation != session.document_generation
            || self.revision != session.document.revision()
            || self.content != session.content_epoch
            || session.selection.len() != 1
            || !session.selection.contains(&ObjectId::Entity(self.entity))
            || !session.working_object_visible(&session.document, ObjectId::Entity(self.entity))
            || !std::ptr::eq(session.render_document(), &session.document)
        {
            return Err(
                "The map, selection, visibility or model changed. Cancel and prepare again".into(),
            );
        }
        Ok(())
    }

    fn preview(
        &self,
        session: &Session,
        name: String,
        start: AnimationStart,
    ) -> Result<Clip, String> {
        let entity = session
            .document
            .entity(self.entity)
            .ok_or("Missing dynamic prop")?;
        let motion = Motion::prepare(&session.game, entity, &self.original, &name, &start)?;
        let pose = motion.at(0.)?;
        Ok(Clip {
            name,
            motion,
            start,
            pose,
            seconds: 0.,
            started: None,
        })
    }

    fn clip_mut(&mut self) -> Result<&mut Clip, String> {
        self.clip
            .as_mut()
            .ok_or_else(|| "Preview a sequence first".into())
    }
}

impl State {
    pub(super) fn active(&self) -> bool {
        self.draft.is_some()
    }

    fn draft_mut(&mut self) -> Result<&mut Draft, String> {
        self.draft
            .as_mut()
            .ok_or_else(|| "Prepare a model first".into())
    }

    pub(super) fn close_draft(&self) -> Option<Value> {
        self.draft.as_ref().map(
            |d| json!({"token":self.serial.to_string(),"owner":d.owner.label(),"entity":d.entity}),
        )
    }

    pub(super) fn frame_key(&self) -> (u64, u64) {
        (self.serial, self.frame)
    }

    pub(super) fn pose(&self) -> Option<&Instance> {
        let draft = self.draft.as_ref()?;
        if draft.error.is_some() {
            return None;
        }
        draft.clip.as_ref().map(|c| &c.pose)
    }

    pub(super) fn check_view(&self, view: render::ViewOptions) -> Result<(), String> {
        if self.draft.is_some() {
            validate_model_view(view)?;
        }
        Ok(())
    }
}

impl Session {
    pub(super) fn model_animation_pose(&self, document: &Document) -> Option<&Instance> {
        if !std::ptr::eq(document, &self.document) {
            return None;
        }
        self.model_animation.pose()
    }

    pub(super) fn display_model<'a>(
        &'a self,
        document: &Document,
        instance: &'a Instance,
    ) -> &'a Instance {
        self.model_animation_pose(document)
            .filter(|pose| pose.id == instance.id)
            .unwrap_or(instance)
    }

    pub fn model_animation_playing(&self) -> bool {
        self.model_animation
            .draft
            .as_ref()
            .and_then(|draft| draft.clip.as_ref())
            .is_some_and(|clip| clip.started.is_some())
    }

    fn prepare_model_animation(&self, actor: Actor) -> Result<Draft, String> {
        if self.model_animation.draft.is_some()
            || self.has_entity_edit_draft()
            || self.history_navigation_blocked().is_some()
            || self.face_mode
            || self.component_picking().is_some()
            || self.clip_tool
        {
            return Err("Apply or cancel other edits and select one dynamic prop".into());
        }
        validate_model_view(self.view())?;
        let [object @ ObjectId::Entity(id)] = self.selected_ids()[..] else {
            return Err("Select one prop_dynamic or prop_dynamic_override".into());
        };
        self.require_root_objects(&[object])?;
        let entity = self
            .document
            .entity(id)
            .ok_or("The selected entity is missing")?;
        model_motion::validate_target(entity)?;
        let default_animation = parent_model_sequence(entity)?.map(str::to_owned);
        let evaluation = self.working_evaluation(&self.document);
        if !evaluation.objects.contains(&object) {
            return Err("Show the selected model in the working region".into());
        }
        if let Some(issue) = evaluation.models.issues.get(&id) {
            return Err(format!("entity:{id}: {issue}"));
        }
        let original = evaluation
            .models
            .instances
            .iter()
            .find(|m| m.id == object)
            .ok_or("The selected prop needs a model mesh")?
            .clone();
        let sequences = model_motion::sequences(&self.game, &original)?;
        if sequences.is_empty() {
            return Err("This model has no local sequences".into());
        }
        Ok(Draft {
            owner: actor,
            entity: id,
            generation: self.document_generation,
            revision: self.document.revision(),
            content: self.content_epoch,
            original,
            sequences,
            default_animation,
            clip: None,
            error: None,
        })
    }

    pub fn model_animation(&self) -> Value {
        let state = &self.model_animation;
        let Some(draft) = &state.draft else {
            return json!({"state":"idle"});
        };
        let clip = draft.clip.as_ref();
        let pose_parameters: Vec<_> = clip
            .into_iter()
            .flat_map(|c| c.motion.pose_parameters())
            .map(|p| {
                json!({
                    "name": p.name, "min": p.min, "max": p.max,
                    "initial": p.initial, "value": p.value, "keys": p.keys,
                })
            })
            .collect();
        let (pose_overrides, transition) = match clip {
            Some(Clip {
                start: AnimationStart::Initial(values),
                ..
            }) => (json!(values), Value::Null),
            Some(Clip {
                start: AnimationStart::Transition { from, seconds },
                motion,
                ..
            }) => {
                let steps: Vec<_> = motion
                    .transition_steps()
                    .into_iter()
                    .flatten()
                    .map(|step| {
                        json!({
                            "name":step.name, "start":step.start, "duration":step.duration,
                            "fade":step.fade, "reverse":step.reverse,
                        })
                    })
                    .collect();
                (
                    json!({}),
                    json!({"from":from, "seconds":seconds, "steps":steps}),
                )
            }
            None => (json!({}), Value::Null),
        };
        let error = draft.check(self).err();
        let status = if error.is_some() {
            "stale"
        } else if clip.is_some_and(|c| c.started.is_some()) {
            "playing"
        } else if clip.is_some() {
            "paused"
        } else {
            "ready"
        };
        json!({
            "state":status, "error":error, "owner":draft.owner.label(), "token":state.serial.to_string(),
            "entity":draft.entity, "model":draft.original.asset.path, "sequences":draft.sequences,
            "default_animation":draft.default_animation, "sequence":clip.map(|c| &c.name),
            "seconds":clip.map_or(0., |c| c.seconds), "duration":clip.map_or(0.,|c|c.motion.duration()),
            "looping":clip.is_some_and(|c|c.motion.looping()),
            "pose_parameters":pose_parameters,
            "pose_overrides":pose_overrides, "transition":transition,
            "transition_ready":error.is_none() && clip.is_some_and(|c| c.transition_time().is_ok())
        })
    }

    pub(crate) fn set_model_animation(
        &mut self,
        actor: Actor,
        action: Action,
    ) -> Result<Value, String> {
        self.ensure_not_closing()?;
        use Action::*;
        let expected = match &action {
            Prepare {} => {
                self.model_animation.draft = Some(self.prepare_model_animation(actor)?);
                self.model_animation.serial += 1;
                return Ok(self.model_animation());
            }
            Preview { token, .. }
            | Transition { token, .. }
            | Pose { token, .. }
            | Seek { token, .. }
            | Play { token }
            | Pause { token }
            | Apply { token }
            | Cancel { token } => token,
        };
        let state = &self.model_animation;
        let draft = state.draft.as_ref().ok_or("Prepare a model first")?;
        if expected != &state.serial.to_string() {
            return Err("The animation changed. Review it again".into());
        }
        if draft.owner != actor && !(actor == Actor::User && matches!(action, Cancel { .. })) {
            return Err(format!(
                "This model animation belongs to {}",
                draft.owner.label()
            ));
        }
        if matches!(action, Cancel { .. }) {
            self.clear_model_animation();
            return Ok(self.model_animation());
        }
        draft.check(self)?;
        let id = draft.entity;
        let transition = matches!(action, Transition { .. });
        match action {
            Preview { sequence, .. } | Transition { sequence, .. } => {
                let name = draft
                    .sequences
                    .iter()
                    .find(|s| s.eq_ignore_ascii_case(&sequence))
                    .ok_or("Choose a local model sequence")?
                    .clone();
                let start = if transition {
                    draft
                        .clip
                        .as_ref()
                        .ok_or("Preview a source sequence first")?
                        .handoff(&name)?
                } else {
                    AnimationStart::Initial(BTreeMap::new())
                };
                let next = draft.preview(self, name, start)?;
                self.model_animation.draft_mut()?.clip = Some(next);
            }
            Pose { values, .. } => {
                let clip = draft.clip.as_ref().ok_or("Preview a sequence first")?;
                if clip.motion.pose_parameters().is_empty() {
                    return Err("This sequence has no pose parameters".into());
                }
                let next =
                    draft.preview(self, clip.name.clone(), AnimationStart::Initial(values))?;
                self.model_animation.draft_mut()?.clip = Some(next);
            }
            Apply { .. } => {
                if self.compiling() || self.launching() || self.has_entity_edit_draft() {
                    return Err(
                        "Finish the build, launch or entity edit before applying the animation"
                            .into(),
                    );
                }
                let clip = draft
                    .clip
                    .as_ref()
                    .ok_or("Preview a sequence to apply it")?;
                let AnimationStart::Initial(values) = &clip.start else {
                    return Err(
                        "A transition is preview only. Use Preview to set Default Animation".into(),
                    );
                };
                if !values.is_empty() {
                    return Err("Reset the preview pose before applying Default Animation. The map stores only the sequence name.".into());
                }
                if draft.default_animation.as_deref() == Some(clip.name.as_str()) {
                    return Err("This sequence is already the Default Animation".into());
                }
                let entity = self.document.entity(id).ok_or("Missing dynamic prop")?;
                super::checks::verify_dynamic_prop_data(&self.game, entity)?;
                draft.original.asset.verify_source(&self.game)?;
                let changes = [("DefaultAnim".into(), Some(clip.name.clone()))];
                self.set_entity_properties(actor, id, &changes)?;
                self.clear_model_animation();
                return Ok(self.model_animation());
            }
            Play { .. } => {
                let clip = self.model_animation.draft_mut()?.clip_mut()?;
                if clip.motion.duration() == 0.0 {
                    return Err("A single-frame pose cannot play. Choose a timed sequence".into());
                }
                if clip.started.is_some() {
                    return Err("Model animation is already playing".into());
                }
                clip.pose.asset.verify_source(&self.game)?;
                if clip.seconds == clip.motion.duration() {
                    clip.seek(0.)?;
                }
                clip.started = Some(Instant::now());
            }
            Seek { seconds, .. } => {
                let clip = self.model_animation.draft_mut()?.clip_mut()?;
                clip.seek(seconds)?;
                clip.started = None;
            }
            Pause { .. } => {
                let clip = self.model_animation.draft_mut()?.clip_mut()?;
                clip.advance(Instant::now())?;
                clip.started = None;
            }
            Cancel { .. } | Prepare {} => unreachable!(),
        }
        self.model_animation.serial += 1;
        self.model_animation.frame += 1;
        Ok(self.model_animation())
    }

    pub(crate) fn model_clock(&self) -> Option<Clock> {
        self.model_animation
            .clock
            .begin()
            .map(|ticket| Clock { _ticket: ticket })
    }

    pub(crate) fn advance_model_animation(&mut self) -> bool {
        let Some(draft) = &self.model_animation.draft else {
            return false;
        };
        if !self.model_animation_playing() {
            return false;
        }
        let valid = draft.check(self);
        let Some(clip) = self
            .model_animation
            .draft
            .as_mut()
            .and_then(|d| d.clip.as_mut())
        else {
            return false;
        };
        if let Err(error) = valid.and_then(|()| clip.advance(Instant::now())) {
            self.fail_model_animation(error);
            return false;
        }
        self.model_animation.frame += 1;
        clip.started.is_some()
    }

    pub(crate) fn fail_model_animation(&mut self, error: String) {
        if let Some(draft) = &mut self.model_animation.draft {
            draft.error = Some(error);
            if let Some(clip) = &mut draft.clip {
                clip.started = None;
            }
            self.model_animation.serial += 1;
            self.model_animation.frame += 1;
        }
    }

    pub fn pause_model_animation(&mut self) {
        if let Some(clip) = self
            .model_animation
            .draft
            .as_mut()
            .and_then(|d| d.clip.as_mut())
            && clip.started.take().is_some()
        {
            self.model_animation.serial += 1;
        }
    }

    pub(super) fn clear_model_animation(&mut self) {
        if self.model_animation.draft.take().is_some() {
            self.model_animation.serial += 1;
            self.model_animation.frame += 1;
        }
    }
}
