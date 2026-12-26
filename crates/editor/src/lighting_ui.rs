use std::cell::Cell;
use std::rc::Rc;

use map_core::surface::{self, FaceId, SurfaceEdit};
use render::SurfaceView;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::count::count;
use crate::docked_tool::Link;
use crate::face_edit_ui::{FaceDraft, lightmap_scale, shared_number};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Session};
use crate::ui::due_preview;
use crate::{AppWindow, LightingGroup, LightingTool};

const KEEP: i32 = 0;
const ADD: i32 = 1;
const REMOVE: i32 = 2;

const VIEW_DENSITY: i32 = 1;
const VIEW_GROUP: i32 = 2;

#[derive(Default)]
struct State {
    draft: FaceDraft,
    view_before: Cell<Option<SurfaceView>>,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn groups(session: &Session, faces: &[FaceId]) -> ModelRc<LightingGroup> {
    let masks = faces
        .iter()
        .filter_map(|face| surface::side(session.document(), *face))
        .map(|side| side.smoothing_groups.unwrap_or(0))
        .collect::<Vec<_>>();
    let values: Vec<_> = (1..=32)
        .map(|number| {
            let bit = 1 << (number - 1);
            let members = masks.iter().filter(|mask| **mask & bit != 0).count();
            LightingGroup {
                number,
                state: if members == 0 {
                    0
                } else if members == masks.len() {
                    1
                } else {
                    -1
                },
                action: KEEP,
            }
        })
        .collect();
    ModelRc::new(VecModel::from(values))
}

fn load(tool: &LightingTool, session: &Session, state: &State) {
    let faces = state.draft.follow(session);
    tool.set_faces(faces.len() as i32);
    tool.set_lightmap_scale(shared_number(&state.draft.sides(), |side| {
        f64::from(side.lightmap_scale)
    }));
    tool.set_groups(groups(session, &faces));
    tool.set_ready(false);
    tool.set_preview_due(false);
}

fn show_view(tool: &LightingTool, session: &Session) {
    let view = session.view();
    tool.set_view_mode(match view.surface {
        SurfaceView::LightmapDensity => VIEW_DENSITY,
        SurfaceView::SmoothingGroups => VIEW_GROUP,
        _ => 0,
    });
    tool.set_view_group(view.smoothing_group as i32);
}

fn patch(tool: &LightingTool) -> Result<SurfaceEdit, String> {
    let mut patch = SurfaceEdit {
        lightmap_scale: lightmap_scale(&tool.get_lightmap_scale())?,
        ..Default::default()
    };
    for group in tool.get_groups().iter() {
        let bit = 1 << (group.number - 1);
        match group.action {
            ADD => patch.smoothing_add |= bit,
            REMOVE => patch.smoothing_remove |= bit,
            _ => {}
        }
    }
    Ok(patch)
}

fn preview(tool: &LightingTool, session: &mut Session, state: &State) -> Result<(), String> {
    tool.set_preview_due(false);
    if let Err(error) = state.draft.check(session) {
        load(tool, session, state);
        return Err(error);
    }
    let faces = session.selected_faces();
    if faces.is_empty() {
        return Ok(());
    }
    let result =
        patch(tool).and_then(|patch| session.edit_faces(Actor::User, &faces, patch, false, true));
    tool.set_summary("".into());
    let result = state.draft.record_preview(session, result);
    tool.set_ready(result.is_ok());
    result?;
    tool.set_message("".into());
    Ok(())
}

fn commit(tool: &LightingTool, session: &mut Session, state: &State) -> Result<(), String> {
    if tool.get_preview_due() {
        preview(tool, session, state)?;
    } else {
        state.draft.check(session)?;
    }
    tool.set_ready(false);
    if let Some(changed) = state.draft.commit(session)? {
        load(tool, session, state);
        tool.set_summary(format!("Changed {}", count(changed, "face", "faces")).into());
    }
    Ok(())
}

fn set_group(tool: &LightingTool, index: usize, member: bool) {
    let groups = tool.get_groups();
    if let Some(mut group) = groups.row_data(index) {
        group.state = i32::from(member);
        group.action = if member { ADD } else { REMOVE };
        groups.set_row_data(index, group);
        tool.set_preview_due(true);
    }
}

fn change_view(tool: &LightingTool, session: &mut Session, state: &State) {
    let current = session.view().surface;
    let before = state.view_before.get().unwrap_or(match current {
        SurfaceView::LightmapDensity | SurfaceView::SmoothingGroups => SurfaceView::Textured,
        other => other,
    });
    state.view_before.set(Some(before));
    let mode = match tool.get_view_mode() {
        VIEW_DENSITY => SurfaceView::LightmapDensity,
        VIEW_GROUP => SurfaceView::SmoothingGroups,
        _ => before,
    };
    let result = session.set_surface_view(mode, tool.get_view_group() as u32);
    tool.set_message(result.err().unwrap_or_default().into());
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let state = Rc::new(State::default());
        let tool = app.global::<LightingTool>();
        tool.on_toggle_group({
            let link = link.clone();
            move |index| {
                link.with(|app, _| {
                    let tool = app.global::<LightingTool>();
                    let index = index as usize;
                    let member = tool
                        .get_groups()
                        .row_data(index)
                        .is_some_and(|group| group.state != 1);
                    set_group(&tool, index, member);
                });
            }
        });
        tool.on_clear_groups({
            let link = link.clone();
            move || {
                link.with(|app, _| {
                    let tool = app.global::<LightingTool>();
                    for index in 0..tool.get_groups().row_count() {
                        set_group(&tool, index, false);
                    }
                });
            }
        });
        tool.on_view_changed({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    change_view(&app.global::<LightingTool>(), session, &state);
                });
            }
        });
        tool.on_preview({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<LightingTool>();
                    if let Err(error) = preview(&tool, session, &state) {
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_apply({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<LightingTool>();
                    if let Err(error) = commit(&tool, session, &state) {
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_cancel({
            let state = state.clone();
            move || {
                link.with(|_, session| {
                    state.draft.close(session);
                    if let Some(before) = state.view_before.take() {
                        let group = session.view().smoothing_group;
                        let _ = session.set_surface_view(before, group);
                    }
                });
                link.finish();
            }
        });
        Self {
            app: app.as_weak(),
            state,
        }
    }

    pub fn open(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<LightingTool>();
        tool.set_message("".into());
        tool.set_summary("".into());
        self.state.draft.open(session);
        load(&tool, session, &self.state);
        show_view(&tool, session);
    }

    pub fn refresh(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<LightingTool>();
        if due_preview::needs_face_reload(&app, session, &self.state.draft) {
            load(&tool, session, &self.state);
        }
        show_view(&tool, session);
    }

    pub fn has_changes(&self) -> bool {
        self.state.draft.has_changes()
    }

    pub fn keep_changes(&self, app: &AppWindow, session: &mut Session) -> Result<(), String> {
        commit(&app.global::<LightingTool>(), session, &self.state)
    }
}
