use std::collections::BTreeMap;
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
macro_rules! with_tool {
    ($app:expr, $shown:expr, ($tool:ident, $kinds:ident) => $body:expr, $other:expr) => {
        with_tool!(@ $app, $shown, ($tool, $kinds) => $body, $other;
            Hollow HollowTool ["hollow"], Carve CarveTool ["carve"], Merge MergeTool ["merge"],
            Array RepeatTool [session::REPEAT], Scatter RepeatTool [session::SCATTER],
            Placement PlacementTool ["surface_placement"], Shape ShapeTool [session::PRIMITIVE],
            Polygon PolygonTool [session::POLYGON], Rope RopeTool ["rope_placement"],
            Paste PasteTool [session::PASTE], Volume VolumeTool ["volume"],
            Reshape ReshapeTool ["components"],
            Terrain TerrainTool ["faces", "terrain_triangle_removal"],
            Overlay OverlayTool ["overlay"], Path PathTool [session::LINKED_PATH])
    };
    (@ $app:expr, $shown:expr, ($tool:ident, $kinds:ident) => $body:expr, $other:expr;
        $($docked:ident $global:ident [$($kind:expr),*]),*) => {
        match $shown {
            $(DockedTool::$docked => {
                let ($tool, $kinds) = ($app.global::<$global>(), [$($kind),*]);
                $body
            })*
            _ => $other,
        }
    };
}

macro_rules! with_docked_tool {
    ($app:expr, ($tool:ident, $kinds:ident) => $body:expr, $other:expr) => {
        with_tool!($app, $app.get_docked_tool(), ($tool, $kinds) => $body, $other)
    };
}

type Previews = BTreeMap<&'static str, serde_json::Value>;

#[derive(Default)]
pub(super) struct State {
    /// What agents had done when the panel last had nothing left to show.
    seen: OutsideChanges,
    /// The calls of agents that the panel knew when it asked for a preview.
    known_calls: u64,
    /// The panel wants a preview by itself, without a new setting.
    follows: bool,
    panel: DockedTool,
    /// What agents had done when the panel was refreshed.
    refreshed: OutsideChanges,
    /// The previews that the panel could apply when it was last looked at.
    shown: Previews,
    /// An agent applied or closed the preview, and the user did nothing since.
    is_finished: bool,
    held_agents: Option<HeldAgents>,
}

impl State {
    fn settle(&mut self, now: OutsideChanges) {
        self.seen = now;
        self.known_calls = now.calls;
        self.follows = false;
    }

    /// Panels that leave the previews of agents alone never show them.
    fn note_shown(&mut self, app: &AppWindow, session: &Session) {
        let mut previews = previews_of_panel(app, session);
        let takes_over = takes_over_previews(app);
        let is_ready = with_docked_tool!(app, (tool, _kinds) => tool.get_ready(), false);
        previews.retain(|kind, preview| {
            let may_apply = match takes_over {
                true => is_ready,
                false => !session.is_draft_of_agent(kind),
            };
            may_apply || self.shown.get(kind) == Some(preview)
        });
        self.shown = previews;
    }
}

pub(super) fn is_due(app: &AppWindow) -> bool {
    app.get_clipping() && app.get_clip_preview_due()
        || with_docked_tool!(app, (tool, _kinds) => tool.get_preview_due(), false)
}

fn takes_over_previews(app: &AppWindow) -> bool {
    use DockedTool::{Overlay, Path, Rope, Terrain};
    !matches!(app.get_docked_tool(), Overlay | Path | Rope | Terrain)
}

fn kinds_of_panel(app: &AppWindow) -> Vec<&'static str> {
    with_docked_tool!(app, (_tool, kinds) => kinds.to_vec(), Vec::new())
}

fn previews_of_panel(app: &AppWindow, session: &Session) -> Previews {
    kinds_of_panel(app)
        .into_iter()
        .filter_map(|kind| Some((kind, session.draft_of(kind)?)))
        .collect()
}

/// The previews that the panel works with: those of the user, and those of
/// agents that it took over.
fn own_previews(app: &AppWindow, session: &Session, shown: &Previews) -> Previews {
    let mut previews = previews_of_panel(app, session);
    previews.retain(|kind, preview| {
        !session.is_draft_of_agent(kind) || shown.get(kind) == Some(preview)
    });
    previews
}

/// What a new preview of the panel may replace.
fn replaceable(app: &AppWindow, session: &Session, shown: &Previews) -> Vec<&'static str> {
    let own = own_previews(app, session, shown);
    let handles = (app.get_docked_tool() == DockedTool::Terrain
        && !session.is_draft_of_agent(session::TERRAIN_HANDLES))
    .then_some(session::TERRAIN_HANDLES);
    kinds_of_panel(app)
        .into_iter()
        .filter(|kind| own.contains_key(kind) || session.draft_of(kind).is_none())
        .chain(handles)
        .collect()
}

/// Whether an agent applied or closed the preview of the panel.
fn is_finished(app: &AppWindow, session: &Session, shown: &Previews, since: u64) -> bool {
    kinds_of_panel(app).into_iter().any(|kind| {
        session.is_finished(kind, false, since)
            || shown.contains_key(kind) && session.is_finished(kind, true, since)
    })
}

/// Whether the panel can take over what an agent prepared.
fn is_replaced(app: &AppWindow, session: &Session, since: u64) -> bool {
    takes_over_previews(app)
        && kinds_of_panel(app)
            .into_iter()
            .any(|kind| session.is_draft_of_agent(kind) && session.is_touched(kind, since))
}

fn identity(previews: &Previews) -> String {
    serde_json::json!(previews).to_string()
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
    pause_beside(app, &previews_of_panel(app, session), reason);
}

fn pause_beside(app: &AppWindow, previews: &Previews, reason: &str) {
    let shared = app.global::<DuePreview>();
    shared.set_reason(reason.into());
    shared.set_beside(identity(previews).into());
    shared.set_paused(true);
}

/// The panel asks for nothing by itself until the user does something.
fn show_removed(app: &AppWindow) {
    with_docked_tool!(app, (tool, _kinds) => {
        tool.set_preview_due(false);
        tool.set_ready(false);
        tool.set_message(PREVIEW_REMOVED.into());
    }, ());
}

fn forget_removed(app: &AppWindow) {
    with_docked_tool!(app, (tool, _kinds) => {
        if tool.get_message() == PREVIEW_REMOVED {
            tool.set_message("".into());
        }
    }, ());
}

/// After the tool was refreshed.
pub(super) fn follow(app: &AppWindow, ui: &Ui, session: &Session, was_due: bool) {
    let mut state = ui.due_preview.borrow_mut();
    let shared = app.global::<DuePreview>();
    let now = session.outside_changes();
    let refreshed = std::mem::replace(&mut state.refreshed, now);
    let has_ended = is_finished(app, session, &state.shown, refreshed.calls);
    let by_agent = (now.map, now.selection) != (refreshed.map, refreshed.selection);
    let is_displaced = !by_agent
        && state
            .shown
            .keys()
            .any(|kind| session.is_touched(kind, refreshed.calls));
    state.note_shown(app, session);
    let own = own_previews(app, session, &state.shown);
    state.is_finished = (state.is_finished || has_ended) && own.is_empty();
    let asks = !was_due && is_due(app);
    let is_removed = match asks {
        true => state.is_finished && by_agent,
        false => own.is_empty() && (has_ended || is_displaced),
    };
    if !was_due && is_removed {
        show_removed(app);
    }
    if is_due(app) {
        shared.set_paused(false);
        if asks {
            forget_removed(app);
            state.is_finished = false;
            state.follows = true;
            state.known_calls = now.calls;
        }
        return;
    }
    state.settle(now);
    if !shared.get_paused() {
        return;
    }
    if shared.get_beside() != identity(&own) {
        shared.set_paused(false);
    } else if !is_viewport_in_use(ui) && session.may_renew(&replaceable(app, session, &state.shown))
    {
        shared.set_paused(false);
        state.follows = true;
        with_docked_tool!(app, (tool, _kinds) => tool.set_preview_due(true), ());
    }
}

/// A closed panel must not bring what it still wanted when it is opened again.
fn forget_closed_panel(app: &AppWindow, closed: DockedTool) {
    let is_wanted = is_due(app);
    with_tool!(app, closed, (tool, _kinds) => tool.set_preview_due(false), ());
    with_docked_tool!(app, (tool, _kinds) => tool.set_preview_due(is_wanted), ());
}

pub(super) fn bind(app: &AppWindow, ui: &SharedUi) {
    let (weak, owner) = (app.as_weak(), Rc::downgrade(ui));
    app.global::<DuePreview>().on_opened(move || {
        if let (Some(app), Some(ui)) = (weak.upgrade(), owner.upgrade())
            && let Ok(ui) = ui.try_borrow()
        {
            let session = lock(&ui.session);
            let now = session.outside_changes();
            let mut state = ui.due_preview.borrow_mut();
            forget_closed_panel(&app, state.panel);
            state.panel = app.get_docked_tool();
            state.settle(now);
            state.follows = is_due(&app);
            state.refreshed = now;
            state.is_finished = false;
            state.shown.clear();
            state.note_shown(&app, &session);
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
    let (weak, owner) = (app.as_weak(), Rc::downgrade(ui));
    app.global::<DuePreview>().on_finished(move || {
        let (Some(app), Some(ui)) = (weak.upgrade(), owner.upgrade()) else {
            return;
        };
        let Ok(ui) = ui.try_borrow() else {
            return;
        };
        let mut state = ui.due_preview.borrow_mut();
        state.note_shown(&app, &lock(&ui.session));
        let held = state.held_agents.take();
        drop(state);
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
    let is_finished = is_finished(app, &session, &state.shown, state.known_calls);
    let is_replaced = is_replaced(app, &session, state.known_calls);
    let replaceable = replaceable(app, &session, &state.shown);
    let may_show = !is_finished
        && !is_replaced
        && match state.follows {
            true if has_taken_over || has_edited => session.may_renew(&replaceable),
            true => !session.is_agent_at_risk(&replaceable),
            false => !has_taken_over,
        };
    state.settle(now);
    if may_show {
        app.global::<DuePreview>().set_paused(false);
        state.is_finished = false;
        state.held_agents = held;
        return false;
    }
    if app.get_clipping() {
        app.set_clip_preview_due(false);
        app.set_message(CUT_KEPT.into());
        refresh_clip(app, &session);
        return true;
    }
    with_docked_tool!(app, (tool, _kinds) => tool.set_preview_due(false), ());
    if is_replaced {
        pause_beside(app, &Previews::new(), PREVIEW_REMOVED);
    } else if is_finished {
        state.is_finished = true;
        show_removed(app);
    } else {
        pause_beside(app, &own_previews(app, &session, &state.shown), WAITS);
    }
    true
}
