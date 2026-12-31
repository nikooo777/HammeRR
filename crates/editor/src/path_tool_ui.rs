use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use glam::DVec3;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::count::count;
use crate::docked_tool::{Link, PREVIEW_REMOVED, check_same_map, number, pick_point, point_label};
use crate::runtime::DocumentAccess;
use crate::session::{
    Actor, LINKED_PATH, Pointer, Session,
    linked_path::{MAX_POINTS, MIN_POINTS, Request},
};
use crate::ui::due_preview::pause;
use crate::{AppWindow, PathTool};

#[derive(Default)]
struct State {
    points: RefCell<Vec<DVec3>>,
    token: Cell<Option<u64>>,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    generation: Rc<Cell<u64>>,
    state: Rc<State>,
}

fn request(tool: &PathTool, points: &[DVec3]) -> Request {
    Request {
        classname: match tool.get_class_index() {
            0 => "path_track",
            _ => "path_corner",
        }
        .into(),
        prefix: tool.get_name().trim().into(),
        points: points.to_vec(),
        closed: tool.get_closed(),
    }
}

fn drop_preview(tool: &PathTool, session: &mut Session, state: &State) {
    if let Some(token) = state.token.take() {
        let _ = session.cancel_linked_path(Actor::User, token);
    }
    tool.set_ready(false);
    tool.set_summary("".into());
}

fn show_points(tool: &PathTool, session: &mut Session, points: &[DVec3]) {
    let labels = points
        .iter()
        .map(|&point| point_label(point).into())
        .collect::<Vec<slint::SharedString>>();
    tool.set_points(ModelRc::new(VecModel::from(labels)));
    session.set_marked_points(points.to_vec());
}

fn preview(tool: &PathTool, session: &mut Session, state: &State) {
    drop_preview(tool, session, state);
    tool.set_message("".into());
    let points = state.points.borrow();
    if points.len() < MIN_POINTS {
        return;
    }
    let snapshot = session.linked_path_stamp();
    match session.preview_linked_path(Actor::User, request(tool, &points), &snapshot) {
        Ok(report) => {
            state.token.set(report["preview"]["token"].as_u64());
            tool.set_ready(true);
            tool.set_summary(count(points.len(), "linked point", "linked points").into());
        }
        Err(error) => tool.set_message(error.into()),
    }
}

/// Another action closed the preview, or put another one in its place.
fn lose_preview(tool: &PathTool, state: &State) {
    state.token.set(None);
    tool.set_ready(false);
    tool.set_summary("".into());
    tool.set_message(PREVIEW_REMOVED.into());
}

fn changed(tool: &PathTool, session: &mut Session, state: &State) {
    show_points(tool, session, &state.points.borrow());
    preview(tool, session, state);
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let (link, generation) = Link::for_drawing(app, access);
        let state = Rc::new(State::default());
        let tool = app.global::<PathTool>();
        tool.on_remove_point({
            let (link, state) = (link.clone(), state.clone());
            move |index| {
                link.with(|app, session| {
                    let index = index.max(0) as usize;
                    if index < state.points.borrow().len() {
                        state.points.borrow_mut().remove(index);
                    }
                    changed(&app.global::<PathTool>(), session, &state);
                });
            }
        });
        tool.on_undo_point({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    state.points.borrow_mut().pop();
                    changed(&app.global::<PathTool>(), session, &state);
                });
            }
        });
        tool.on_clear_points({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    state.points.borrow_mut().clear();
                    changed(&app.global::<PathTool>(), session, &state);
                });
            }
        });
        tool.on_preview({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    preview(&app.global::<PathTool>(), session, &state);
                });
            }
        });
        tool.on_apply({
            let (link, state) = (link.clone(), state.clone());
            move || {
                let applied = link.with(|app, session| {
                    let tool = app.global::<PathTool>();
                    if tool.get_preview_due() {
                        tool.set_preview_due(false);
                        preview(&tool, session, &state);
                    }
                    let Some(token) = state.token.get() else {
                        return false;
                    };
                    match session.apply_linked_path(Actor::User, token) {
                        Ok(_) => {
                            state.token.set(None);
                            session.set_marked_points(Vec::new());
                            true
                        }
                        Err(_) if session.linked_path_token() != Some(token) => {
                            lose_preview(&tool, &state);
                            false
                        }
                        Err(error) => {
                            if !session.may_renew(&[LINKED_PATH]) {
                                pause(app, session, &error);
                                return false;
                            }
                            preview(&tool, session, &state);
                            if tool.get_ready() {
                                tool.set_message(error.into());
                            }
                            false
                        }
                    }
                });
                if applied == Some(true) {
                    link.finish();
                }
            }
        });
        tool.on_cancel({
            let state = state.clone();
            move || {
                link.with(|app, session| {
                    drop_preview(&app.global::<PathTool>(), session, &state);
                    session.set_marked_points(Vec::new());
                });
                link.finish();
            }
        });
        Self {
            app: app.as_weak(),
            generation,
            state,
        }
    }

    pub fn refresh(&self, session: &mut Session) {
        if self.generation.get() != session.document_generation() {
            self.open(session);
            return;
        }
        let token = self.state.token.get();
        if let Some(app) = self.app.upgrade()
            && token.is_some()
            && token != session.linked_path_token()
        {
            lose_preview(&app.global::<PathTool>(), &self.state);
        }
    }

    pub fn open(&self, session: &mut Session) {
        self.generation.set(session.document_generation());
        if let Some(app) = self.app.upgrade() {
            self.state.points.borrow_mut().clear();
            self.state.token.set(None);
            changed(&app.global::<PathTool>(), session, &self.state);
        }
    }

    pub fn add_point(
        &self,
        session: &mut Session,
        camera: render::Camera,
        pointer: Pointer,
    ) -> Result<(), String> {
        check_same_map(session, self.generation.get())?;
        let Some(app) = self.app.upgrade() else {
            return Ok(());
        };
        let tool = app.global::<PathTool>();
        let height = number(&tool.get_height(), "height")?;
        if self.state.points.borrow().len() >= MAX_POINTS {
            return Err(format!("A path has at most {MAX_POINTS} points."));
        }
        let plane = session.polygon_drawing_plane(camera, pointer)?;
        let point = pick_point(session, camera, pointer, plane)? + DVec3::Z * height;
        self.state.points.borrow_mut().push(point);
        changed(&tool, session, &self.state);
        Ok(())
    }
}
