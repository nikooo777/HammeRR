use std::collections::BTreeSet;
use std::sync::Arc;

use compiler::Control;
use glam::DVec3;
use map_core::{Document, ObjectId};
use serde_json::{Value, json};
use source_formats::gamefs::GameFs;

use super::worker::{Slot, Ticket};
use super::{Actor, Session};

mod scene;
use scene::Scene;

pub(super) const ARRANGEMENT: &str = "arrangement";
const MAX_PROPS: usize = 32;
const MAX_SNAPSHOT: usize = 64 * 1024 * 1024;

pub enum Change {
    Prepare,
    Pose {
        entity: u32,
        body: usize,
        angles: DVec3,
    },
    Simulate {
        seconds: f64,
        fixed: BTreeSet<u32>,
    },
}

#[derive(Default)]
pub(super) struct State {
    pub(super) worker: Slot,
    serial: u64,
    pending: Option<Pending>,
    draft: Option<Draft>,
}

struct Pending {
    actor: Actor,
    control: Control,
}

struct Draft {
    actor: Actor,
    scene: Scene,
    document: Document,
    key: Key,
}

#[derive(PartialEq)]
struct Key {
    generation: u64,
    revision: u64,
    content: u64,
    models: u64,
    selection: Vec<ObjectId>,
}

impl Key {
    fn capture(session: &Session) -> Self {
        Self {
            generation: session.document_generation,
            revision: session.document.revision(),
            content: session.content_epoch,
            models: session.models.borrow().reload_generation(),
            selection: session.selected_ids(),
        }
    }
}

pub struct Request {
    token: u64,
    control: Control,
    change: Change,
    document: Document,
    key: Key,
    game: Arc<GameFs>,
    scene: Option<Scene>,
    ticket: Ticket,
}

struct Preview {
    scene: Scene,
    assets: Vec<Arc<render::models::Asset>>,
}

pub struct Completed {
    token: u64,
    result: Result<Preview, String>,
    document: Document,
    key: Key,
    ticket: Ticket,
}

impl Request {
    pub fn token(&self) -> u64 {
        self.token
    }
    pub fn run(mut self) -> Completed {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let control = &self.control;
            control.checkpoint()?;
            let mut scene = match self.scene.take() {
                None => Scene::prepare(&self.document, &self.key.selection, &self.game, control)?,
                Some(scene) => scene,
            };
            scene
                .sources
                .verify_sources(&self.game, control)
                .map_err(|e| e.to_string())?;
            scene.change(&self.change, control)?;
            let changed = scene
                .props
                .iter()
                .filter(|(_, prop)| prop.changed)
                .map(|(&id, _)| id)
                .collect::<BTreeSet<_>>();
            if !changed.is_empty() {
                self.document
                    .edit("Preview physics arrangement", |tx| {
                        scene.install(tx, &changed)
                    })
                    .map_err(|e| e.to_string())?;
            }
            scene.validate_result(&self.document, &self.change, control)?;
            let assets = scene.validate_models(&self.document, &self.game, control)?;
            scene
                .sources
                .verify_sources(&self.game, control)
                .map_err(|e| e.to_string())?;
            Ok(Preview { scene, assets })
        }))
        .unwrap_or_else(|_| Err("Physics arrangement stopped unexpectedly".into()));
        Completed {
            token: self.token,
            result,
            document: self.document,
            key: self.key,
            ticket: self.ticket,
        }
    }
}

impl State {
    pub(super) fn document(&self) -> Option<&Document> {
        self.draft.as_ref().map(|draft| &draft.document)
    }

    pub(super) fn close_draft(&self) -> Option<Value> {
        self.draft
            .as_ref()
            .map(|draft| json!({"token":self.serial,"owner":draft.actor.label()}))
    }

    pub(super) fn prepared_or_pending(&self) -> Option<Value> {
        let actor = match (&self.pending, &self.draft) {
            (Some(request), _) => request.actor,
            (None, draft) => draft.as_ref()?.actor,
        };
        Some(json!({
            "token": self.serial,
            "owner": actor.label(),
            "pending": self.pending.is_some(),
        }))
    }

    pub(super) fn close_work(&self) -> Value {
        json!({"serial":self.serial,"pending":self.pending.is_some(),"worker":self.worker.busy()})
    }

    fn check_owner(&self, actor: Actor, token: u64) -> Result<(), String> {
        let owner = self
            .pending
            .as_ref()
            .map(|p| p.actor)
            .or_else(|| self.draft.as_ref().map(|d| d.actor));
        if token != self.serial || owner.is_none() {
            return Err("The physics arrangement changed. Review it again".into());
        }
        if actor == Actor::Agent && owner != Some(actor) {
            return Err("The editor owns this physics arrangement".into());
        }
        Ok(())
    }
}

impl Session {
    fn arrangement_ready(&self, actor: Actor, token: u64) -> Result<&Draft, String> {
        self.ensure_not_closing()?;
        let state = &self.geometry.arrangement;
        state.check_owner(actor, token)?;
        if state.worker.busy() {
            return Err("Wait for the physics operation or cancel it".into());
        }
        let draft = state.draft.as_ref().ok_or("Prepare the selection first")?;
        if draft.key != Key::capture(self) || !std::ptr::eq(&draft.document, self.render_document())
        {
            return Err("The selection, map or models changed. Cancel and prepare again".into());
        }
        draft.scene.sources.verify_metadata().map_err(|error| {
            format!("Physics sources changed. Cancel and prepare again. {error}")
        })?;
        Ok(draft)
    }

    pub fn start_arrangement(
        &mut self,
        actor: Actor,
        token: Option<u64>,
        change: Change,
    ) -> Result<Request, String> {
        self.ensure_not_closing()?;
        let state = &self.geometry.arrangement;
        if state.worker.busy() || self.compiling() || self.launching() {
            return Err("Wait for the current physics operation, build or launch".into());
        }
        let scene = if matches!(change, Change::Prepare) {
            if token.is_some()
                || state.draft.is_some()
                || self.history_navigation_blocked().is_some()
                || self.has_entity_edit_draft()
                || self.face_mode
                || self.clip_tool
                || self.spatial.draw_block
                || self.geometry.paint.enabled
                || self.component_picking().is_some()
                || !self.component_selection().is_empty()
            {
                return Err(
                    "Apply or cancel other edits and select objects in Objects mode".into(),
                );
            }
            if self.selection.is_empty() || self.selection.len() > map_core::arrangement::MAX_BODIES
            {
                return Err(format!(
                    "Select props and optional fixed brushes, up to {} objects",
                    map_core::arrangement::MAX_BODIES
                ));
            }
            self.require_root_objects(&self.selected_ids())?;
            if self
                .selection
                .iter()
                .any(|id| self.editor_object_hidden(*id))
            {
                return Err("Show all selected objects before arranging them".into());
            }
            None
        } else {
            let scene = &self
                .arrangement_ready(actor, token.ok_or("Supply the current arrangement token")?)?
                .scene;
            if let Change::Simulate { fixed, .. } = &change {
                if fixed.iter().any(|id| !scene.props.contains_key(id)) {
                    return Err("Only prepared props can be fixed".into());
                }
                for (&id, prop) in &scene.props {
                    if prop.fixed_only() && !fixed.contains(&id) {
                        return Err(format!(
                            "entity:{id} uses joint friction. Pose it manually or keep it fixed during simulation"
                        ));
                    }
                }
                if fixed.len() == scene.props.len() {
                    return Err("Choose at least one moving prop".into());
                }
            }
            Some(scene.clone())
        };
        map_core::references::admit_snapshot_storage(
            self.document.vmf(),
            MAX_SNAPSHOT,
            &mut || Ok(()),
        )?;
        let key = Key::capture(self);
        let state = &mut self.geometry.arrangement;
        let ticket = state
            .worker
            .begin()
            .ok_or("Physics work is still running")?;
        let control = Control::default();
        state.serial += 1;
        state.pending = Some(Pending {
            actor,
            control: control.clone(),
        });
        Ok(Request {
            token: state.serial,
            control,
            change,
            document: self.document.preview_snapshot_uncached(),
            key,
            game: self.game.clone(),
            scene,
            ticket,
        })
    }

    pub fn finish_arrangement(&mut self, done: Completed) -> Result<Value, String> {
        drop(done.ticket);
        if done.token != self.geometry.arrangement.serial {
            return Err("Physics work was cancelled or replaced".into());
        }
        let pending = self
            .geometry
            .arrangement
            .pending
            .take()
            .ok_or("Physics work was cancelled")?;
        pending.control.checkpoint()?;
        self.ensure_not_closing()?;
        if done.key != Key::capture(self)
            || (self.geometry.arrangement.draft.is_none()
                && self.history_navigation_blocked().is_some())
        {
            return Err("Map, models or selection changed during physics work".into());
        }
        let Preview { scene, assets } = done.result?;
        scene.sources.verify_metadata().map_err(|e| e.to_string())?;
        for asset in &assets {
            self.models.borrow().check_cached_source(asset)?;
        }
        self.geometry.arrangement.draft = Some(Draft {
            actor: pending.actor,
            scene,
            document: done.document,
            key: done.key,
        });
        self.scene_serial += 1;
        self.view_serial += 1;
        Ok(self.arrangement())
    }

    pub fn fail_arrangement(&mut self, token: u64) {
        let state = &mut self.geometry.arrangement;
        if state.serial == token {
            state.pending = None;
        }
    }

    pub fn arrangement(&self) -> Value {
        let state = &self.geometry.arrangement;
        let actor = state
            .pending
            .as_ref()
            .map(|p| p.actor)
            .or_else(|| state.draft.as_ref().map(|d| d.actor));
        let Some(actor) = actor else {
            return json!({"state":"idle"});
        };
        let mut value = json!({"token":state.serial.to_string(),"owner":actor.label(),
            "state":if state.pending.is_some(){"working"}else{"ready"}});
        if let Some(draft) = &state.draft {
            if state.pending.is_none()
                && let Err(error) = self.arrangement_ready(actor, state.serial)
            {
                value["state"] = json!("stale");
                value["error"] = json!(error);
            }
            value["supports"] = json!(draft.scene.supports.len());
            value["props"]=Value::Array(draft.scene.props.iter().map(|(&id,prop)|{
                let parts=prop.parts().zip(&prop.angles).enumerate().map(|(index,(name,angles))|{
                    json!({"body":index,"name":name,"angles":angles.to_array()})
                }).collect::<Vec<_>>();
                json!({"entity":id,"model":prop.path(),"origin":prop.origin.to_array(),"parts":parts,"changed":prop.changed,"fixed_only":prop.fixed_only()})
            }).collect());
        }
        value
    }

    pub fn bake_arrangement(
        &mut self,
        actor: Actor,
        token: u64,
        ids: BTreeSet<u32>,
    ) -> Result<Value, String> {
        self.require_seen_draft(actor, ARRANGEMENT)?;
        if self.compiling() || self.launching() {
            return Err("Wait for the build or launch before baking physics".into());
        }
        let scene = self.arrangement_ready(actor, token)?.scene.clone();
        if ids.is_empty()
            || ids
                .iter()
                .any(|id| !scene.props.get(id).is_some_and(|prop| prop.changed))
        {
            return Err("Choose one or more changed props from the preview".into());
        }
        scene
            .sources
            .verify_sources(&self.game, &Control::default())
            .map_err(|e| e.to_string())?;
        let before = self.document.revision();
        self.edit(actor, "Bake physics arrangement", |tx| {
            scene.install(tx, &ids)
        })?;
        if self.document.revision() == before {
            return Err("The chosen poses already match the map".into());
        }
        Ok(json!({"baked":ids,"revision":self.document.revision()}))
    }

    pub fn cancel_arrangement(&mut self, actor: Actor, token: u64) -> Result<(), String> {
        self.require_seen_draft(actor, ARRANGEMENT)?;
        self.geometry.arrangement.check_owner(actor, token)?;
        self.clear_arrangement();
        Ok(())
    }

    pub(super) fn clear_arrangement(&mut self) {
        let state = &mut self.geometry.arrangement;
        if let Some(pending) = state.pending.take() {
            let _ = pending.control.cancel();
        }
        if state.draft.take().is_some() {
            self.scene_serial += 1;
            self.view_serial += 1;
        }
    }
}
