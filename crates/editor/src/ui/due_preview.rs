use std::rc::Rc;

use editor_core::session::{self, Session, outside_changes::OutsideChanges};
use slint::ComponentHandle;

use super::clipping::refresh_clip;
use super::pointer_lock::{HeldAgents, hold_agents_of};
use super::{SharedUi, Ui, lock};
use crate::docked_tool::PREVIEW_REMOVED;
use crate::{
    AppWindow, CarveTool, DockedTool, DuePreview, HollowTool, MergeTool, OverlayTool, PasteTool,
    PathTool, PlacementTool, PolygonTool, RepeatTool, ReshapeTool, RopeTool, ShapeTool,
    TerrainTool, VolumeTool,
};

const WAITS: &str =
    "Something else is open, so this preview waits. Change a setting to see it now.";
const CUT_KEPT: &str = "An agent did something else just now, so the cut is as it was before.";

/// Texture and lighting panels bring their preview back whenever it is lost.
macro_rules! with_docked_tool {
    ($app:expr, ($tool:ident, $kinds:ident) => $body:expr, $other:expr) => {
        with_docked_tool!(@ $app, ($tool, $kinds) => $body, $other;
            Hollow HollowTool ["hollow"], Carve CarveTool ["carve"], Merge MergeTool ["merge"],
            Array RepeatTool [session::REPEAT], Scatter RepeatTool [session::SCATTER],
            Placement PlacementTool ["surface_placement"], Shape ShapeTool [session::PRIMITIVE],
            Polygon PolygonTool [session::POLYGON], Rope RopeTool ["rope_placement"],
            Paste PasteTool [session::PASTE], Volume VolumeTool ["volume"],
            Reshape ReshapeTool ["components"],
            Terrain TerrainTool ["faces", "terrain_triangle_removal"],
            Overlay OverlayTool ["overlay"], Path PathTool [session::LINKED_PATH])
    };
    (@ $app:expr, ($tool:ident, $kinds:ident) => $body:expr, $other:expr;
        $($docked:ident $global:ident [$($kind:expr),*]),*) => {
        match $app.get_docked_tool() {
            $(DockedTool::$docked => {
                let ($tool, $kinds) = ($app.global::<$global>(), [$($kind),*]);
                $body
            })*
            _ => $other,
        }
    };
}

#[derive(Default)]
pub(super) struct State {
    /// What agents had done when the panel last had nothing left to show.
    seen: OutsideChanges,
    /// The calls of agents that the panel knew when it asked for a preview.
    known_calls: u64,
    /// The panel wants a preview by itself, without a new setting.
    follows: bool,
    /// The calls of agents after which the waiting panel has shown nothing.
    waits_since: Option<u64>,
    held_agents: Option<HeldAgents>,
}

impl State {
    fn settle(&mut self, now: OutsideChanges) {
        self.seen = now;
        self.known_calls = now.calls;
        self.follows = false;
    }
}

pub(super) fn is_due(app: &AppWindow) -> bool {
    app.get_clipping() && app.get_clip_preview_due()
        || with_docked_tool!(app, (tool, _kinds) => tool.get_preview_due(), false)
}

fn own_previews(app: &AppWindow, session: &Session) -> String {
    let drafts = with_docked_tool!(app, (_tool, kinds) => {
        kinds.map(|kind| session.draft_of(kind)).to_vec()
    }, Vec::new());
    serde_json::json!(drafts).to_string()
}

fn takes_over_previews(tool: DockedTool) -> bool {
    use DockedTool::{Overlay, Path, Rope, Terrain};
    !matches!(tool, Overlay | Path | Rope | Terrain)
}

/// A panel may replace its own preview, also one of an agent that it had shown
/// before the calls `since`.
fn is_free(app: &AppWindow, session: &Session, since: u64) -> bool {
    let tool = app.get_docked_tool();
    let handles = (tool == DockedTool::Terrain).then_some(session::TERRAIN_HANDLES);
    let is_own = |kind: &&str| {
        !session.is_draft_of_agent(kind)
            || takes_over_previews(tool) && !session.is_touched(kind, since)
    };
    with_docked_tool!(app, (_tool, kinds) => {
        let own = kinds.into_iter().chain(handles).filter(is_own).collect::<Vec<_>>();
        session.may_renew(&own)
    }, false)
}

fn is_viewport_in_use(ui: &Ui) -> bool {
    ui.pane_capture.is_some() || ui.viewport.is_camera_held()
}

/// Whether a panel may renew its preview by itself.
pub(super) fn may_follow(app: &AppWindow, ui: &Ui) -> bool {
    !is_viewport_in_use(ui) && !app.global::<DuePreview>().get_paused()
}

/// The preview was made with other settings than the panel has now, or cannot be
/// applied. A new one comes when nothing else is open, or with another setting.
pub(crate) fn pause(app: &AppWindow, session: &Session, reason: &str) {
    let shared = app.global::<DuePreview>();
    shared.set_reason(reason.into());
    shared.set_beside(own_previews(app, session).into());
    shared.set_paused(true);
}

/// The panel shows with its next refresh what an agent left.
fn pause_until_refresh(app: &AppWindow) {
    let shared = app.global::<DuePreview>();
    shared.set_reason(PREVIEW_REMOVED.into());
    shared.set_beside("".into());
    shared.set_paused(true);
}

/// After the tool was refreshed.
pub(super) fn follow(app: &AppWindow, ui: &Ui, session: &Session, was_due: bool) {
    let mut state = ui.due_preview.borrow_mut();
    let shared = app.global::<DuePreview>();
    let now = session.outside_changes();
    if is_due(app) {
        state.waits_since = None;
        shared.set_paused(false);
        if !was_due {
            state.follows = true;
            state.known_calls = now.calls;
        }
        return;
    }
    state.settle(now);
    let waits_since = state.waits_since.take().unwrap_or(now.calls);
    if !shared.get_paused() {
        return;
    }
    if shared.get_beside() != own_previews(app, session) {
        shared.set_paused(false);
        return;
    }
    state.waits_since = Some(waits_since);
    if !is_viewport_in_use(ui) && is_free(app, session, waits_since) {
        shared.set_paused(false);
        state.follows = true;
        with_docked_tool!(app, (tool, _kinds) => tool.set_preview_due(true), ());
    }
}

pub(super) fn bind(app: &AppWindow, ui: &SharedUi) {
    let owner = Rc::downgrade(ui);
    app.global::<DuePreview>().on_opened(move || {
        if let Some(ui) = owner.upgrade()
            && let Ok(ui) = ui.try_borrow()
        {
            let now = lock(&ui.session).outside_changes();
            ui.due_preview.borrow_mut().settle(now);
        }
    });
    let (weak, owner) = (app.as_weak(), Rc::downgrade(ui));
    app.global::<DuePreview>().on_gives_way(move || {
        let (Some(app), Some(ui)) = (weak.upgrade(), owner.upgrade()) else {
            return false;
        };
        let Ok(ui) = ui.try_borrow() else {
            return false;
        };
        is_due(&app) && gives_way(&app, &ui)
    });
    let owner = Rc::downgrade(ui);
    app.global::<DuePreview>().on_finished(move || {
        let held = owner.upgrade().and_then(|ui| {
            let ui = ui.try_borrow().ok()?;
            ui.due_preview.borrow_mut().held_agents.take()
        });
        drop(held);
    });
}

fn gives_way(app: &AppWindow, ui: &Ui) -> bool {
    let held = hold_agents_of(&ui.session);
    let mut state = ui.due_preview.borrow_mut();
    if state.follows && is_viewport_in_use(ui) {
        return true;
    }
    let session = lock(&ui.session);
    let (now, before) = (session.outside_changes(), state.seen);
    let has_taken_over = now.takeovers != before.takeovers;
    let has_edited = (now.map, now.selection) != (before.map, before.selection);
    let is_touched = with_docked_tool!(app, (_tool, kinds) => {
        kinds.into_iter().any(|kind| session.is_touched(kind, state.known_calls))
    }, false);
    let may_show = match state.follows && (has_taken_over || has_edited) {
        true => !is_touched && is_free(app, &session, before.calls),
        false => !has_taken_over,
    };
    state.settle(now);
    if may_show {
        app.global::<DuePreview>().set_paused(false);
        state.held_agents = held;
        return false;
    }
    if app.get_clipping() {
        app.set_clip_preview_due(false);
        app.set_message(CUT_KEPT.into());
        refresh_clip(app, &session);
        return true;
    }
    let (has_own, has_other) = with_docked_tool!(app, (tool, kinds) => {
        tool.set_preview_due(false);
        (
            kinds.into_iter().any(|kind| session.draft_of(kind).is_some()),
            kinds.into_iter().any(|kind| session.is_draft_of_agent(kind)),
        )
    }, (false, false));
    if !is_touched || has_own && !has_other {
        state.waits_since = Some(before.calls);
        pause(app, &session, WAITS);
        return true;
    }
    pause_until_refresh(app);
    if !has_own || !takes_over_previews(app.get_docked_tool()) {
        with_docked_tool!(app, (tool, _kinds) => {
            tool.set_ready(false);
            tool.set_message(PREVIEW_REMOVED.into());
        }, ());
    }
    true
}
