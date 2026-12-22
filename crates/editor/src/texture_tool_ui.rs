use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use map_core::surface::{self, Alignment, FaceId, Justify, SurfaceEdit};
use slint::{ComponentHandle, SharedString};
use source_formats::vmf::Side;

use crate::count::count;
use crate::docked_tool::Link;
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Session};
use crate::ui::{common_face_number, preview_image};
use crate::{AppWindow, TextureAction, TextureTool};

#[derive(Clone, PartialEq)]
struct Target {
    faces: Vec<FaceId>,
    generation: u64,
    revision: u64,
}

impl Target {
    fn current(session: &Session) -> Self {
        Self {
            faces: session.selected_faces(),
            generation: session.document_generation(),
            revision: session.document().revision(),
        }
    }
}

#[derive(Default)]
struct State {
    target: RefCell<Option<Target>>,
    token: Cell<Option<u64>>,
    tint_hidden: Cell<bool>,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn number(value: SharedString, name: &str) -> Result<Option<f64>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(Some)
        .ok_or_else(|| format!("Enter the {name} as a number."))
}

fn shared_material(session: &Session, faces: &[FaceId]) -> String {
    let mut names = faces
        .iter()
        .filter_map(|face| surface::side(session.document(), *face))
        .map(|side| side.material.to_ascii_lowercase());
    let Some(first) = names.next() else {
        return String::new();
    };
    if names.all(|name| name == first) {
        first
    } else {
        String::new()
    }
}

fn show_material(tool: &TextureTool, session: &Session) {
    tool.set_material_image(
        session
            .material_preview(&tool.get_material())
            .ok()
            .map(|image| preview_image(&image))
            .unwrap_or_default(),
    );
}

fn load(tool: &TextureTool, session: &Session, state: &State) {
    let target = Target::current(session);
    let (document, faces) = (session.document(), &target.faces);
    let shared = |value: fn(&Side) -> f64| common_face_number(document, faces, value);
    tool.set_faces(faces.len() as i32);
    tool.set_material(shared_material(session, faces).into());
    tool.set_shift_u(shared(|side| side.u_axis.offset));
    tool.set_shift_v(shared(|side| side.v_axis.offset));
    tool.set_scale_u(shared(|side| side.u_axis.scale));
    tool.set_scale_v(shared(|side| side.v_axis.scale));
    tool.set_rotation(shared(|side| side.rotation));
    tool.set_lightmap_scale(shared(|side| f64::from(side.lightmap_scale)));
    tool.set_ready(false);
    tool.set_preview_due(false);
    show_material(tool, session);
    state.token.set(None);
    state.target.replace(Some(target));
}

fn patch(tool: &TextureTool) -> Result<SurfaceEdit, String> {
    let material = tool.get_material();
    Ok(SurfaceEdit {
        material: (!material.trim().is_empty()).then(|| material.trim().to_owned()),
        shift_u: number(tool.get_shift_u(), "offset")?,
        shift_v: number(tool.get_shift_v(), "offset")?,
        scale_u: number(tool.get_scale_u(), "scale")?,
        scale_v: number(tool.get_scale_v(), "scale")?,
        rotation: number(tool.get_rotation(), "rotation")?,
        lightmap_scale: number(tool.get_lightmap_scale(), "lightmap scale")?.map(|scale| {
            scale
                .round()
                .clamp(1.0, f64::from(surface::MAX_LIGHTMAP_SCALE)) as u32
        }),
        ..Default::default()
    })
}

fn drop_preview(tool: &TextureTool, session: &mut Session, state: &State) {
    if let Some(token) = state.token.take()
        && session.face_preview_token() == Some(token)
    {
        session.cancel_face_preview();
    }
    tool.set_ready(false);
}

fn preview(tool: &TextureTool, session: &mut Session, state: &State) {
    let faces = session.selected_faces();
    if faces.is_empty() {
        return;
    }
    let result =
        patch(tool).and_then(|patch| session.edit_faces(Actor::User, &faces, patch, false, true));
    match result {
        Ok(_) => {
            state.token.set(session.face_preview_token());
            tool.set_ready(state.token.get().is_some());
            tool.set_message("".into());
            tool.set_summary("".into());
        }
        Err(error) => {
            drop_preview(tool, session, state);
            tool.set_message(error.into());
        }
    }
}

fn commit(tool: &TextureTool, session: &mut Session, state: &State) -> Result<(), String> {
    if tool.get_preview_due() {
        tool.set_preview_due(false);
        preview(tool, session, state);
    }
    let Some(token) = state.token.take() else {
        return Ok(());
    };
    tool.set_ready(false);
    session.check_face_preview_token(Some(token))?;
    let changed = session.commit_face_preview(Actor::User)?;
    tool.set_summary(format!("Changed {}", count(changed, "face", "faces")).into());
    Ok(())
}

fn act(session: &mut Session, action: TextureAction, rotation: f64) -> Result<usize, String> {
    let mut patch = SurfaceEdit::default();
    let mut fit = false;
    match action {
        TextureAction::Left => patch.justify_u = Some((Justify::Start, 0)),
        TextureAction::Center => patch.justify_u = Some((Justify::Center, 0)),
        TextureAction::Right => patch.justify_u = Some((Justify::End, 0)),
        TextureAction::Top => patch.justify_v = Some((Justify::Start, 0)),
        TextureAction::Middle => patch.justify_v = Some((Justify::Center, 0)),
        TextureAction::Bottom => patch.justify_v = Some((Justify::End, 0)),
        TextureAction::Fit => fit = true,
        TextureAction::World | TextureAction::Face => {
            patch.alignment = Some(match action {
                TextureAction::World => Alignment::World,
                _ => Alignment::Face,
            });
            patch.rotation = Some(0.0);
        }
        TextureAction::Turn => patch.rotation = Some((rotation + 90.0).rem_euclid(360.0)),
    }
    let faces = session.selected_faces();
    session.edit_faces(Actor::User, &faces, patch, fit, false)
}

fn show_tint(session: &mut Session, shown: bool) {
    let mut view = session.view();
    if view.selection_tint != shown {
        view.selection_tint = shown;
        let _ = session.set_view(view);
    }
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let state = Rc::new(State::default());
        let tool = app.global::<TextureTool>();
        tool.on_material_changed({
            let link = link.clone();
            move || {
                link.with(|app, session| show_material(&app.global::<TextureTool>(), session));
            }
        });
        tool.on_act({
            let (link, state) = (link.clone(), state.clone());
            move |action| {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    let result = commit(&tool, session, &state).and_then(|()| {
                        let rotation = number(tool.get_rotation(), "rotation")?.unwrap_or_default();
                        act(session, action, rotation)
                    });
                    load(&tool, session, &state);
                    match result {
                        Ok(changed) => {
                            tool.set_message("".into());
                            tool.set_summary(
                                format!("Changed {}", count(changed, "face", "faces")).into(),
                            );
                        }
                        Err(error) => tool.set_message(error.into()),
                    }
                });
            }
        });
        tool.on_preview({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    preview(&app.global::<TextureTool>(), session, &state);
                });
            }
        });
        tool.on_apply({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    if let Err(error) = commit(&tool, session, &state) {
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_cancel({
            let state = state.clone();
            move || {
                link.with(|app, session| {
                    drop_preview(&app.global::<TextureTool>(), session, &state);
                    state.target.take();
                    if state.tint_hidden.take() {
                        show_tint(session, true);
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
        let tool = app.global::<TextureTool>();
        tool.set_message("".into());
        tool.set_summary("".into());
        self.keep_changes(session);
        session.cancel_face_preview();
        session.select_faces_of_selection();
        if session.view().selection_tint {
            self.state.tint_hidden.set(true);
            show_tint(session, false);
        }
        load(&tool, session, &self.state);
    }

    pub fn refresh(&self, session: &Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if self.state.target.borrow().as_ref() != Some(&Target::current(session)) {
            load(&app.global::<TextureTool>(), session, &self.state);
        }
    }

    pub fn keep_changes(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<TextureTool>();
        if let Err(error) = commit(&tool, session, &self.state) {
            tool.set_message(error.into());
        }
    }

    pub fn choose_material(&self, session: &Session, material: &str) {
        if let Some(app) = self.app.upgrade() {
            let tool = app.global::<TextureTool>();
            tool.set_material(material.into());
            show_material(&tool, session);
            tool.set_preview_due(true);
        }
    }

    pub fn refresh_material(&self, session: &Session) {
        if let Some(app) = self.app.upgrade() {
            show_material(&app.global::<TextureTool>(), session);
        }
    }
}
