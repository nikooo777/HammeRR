use std::rc::Rc;

use editor_core::session::{self, Session};
use slint::ComponentHandle;

use super::clipping::refresh_clip;
use super::pointer_lock::{HeldAgents, hold_agents_for};
use super::{SharedUi, Ui, lock};
use crate::{
    AppWindow, CarveTool, DockedTool, DuePreview, HollowTool, MergeTool, OverlayTool, PasteTool,
    PathTool, PlacementTool, PolygonTool, RepeatTool, ReshapeTool, RopeTool, ShapeTool,
    TerrainTool, VolumeTool,
};

const NO_NEW_PREVIEW: &str = "An agent did something else just now, so there is no new preview. Change a setting to see one.";

/// Texture and lighting panels bring their preview back whenever it is lost.
macro_rules! with_docked_tool {
    ($app:expr, ($tool:ident, $kind:ident) => $body:expr, $other:expr) => {
        with_docked_tool!(@ $app, ($tool, $kind) => $body, $other;
            Hollow HollowTool "hollow", Carve CarveTool "carve", Merge MergeTool "merge",
            Array RepeatTool session::REPEAT, Scatter RepeatTool session::REPEAT,
            Placement PlacementTool "surface_placement", Shape ShapeTool "primitive",
            Polygon PolygonTool "primitive", Rope RopeTool "rope_placement",
            Paste PasteTool session::PASTE, Volume VolumeTool "volume",
            Reshape ReshapeTool "components", Terrain TerrainTool "faces",
            Overlay OverlayTool "overlay", Path PathTool session::LINKED_PATH)
    };
    (@ $app:expr, ($tool:ident, $kind:ident) => $body:expr, $other:expr;
        $($docked:ident $global:ident $draft:expr),*) => {
        match $app.get_docked_tool() {
            $(DockedTool::$docked => {
                let ($tool, $kind) = ($app.global::<$global>(), $draft);
                $body
            })*
            _ => $other,
        }
    };
}

#[derive(Default)]
pub(super) struct State {
    /// What agents had begun and ended when the user last saw the tool.
    takeovers: u64,
    /// The panel followed another selection, without a new setting.
    follows: bool,
    /// The tool with settings that its preview, which is still there, was not
    /// made with.
    unused_settings: Option<(DockedTool, serde_json::Value)>,
    held_agents: Option<HeldAgents>,
}

fn is_due(app: &AppWindow) -> bool {
    app.get_clipping() && app.get_clip_preview_due()
        || with_docked_tool!(app, (tool, _kind) => tool.get_preview_due(), false)
}

fn own_preview(app: &AppWindow, session: &Session) -> Option<serde_json::Value> {
    with_docked_tool!(app, (_tool, kind) => session.draft_of(kind), None)
}

/// Another preview would end what the pointer is about to do.
pub(super) fn is_viewport_in_use(ui: &Ui) -> bool {
    ui.interaction.active()
        || ui.object_cycle.active()
        || ui.brush_drag.is_some()
        || ui.clip_drag.is_some()
}

/// Before the tool is refreshed. Tells whether a preview is due already.
pub(super) fn prepare(app: &AppWindow, ui: &Ui) -> bool {
    let is_refused =
        with_docked_tool!(app, (tool, _kind) => tool.get_message() == NO_NEW_PREVIEW, false);
    if !is_refused {
        ui.due_preview.borrow_mut().unused_settings = None;
    }
    is_due(app)
}

/// What agents do from a new setting until its preview counts as unseen.
pub(super) fn follow(app: &AppWindow, ui: &Ui, session: &Session, was_due: bool) {
    let mut state = ui.due_preview.borrow_mut();
    if is_due(app) {
        state.follows |= !was_due;
        state.unused_settings = None;
        return;
    }
    state.follows = false;
    state.takeovers = session.outside_changes().takeovers;
    let Some((tool, preview)) = &state.unused_settings else {
        return;
    };
    if *tool == app.get_docked_tool() && own_preview(app, session).as_ref() == Some(preview) {
        refuse(app);
    } else {
        state.unused_settings = None;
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
    let held = hold_agents_for(app);
    let mut state = ui.due_preview.borrow_mut();
    if state.follows && is_viewport_in_use(ui) {
        return true;
    }
    let session = lock(&ui.session);
    let takeovers = session.outside_changes().takeovers;
    if takeovers == state.takeovers {
        state.held_agents = held;
        return false;
    }
    state.takeovers = takeovers;
    state.unused_settings =
        own_preview(app, &session).map(|preview| (app.get_docked_tool(), preview));
    refuse(app);
    if app.get_clipping() {
        app.set_clip_preview_due(false);
        app.set_message(NO_NEW_PREVIEW.into());
        refresh_clip(app, &session);
    }
    drop(session);
    true
}

fn refuse(app: &AppWindow) {
    with_docked_tool!(app, (tool, _kind) => {
        tool.set_preview_due(false);
        tool.set_ready(false);
        tool.set_message(NO_NEW_PREVIEW.into());
    }, ());
}
