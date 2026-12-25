use std::rc::Rc;

use editor_core::session::{self, Session, outside_changes::OutsideChanges};
use slint::ComponentHandle;

use super::clipping::refresh_clip;
use super::pointer_lock::{HeldAgents, hold_agents_of};
use super::{SharedUi, Ui, lock};
use crate::docked_tool::{PREVIEW_REMOVED, pause};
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
            Array RepeatTool [session::REPEAT], Scatter RepeatTool [session::REPEAT],
            Placement PlacementTool ["surface_placement"], Shape ShapeTool ["primitive"],
            Polygon PolygonTool ["primitive"], Rope RopeTool ["rope_placement"],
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

/// Which previews of a tool there are.
type Previews = Vec<Option<serde_json::Value>>;

#[derive(Default)]
pub(super) struct State {
    /// What agents had done and what the tool showed before a preview was due.
    seen: OutsideChanges,
    shown: Previews,
    /// The panel wants a preview by itself, without a new setting.
    follows: bool,
    /// The preview that was made with other settings than the panel has now.
    paused_beside: Option<Previews>,
    held_agents: Option<HeldAgents>,
}

pub(super) fn is_due(app: &AppWindow) -> bool {
    app.get_clipping() && app.get_clip_preview_due()
        || with_docked_tool!(app, (tool, _kinds) => tool.get_preview_due(), false)
}

fn own_previews(app: &AppWindow, session: &Session) -> Previews {
    with_docked_tool!(app, (_tool, kinds) => {
        kinds.into_iter().map(|kind| session.draft_of(kind)).collect()
    }, Vec::new())
}

fn is_free(app: &AppWindow, session: &Session) -> bool {
    with_docked_tool!(app, (_tool, kinds) => session.may_renew(&kinds), false)
}

fn is_viewport_in_use(ui: &Ui) -> bool {
    ui.pane_capture.is_some() || ui.viewport.looking()
}

/// Whether a panel may renew its preview by itself.
pub(super) fn may_follow(app: &AppWindow, ui: &Ui) -> bool {
    !is_viewport_in_use(ui) && !app.global::<DuePreview>().get_paused()
}

/// After the tool was refreshed.
pub(super) fn follow(app: &AppWindow, ui: &Ui, session: &Session, was_due: bool) {
    let mut state = ui.due_preview.borrow_mut();
    let shared = app.global::<DuePreview>();
    let is_due = is_due(app);
    if is_due {
        shared.set_paused(false);
        if !was_due {
            state.follows = true;
            state.shown = own_previews(app, session);
        }
        return;
    }
    state.follows = false;
    state.seen = session.outside_changes();
    state.shown = own_previews(app, session);
    if !shared.get_paused() {
        state.paused_beside = None;
        return;
    }
    let shown = state.shown.clone();
    if *state.paused_beside.get_or_insert_with(|| shown.clone()) != shown {
        shared.set_paused(false);
    } else if !is_viewport_in_use(ui) && is_free(app, session) {
        shared.set_paused(false);
        state.follows = true;
        with_docked_tool!(app, (tool, _kinds) => tool.set_preview_due(true), ());
    }
}

pub(super) fn bind(app: &AppWindow, ui: &SharedUi) {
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
    let own = own_previews(app, &session);
    let has_taken_over = now.takeovers != before.takeovers;
    let has_edited = (now.map, now.selection) != (before.map, before.selection);
    let may_show = match state.follows && (has_taken_over || has_edited) {
        true => own == state.shown && is_free(app, &session),
        false => !has_taken_over,
    };
    if may_show {
        app.global::<DuePreview>().set_paused(false);
        state.held_agents = held;
        return false;
    }
    state.seen = now;
    if app.get_clipping() {
        app.set_clip_preview_due(false);
        app.set_message(CUT_KEPT.into());
        refresh_clip(app, &session);
        return true;
    }
    let is_gone = own.iter().all(Option::is_none);
    let is_replaced = own != state.shown && (is_gone || is_of_agent(app, &session));
    state.paused_beside = Some(match is_replaced {
        true => state.shown.clone(),
        false => own,
    });
    with_docked_tool!(app, (tool, _kinds) => {
        tool.set_preview_due(false);
        tool.set_ready(false);
        if is_replaced && is_gone {
            tool.set_message(PREVIEW_REMOVED.into());
        }
    }, ());
    let reason = match is_replaced {
        true => PREVIEW_REMOVED,
        false => WAITS,
    };
    pause(app, reason);
    true
}

fn is_of_agent(app: &AppWindow, session: &Session) -> bool {
    with_docked_tool!(app, (_tool, kinds) => {
        kinds.into_iter().any(|kind| session.is_draft_of_agent(kind))
    }, false)
}
