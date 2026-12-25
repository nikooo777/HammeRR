use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use glam::{DVec2, DVec3};
use map_core::{
    polygon::MAX_CORNERS,
    primitive::{Axis, PolygonSpec, Shape},
};
use render::Camera;
use slint::{ComponentHandle, ModelRc, VecModel};
use source_formats::vmf::format_number;

use crate::count::count;
use crate::docked_tool::Link;
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Pointer, Session};
use crate::{AppWindow, PolygonCorner, PolygonTool, ui::preview_image};

#[derive(Default)]
struct State {
    points: RefCell<Vec<DVec2>>,
    token: Cell<Option<u64>>,
    source: RefCell<String>,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn number(value: &str) -> Result<f64, String> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| "Enter numbers only.".into())
}

fn axis(tool: &PolygonTool) -> Axis {
    match tool.get_axis() {
        0 => Axis::X,
        1 => Axis::Y,
        _ => Axis::Z,
    }
}

fn axis_index(axis: Axis) -> i32 {
    axis.indices()[2] as i32
}

fn spec(tool: &PolygonTool, points: &[DVec2]) -> Result<PolygonSpec, String> {
    let start = number(&tool.get_start())?;
    let end = start + number(&tool.get_depth())?;
    Ok(PolygonSpec {
        outline: points.to_vec(),
        axis: axis(tool),
        base: start.min(end),
        depth: (end - start).abs(),
        material: tool.get_material().into(),
    })
}

fn show_corners(tool: &PolygonTool, points: &[DVec2]) {
    let rows = points
        .iter()
        .map(|point| PolygonCorner {
            u: format_number(point.x).into(),
            v: format_number(point.y).into(),
        })
        .collect::<Vec<_>>();
    tool.set_corners(ModelRc::new(VecModel::from(rows)));
}

fn show_outline(tool: &PolygonTool, session: &mut Session, points: &[DVec2]) {
    let position = number(&tool.get_start()).unwrap_or_default();
    let [u, v, w] = axis(tool).indices();
    session.set_polygon_outline(
        points
            .iter()
            .map(|point| {
                let mut corner = DVec3::ZERO;
                corner[u] = point.x;
                corner[v] = point.y;
                corner[w] = position;
                corner
            })
            .collect(),
    );
}

fn show_material(tool: &PolygonTool, session: &Session) {
    tool.set_material_image(
        session
            .material_preview(&tool.get_material())
            .ok()
            .map(|image| preview_image(&image))
            .unwrap_or_default(),
    );
}

fn source(session: &Session) -> String {
    format!(
        "{}:{}",
        session.document_generation(),
        session.document().revision()
    )
}

fn drop_preview(tool: &PolygonTool, session: &mut Session, state: &State) {
    if let Some(token) = state.token.take() {
        let _ = session.cancel_primitive_preview(token);
    }
    tool.set_ready(false);
    tool.set_summary("".into());
}

fn changed(tool: &PolygonTool, session: &mut Session, state: &State) {
    tool.set_ready(false);
    tool.set_message("".into());
    let points = state.points.borrow();
    show_outline(tool, session, &points);
    if points.len() < 3 {
        tool.set_preview_due(false);
        drop_preview(tool, session, state);
    } else {
        tool.set_preview_due(true);
    }
}

fn preview(tool: &PolygonTool, session: &mut Session, state: &State) -> Result<(), String> {
    let points = state.points.borrow();
    if points.len() < 3 {
        return Ok(());
    }
    session.create_polygon(Actor::User, spec(tool, &points)?, false, true)?;
    let preview = session
        .primitive_preview()
        .ok_or("The polygon has no preview yet.")?;
    state.token.set(Some(preview.token));
    tool.set_summary(count(preview.ids.len(), "brush", "brushes").into());
    tool.set_ready(true);
    Ok(())
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let state = Rc::new(State::default());
        let tool = app.global::<PolygonTool>();
        tool.on_edited({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<PolygonTool>();
                    show_material(&tool, session);
                    changed(&tool, session, &state);
                });
            }
        });
        tool.on_change_corner({
            let (link, state) = (link.clone(), state.clone());
            move |index, u, v| {
                link.with(|app, session| {
                    let tool = app.global::<PolygonTool>();
                    let point = number(&u).and_then(|u| Ok(DVec2::new(u, number(&v)?)));
                    match point {
                        Ok(point) => {
                            if let Some(corner) = state.points.borrow_mut().get_mut(index as usize)
                            {
                                *corner = point;
                            }
                            changed(&tool, session, &state);
                        }
                        Err(error) => {
                            tool.set_ready(false);
                            tool.set_message(error.into());
                        }
                    }
                });
            }
        });
        tool.on_remove_corner({
            let (link, state) = (link.clone(), state.clone());
            move |index| {
                link.with(|app, session| {
                    let mut points = state.points.borrow_mut();
                    if (index as usize) < points.len() {
                        points.remove(index as usize);
                    }
                    let tool = app.global::<PolygonTool>();
                    show_corners(&tool, &points);
                    drop(points);
                    changed(&tool, session, &state);
                });
            }
        });
        tool.on_undo_corner({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    state.points.borrow_mut().pop();
                    let tool = app.global::<PolygonTool>();
                    show_corners(&tool, &state.points.borrow());
                    changed(&tool, session, &state);
                });
            }
        });
        tool.on_clear_corners({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    state.points.borrow_mut().clear();
                    let tool = app.global::<PolygonTool>();
                    show_corners(&tool, &[]);
                    changed(&tool, session, &state);
                });
            }
        });
        tool.on_preview({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<PolygonTool>();
                    if let Err(error) = preview(&tool, session, &state) {
                        drop_preview(&tool, session, &state);
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_apply({
            let (link, state) = (link.clone(), state.clone());
            move || {
                let applied = link.with(|app, session| {
                    let result = state
                        .token
                        .get()
                        .ok_or_else(|| "The polygon has no preview yet.".to_owned())
                        .and_then(|token| session.commit_primitive_preview(Actor::User, token));
                    match result {
                        Ok(_) => {
                            state.token.set(None);
                            session.set_polygon_outline(Vec::new());
                            true
                        }
                        Err(error) => {
                            app.global::<PolygonTool>().set_message(error.into());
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
                    drop_preview(&app.global::<PolygonTool>(), session, &state);
                    session.set_polygon_outline(Vec::new());
                });
                link.finish();
            }
        });
        Self {
            app: app.as_weak(),
            state,
        }
    }

    pub fn open(&self, session: &mut Session, material: &str) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<PolygonTool>();
        *self.state.source.borrow_mut() = source(session);
        self.state.token.set(None);
        tool.set_message("".into());
        tool.set_summary("".into());
        if !self.adopt(&tool, session) {
            self.state.points.borrow_mut().clear();
            tool.set_start(format_number(session.spatial().elevation).into());
            tool.set_depth(format_number(session.spatial().depth).into());
            tool.set_material(material.into());
            tool.set_ready(false);
        }
        let points = self.state.points.borrow();
        show_corners(&tool, &points);
        show_outline(&tool, session, &points);
        show_material(&tool, session);
    }

    fn adopt(&self, tool: &PolygonTool, session: &Session) -> bool {
        let Some(preview) = session
            .primitive_preview()
            .filter(|preview| preview.spec.shape == Shape::Polygon)
        else {
            return false;
        };
        let normal = preview.spec.axis.indices()[2];
        self.state.token.set(Some(preview.token));
        *self.state.points.borrow_mut() = preview.spec.outline.clone();
        tool.set_axis(axis_index(preview.spec.axis));
        tool.set_start(format_number(preview.spec.mins[normal]).into());
        tool.set_depth(format_number(preview.spec.maxs[normal] - preview.spec.mins[normal]).into());
        tool.set_material(preview.spec.material.clone().into());
        tool.set_summary(count(preview.ids.len(), "brush", "brushes").into());
        tool.set_message("".into());
        tool.set_ready(true);
        tool.set_preview_due(false);
        true
    }

    pub fn refresh(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<PolygonTool>();
        let current = session.primitive_preview().map(|preview| preview.token);
        if current.is_some() && current != self.state.token.get() && self.adopt(&tool, session) {
            let points = self.state.points.borrow();
            show_corners(&tool, &points);
            show_outline(&tool, session, &points);
            show_material(&tool, session);
        } else if current != self.state.token.get() {
            self.state.token.set(None);
            tool.set_ready(false);
        }
        let source = source(session);
        if *self.state.source.borrow() != source {
            *self.state.source.borrow_mut() = source;
            let is_shown = current.is_some() && current == self.state.token.get();
            if !is_shown || session.primitive_preview_is_outdated() {
                changed(&tool, session, &self.state);
            }
        }
    }

    pub fn refresh_material(&self, session: &Session) {
        if let Some(app) = self.app.upgrade() {
            show_material(&app.global::<PolygonTool>(), session);
        }
    }

    pub fn add_corner(
        &self,
        session: &mut Session,
        camera: Camera,
        pointer: Pointer,
    ) -> Result<(), String> {
        let app = self.app.upgrade().ok_or("The editor window is closed.")?;
        let tool = app.global::<PolygonTool>();
        if self.state.points.borrow().len() >= MAX_CORNERS {
            return Err(format!("A polygon can have at most {MAX_CORNERS} corners."));
        }
        if self.state.points.borrow().is_empty() {
            let plane = session.polygon_drawing_plane(camera, pointer)?;
            let depth = number(&tool.get_depth()).unwrap_or(session.spatial().depth);
            tool.set_axis(axis_index(plane.axis));
            tool.set_start(format_number(plane.position).into());
            tool.set_depth(format_number(depth.abs() * plane.outward).into());
        }
        let corner =
            session.polygon_corner_at(camera, pointer, axis(&tool), number(&tool.get_start())?)?;
        if self.state.points.borrow().contains(&corner) {
            return Err("There is already a corner here.".into());
        }
        self.state.points.borrow_mut().push(corner);
        show_corners(&tool, &self.state.points.borrow());
        changed(&tool, session, &self.state);
        Ok(())
    }

    pub fn choose_material(&self, session: &mut Session, material: &str) {
        if let Some(app) = self.app.upgrade() {
            let tool = app.global::<PolygonTool>();
            tool.set_material(material.into());
            show_material(&tool, session);
            changed(&tool, session, &self.state);
        }
    }
}
