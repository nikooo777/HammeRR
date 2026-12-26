use std::rc::Rc;

use editor_core::session::{
    self, Session,
    outside_changes::{EditTarget, OutsideChanges},
};
use slint::ComponentHandle;

use super::clipping::refresh_clip;
use super::pointer_lock::{HeldAgents, hold_agents_of};
use super::{SharedUi, Ui, lock};
use crate::docked_tool::{PREVIEW_REMOVED, WAITS_TO_START};
use crate::face_edit_ui::{FaceDraft, Lost};
use crate::{
    AppWindow, CarveTool, DockedTool, DuePreview, GroupTextureTool, HollowTool, LightingTool,
    MergeTool, OverlayTool, PasteTool, PathTool, PlacementTool, PolygonTool, RepeatTool,
    ReshapeTool, RopeTool, ShapeTool, TerrainTool, TextureTool, VolumeTool,
};

const WAITS: &str =
    "Something else is open, so this preview waits. Change a setting to see it now.";
const CUT_KEPT: &str = "An agent did something else just now, so the cut is as it was before.";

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
            Overlay OverlayTool ["overlay"], Path PathTool [session::LINKED_PATH],
            Texture TextureTool ["faces"], GroupTexture GroupTextureTool ["faces"],
            Lighting LightingTool ["faces"])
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

#[derive(Default)]
pub(super) struct State {
    panel: DockedTool,
    /// What agents had done when the panel last had nothing left to show.
    settled: OutsideChanges,
    /// What agents had done when the panel was refreshed.
    refreshed: OutsideChanges,
    /// What was edited when an agent ended the preview. The panel shows no other
    /// one until the user changes that or a setting.
    quiet: Option<EditTarget>,
    held_agents: Option<HeldAgents>,
}

/// How things were before the panel was refreshed.
pub(super) struct Before {
    by_user: bool,
    followed: bool,
    is_removed: bool,
}

fn is_asked_by_user(app: &AppWindow) -> bool {
    app.get_clipping() && app.get_clip_preview_due()
        || with_docked_tool!(app, (tool, _kinds) => tool.get_preview_due(), false)
}

fn is_due(app: &AppWindow) -> bool {
    is_asked_by_user(app) || app.global::<DuePreview>().get_follows()
}

fn set_due(app: &AppWindow, is_due: bool) {
    with_docked_tool!(app, (tool, _kinds) => tool.set_preview_due(is_due), ());
}

fn is_ready(app: &AppWindow) -> bool {
    with_docked_tool!(app, (tool, _kinds) => tool.get_ready(), false)
}

/// Panels that leave the previews of agents alone never show them.
fn takes_over_previews(app: &AppWindow) -> bool {
    use DockedTool::{GroupTexture, Lighting, Overlay, Path, Rope, Terrain, Texture};
    let tool = app.get_docked_tool();
    !matches!(
        tool,
        GroupTexture | Lighting | Overlay | Path | Rope | Terrain | Texture
    )
}

/// The preview of the others held more, such as picked points or a prefab.
fn settings_say_all(app: &AppWindow) -> bool {
    !matches!(app.get_docked_tool(), DockedTool::Paste | DockedTool::Rope)
}

fn kinds_of_panel(app: &AppWindow) -> Vec<&'static str> {
    with_docked_tool!(app, (_tool, kinds) => kinds.to_vec(), Vec::new())
}

fn show_previews(app: &AppWindow, session: &mut Session) -> bool {
    let takes_over = takes_over_previews(app) && is_ready(app);
    session.show_previews(&kinds_of_panel(app), takes_over)
}

/// What a new preview of the panel may replace.
fn replaceable(app: &AppWindow, session: &Session) -> Vec<&'static str> {
    let mut kinds = session.replaceable_previews(&kinds_of_panel(app));
    match app.get_docked_tool() {
        DockedTool::Terrain if !session.is_draft_of_agent(session::TERRAIN_HANDLES) => {
            kinds.push(session::TERRAIN_HANDLES);
        }
        DockedTool::Reshape => {
            kinds.push(session::COMPONENT_PICKING);
            if !session.is_draft_of_agent(session::COMPONENT_DRAG) {
                kinds.push(session::COMPONENT_DRAG);
            }
        }
        _ => {}
    }
    kinds
}

fn identity(session: &Session) -> String {
    serde_json::json!(session.shown_previews()).to_string()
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
    shared.set_beside(identity(session).into());
    shared.set_paused(true);
}

/// The panel asks for nothing by itself until the user does something.
fn show_removed(app: &AppWindow, session: &Session) {
    let shared = app.global::<DuePreview>();
    shared.set_paused(false);
    shared.set_follows(false);
    let message = match app.get_docked_tool() {
        DockedTool::Paste => crate::paste_ui::removal_message(session),
        _ => PREVIEW_REMOVED,
    };
    with_docked_tool!(app, (tool, _kinds) => {
        tool.set_preview_due(false);
        tool.set_ready(false);
        tool.set_message(message.into());
    }, ());
}

fn forget_removed(app: &AppWindow) {
    with_docked_tool!(app, (tool, _kinds) => {
        if tool.get_message() == PREVIEW_REMOVED {
            tool.set_message("".into());
        }
    }, ());
}

/// During the refresh a panel sees one kind of pending preview, whoever asked.
pub(super) fn before_refresh(app: &AppWindow, ui: &Ui, session: &mut Session) -> Before {
    if ui.due_preview.borrow().panel != app.get_docked_tool() {
        begin_panel(app, ui, session);
    }
    let is_removed = session.take_removed_preview();
    let shared = app.global::<DuePreview>();
    if is_removed {
        shared.set_follows(false);
        set_due(app, false);
    }
    let before = Before {
        by_user: is_asked_by_user(app),
        followed: shared.get_follows(),
        is_removed,
    };
    if before.followed {
        set_due(app, true);
    }
    before
}

pub(super) fn follow(app: &AppWindow, ui: &Ui, session: &mut Session, before: Before) {
    let mut state = ui.due_preview.borrow_mut();
    let shared = app.global::<DuePreview>();
    let now = session.outside_changes();
    let refreshed = std::mem::replace(&mut state.refreshed, now);
    let by_agent = (now.map, now.selection) != (refreshed.map, refreshed.selection);
    let follows = is_asked_by_user(app) && !before.by_user;
    let asks = follows && !before.followed;
    shared.set_follows(follows);
    if follows {
        set_due(app, false);
    }
    let has_preview = show_previews(app, session);
    let target = session.edit_target();
    let was_quiet = state.quiet.take();
    let is_same = by_agent || was_quiet.as_ref() == Some(&target);
    let stays_quiet = before.is_removed || was_quiet.is_some() && is_same;
    if stays_quiet && !has_preview && !before.by_user {
        state.quiet = Some(target);
        if before.is_removed || asks {
            show_removed(app, session);
        }
    } else if was_quiet.is_some() {
        forget_removed(app);
    }
    if !has_preview
        && !before.is_removed
        && settings_say_all(app)
        && session.have_previews_ended_with_scene()
    {
        session.forget_shown_previews();
        shared.set_follows(true);
    }
    if is_due(app) {
        shared.set_paused(false);
        return;
    }
    state.settled = now;
    if !has_preview {
        session.forget_shown_previews();
    }
    if !shared.get_paused() {
        return;
    }
    if has_preview && shared.get_beside() != identity(session) {
        shared.set_paused(false);
    } else if !is_viewport_in_use(ui) && session.may_renew(&replaceable(app, session)) {
        shared.set_paused(false);
        shared.set_follows(true);
    }
}

/// The opened panel keeps only its own request, and as one that nobody made at
/// this moment.
fn begin_panel(app: &AppWindow, ui: &Ui, session: &mut Session) {
    let shared = app.global::<DuePreview>();
    let mut state = ui.due_preview.borrow_mut();
    let panel = app.get_docked_tool();
    let is_wanted = with_docked_tool!(app, (tool, _kinds) => tool.get_preview_due(), false)
        || state.panel == panel && shared.get_follows();
    with_tool!(app, state.panel, (tool, _kinds) => tool.set_preview_due(false), ());
    set_due(app, false);
    shared.set_follows(is_wanted);
    shared.set_paused(false);
    let now = session.outside_changes();
    *state = State {
        panel,
        settled: now,
        refreshed: now,
        ..State::default()
    };
    session.watch_previews(kinds_of_panel(app));
    show_previews(app, session);
}

pub(super) fn bind(app: &AppWindow, ui: &SharedUi) {
    let (weak, owner) = (app.as_weak(), Rc::downgrade(ui));
    app.global::<DuePreview>().on_opened(move || {
        if let (Some(app), Some(ui)) = (weak.upgrade(), owner.upgrade())
            && let Ok(ui) = ui.try_borrow()
        {
            begin_panel(&app, &ui, &mut lock(&ui.session));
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
        if let (Some(app), Some(ui)) = (weak.upgrade(), owner.upgrade())
            && let Ok(ui) = ui.try_borrow()
        {
            finish(&app, &ui);
        }
    });
}

fn finish(app: &AppWindow, ui: &Ui) {
    let held = ui.due_preview.borrow_mut().held_agents.take();
    let mut session = lock(&ui.session);
    if !show_previews(app, &mut session) {
        session.forget_shown_previews();
    }
    drop(session);
    drop(held);
}

/// A click in the viewport goes on with what the panel shows. Returns whether
/// the preview is made with its settings.
pub(super) fn settle(app: &AppWindow, ui: &Ui) -> bool {
    if is_due(app) {
        if gives_way(app, ui) {
            return false;
        }
        app.invoke_show_due_preview();
        finish(app, ui);
    }
    !app.global::<DuePreview>().get_paused()
}

/// The click asks for the preview like a changed setting does.
pub(super) fn settle_now(app: &AppWindow, ui: &Ui) -> bool {
    if app.global::<DuePreview>().get_paused() {
        set_due(app, true);
    }
    settle(app, ui)
}

pub(crate) fn needs_face_reload(app: &AppWindow, session: &mut Session, draft: &FaceDraft) -> bool {
    let waits = draft.continue_start(session);
    let reload = !draft.has_same_faces(session);
    let lost = if reload {
        None
    } else {
        draft.lost_preview(session)
    };
    with_docked_tool!(app, (tool, _kinds) => {
        let message = tool.get_message();
        if waits.is_some() || message == WAITS_TO_START || reload && draft.refused_with(&message) {
            tool.set_message(waits.unwrap_or_default().into());
        }
        if let Some(lost) = lost {
            tool.set_ready(false);
            match lost {
                Lost::Closed => tool.set_preview_due(true),
                Lost::Replaced => tool.set_message(PREVIEW_REMOVED.into()),
            }
        }
    }, ());
    reload
}

pub(super) fn has_face_changes(app: &AppWindow, ui: &Ui) -> bool {
    let changed = match (app.get_docked_tool(), &ui.texture_tool, &ui.lighting) {
        (DockedTool::Texture, Some(controller), _) => controller.has_changes(),
        (DockedTool::Lighting, _, Some(controller)) => controller.has_changes(),
        _ => return false,
    };
    changed || is_due(app) || app.global::<DuePreview>().get_paused()
}

pub(super) fn keep_face_changes(app: &AppWindow, ui: &Ui) -> bool {
    if is_due(app) && gives_way(app, ui) || app.global::<DuePreview>().get_paused() {
        return false;
    }
    let result = {
        let mut session = lock(&ui.session);
        match (app.get_docked_tool(), &ui.texture_tool, &ui.lighting) {
            (DockedTool::Texture, Some(controller), _) => {
                controller.keep_changes(app, &mut session)
            }
            (DockedTool::Lighting, _, Some(controller)) => {
                controller.keep_changes(app, &mut session)
            }
            _ => Err("The face editor closed. Select the faces again.".into()),
        }
    };
    finish(app, ui);
    if let Err(error) = result {
        with_docked_tool!(app, (tool, _kinds) => tool.set_message(error.into()), app.set_message(error.into()));
        return false;
    }
    true
}

fn gives_way(app: &AppWindow, ui: &Ui) -> bool {
    let held = hold_agents_of(&ui.session);
    let shared = app.global::<DuePreview>();
    let by_user = is_asked_by_user(app);
    if !by_user && is_viewport_in_use(ui) {
        return true;
    }
    let mut state = ui.due_preview.borrow_mut();
    let mut session = lock(&ui.session);
    let (now, before) = (session.outside_changes(), state.settled);
    let has_taken_over = now.takeovers != before.takeovers;
    let has_edited = (now.map, now.selection) != (before.map, before.selection);
    let is_removed = session.take_removed_preview();
    let replaceable = replaceable(app, &session);
    let may_show = !is_removed
        && match by_user {
            true => !has_taken_over,
            false if has_taken_over || has_edited => session.may_renew(&replaceable),
            false => !session.is_agent_at_risk(&replaceable),
        };
    state.settled = now;
    shared.set_follows(false);
    if may_show {
        shared.set_paused(false);
        state.quiet = None;
        state.held_agents = held;
        set_due(app, true);
        return false;
    }
    if app.get_clipping() {
        app.set_clip_preview_due(false);
        app.set_message(CUT_KEPT.into());
        refresh_clip(app, &session);
        return true;
    }
    set_due(app, false);
    if is_removed {
        state.quiet = Some(session.edit_target());
        show_removed(app, &session);
    } else {
        pause(app, &session, WAITS);
    }
    true
}
