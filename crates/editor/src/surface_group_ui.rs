use std::rc::Rc;

use glam::DVec2;
use map_core::surface::FaceId;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::docked_tool::{Link, PREVIEW_REMOVED, WAITS_TO_START};
use crate::face_edit_ui::{FaceDraft, Lost, shared_material};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, GroupProjection, Session};
use crate::ui::preview_image;
use crate::{AppWindow, GroupTextureTool};

const FROM_VIEW: i32 = 1;

pub struct Controller {
    app: slint::Weak<AppWindow>,
    draft: Rc<FaceDraft>,
}

fn show_material(tool: &GroupTextureTool, session: &Session) {
    tool.set_material_image(
        session
            .material_preview(&tool.get_material())
            .ok()
            .map(|image| preview_image(&image))
            .unwrap_or_default(),
    );
}

fn references(faces: &[FaceId]) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        faces
            .iter()
            .map(|face| format!("Brush {} · face {}", face.solid, face.side).into())
            .collect::<Vec<_>>(),
    ))
}

fn load(tool: &GroupTextureTool, session: &Session, draft: &FaceDraft) {
    let faces = draft.follow(session);
    tool.set_faces(faces.len() as i32);
    tool.set_references(references(&faces));
    tool.set_reference_index(0);
    if tool.get_material().trim().is_empty() {
        tool.set_material(shared_material(session, &faces).into());
    }
    tool.set_ready(false);
    tool.set_message("".into());
    tool.set_preview_due(faces.len() > 1);
    show_material(tool, session);
}

fn tiles(value: &str) -> Result<f64, String> {
    value
        .trim()
        .parse()
        .map_err(|_| "Enter how many tiles fit across and down.".to_owned())
}

fn note_lost_preview(tool: &GroupTextureTool, session: &Session, draft: &FaceDraft) {
    let Some(lost) = draft.lost_preview(session) else {
        return;
    };
    tool.set_ready(false);
    match lost {
        Lost::Closed => tool.set_preview_due(true),
        Lost::Replaced => tool.set_message(PREVIEW_REMOVED.into()),
    }
}

fn preview(tool: &GroupTextureTool, session: &mut Session, draft: &FaceDraft) {
    if let Err(error) = draft.check(session) {
        load(tool, session, draft);
        tool.set_message(error.into());
        return;
    }
    let faces = session.selected_faces();
    if faces.is_empty() {
        return;
    }
    let projection = if tool.get_projection() == FROM_VIEW {
        GroupProjection::View
    } else {
        GroupProjection::Face(
            faces
                .get(tool.get_reference_index().max(0) as usize)
                .copied(),
        )
    };
    let material = tool.get_material();
    let result = tiles(&tool.get_repeats_u())
        .and_then(|across| Ok(DVec2::new(across, tiles(&tool.get_repeats_v())?)))
        .and_then(|repeats| {
            session.project_face_group(
                Actor::User,
                &faces,
                projection,
                (!material.trim().is_empty()).then_some(material.trim()),
                repeats,
                true,
            )
        });
    match result {
        Ok(_) => {
            tool.set_ready(draft.remember(session));
            tool.set_message("".into());
        }
        Err(error) => {
            draft.discard(session);
            tool.set_ready(false);
            tool.set_message(error.into());
        }
    }
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let draft = Rc::new(FaceDraft::default());
        let tool = app.global::<GroupTextureTool>();
        tool.on_material_changed({
            let link = link.clone();
            move || {
                link.with(|app, session| {
                    show_material(&app.global::<GroupTextureTool>(), session);
                });
            }
        });
        tool.on_preview({
            let (link, draft) = (link.clone(), draft.clone());
            move || {
                link.with(|app, session| {
                    preview(&app.global::<GroupTextureTool>(), session, &draft);
                });
            }
        });
        tool.on_apply({
            let (link, draft) = (link.clone(), draft.clone());
            move || {
                let applied = link.with(|app, session| match draft.commit(session) {
                    Ok(changed) => {
                        draft.close(session);
                        changed.is_some()
                    }
                    Err(error) => {
                        let tool = app.global::<GroupTextureTool>();
                        tool.set_ready(false);
                        tool.set_message(error.into());
                        false
                    }
                });
                if applied == Some(true) {
                    link.finish();
                }
            }
        });
        tool.on_cancel({
            let draft = draft.clone();
            move || {
                link.with(|_, session| draft.close(session));
                link.finish();
            }
        });
        Self {
            app: app.as_weak(),
            draft,
        }
    }

    pub fn open(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<GroupTextureTool>();
        tool.set_material("".into());
        self.draft.open(session);
        load(&tool, session, &self.draft);
    }

    pub fn refresh(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<GroupTextureTool>();
        let waits = self.draft.continue_start(session);
        if self.draft.has_same_faces(session) {
            note_lost_preview(&tool, session, &self.draft);
        } else {
            load(&tool, session, &self.draft);
        }
        if waits.is_some() || tool.get_message() == WAITS_TO_START {
            tool.set_message(waits.unwrap_or_default().into());
        }
    }

    pub fn choose_material(&self, session: &Session, material: &str) {
        if let Some(app) = self.app.upgrade() {
            let tool = app.global::<GroupTextureTool>();
            tool.set_material(material.into());
            show_material(&tool, session);
            tool.set_preview_due(true);
        }
    }

    pub fn refresh_material(&self, session: &Session) {
        if let Some(app) = self.app.upgrade() {
            show_material(&app.global::<GroupTextureTool>(), session);
        }
    }
}
