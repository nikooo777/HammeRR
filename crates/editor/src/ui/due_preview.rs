use std::rc::Rc;

use editor_core::session::Session;
use slint::ComponentHandle;

use super::{SharedUi, Ui, lock};
use crate::docked_tool::PREVIEW_REMOVED;
use crate::{
    AppWindow, CarveTool, DockedTool, DuePreview, HollowTool, MergeTool, OverlayTool, PasteTool,
    PathTool, PlacementTool, PolygonTool, RepeatTool, ReshapeTool, RopeTool, ShapeTool,
    TerrainTool, VolumeTool,
};

/// Texture and lighting panels bring their preview back whenever it is lost.
macro_rules! with_docked_tool {
    ($app:expr, $tool:ident => $body:expr, $other:expr) => {
        with_docked_tool!(@ $app, $tool => $body, $other;
            Hollow HollowTool, Carve CarveTool, Merge MergeTool, Array RepeatTool,
            Scatter RepeatTool, Placement PlacementTool, Shape ShapeTool, Polygon PolygonTool,
            Rope RopeTool, Paste PasteTool, Volume VolumeTool, Reshape ReshapeTool,
            Terrain TerrainTool, Overlay OverlayTool, Path PathTool)
    };
    (@ $app:expr, $tool:ident => $body:expr, $other:expr; $($docked:ident $global:ident),*) => {
        match $app.get_docked_tool() {
            $(DockedTool::$docked => {
                let $tool = $app.global::<$global>();
                $body
            })*
            _ => $other,
        }
    };
}

fn is_due(app: &AppWindow) -> bool {
    app.get_clipping() && app.get_clip_preview_due()
        || with_docked_tool!(app, tool => tool.get_preview_due(), false)
}

/// What an agent begins after the user changed a setting, but before the
/// preview for it, counts as unseen. So does what it begins together with
/// another selection, which some panels follow.
pub(super) fn remember_drafts(app: &AppWindow, ui: &Ui, session: &Session) {
    if !is_due(app) {
        *ui.seen_drafts.borrow_mut() = session.seen_drafts();
    }
}

pub(super) fn bind(app: &AppWindow, ui: &SharedUi) {
    let (weak, owner) = (app.as_weak(), Rc::downgrade(ui));
    app.global::<DuePreview>().on_gives_way(move || {
        let (Some(app), Some(ui)) = (weak.upgrade(), owner.upgrade()) else {
            return false;
        };
        let gives_way = is_due(&app)
            && ui.try_borrow().is_ok_and(|ui| {
                let session = lock(&ui.session);
                session.has_unseen_draft_of_agent(&ui.seen_drafts.borrow())
            });
        if gives_way {
            drop_preview(&app);
        }
        gives_way
    });
}

fn drop_preview(app: &AppWindow) {
    if app.get_clipping() {
        app.set_clip_preview_due(false);
        app.set_message(PREVIEW_REMOVED.into());
        return;
    }
    with_docked_tool!(app, tool => {
        tool.set_preview_due(false);
        tool.set_ready(false);
        tool.set_message(PREVIEW_REMOVED.into());
    }, ());
}
