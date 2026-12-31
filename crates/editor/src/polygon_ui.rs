use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use glam::{DVec2, DVec3};
use map_core::{
    ObjectId,
    polygon::MAX_CORNERS,
    primitive::{Axis, MAX_COORDINATE, MIN_SIZE, PolygonSpec, Shape},
    surface::FaceId,
};
use render::Camera;
use slint::{ComponentHandle, Model, VecModel};
use source_formats::vmf::format_number;

use crate::count::count;
use crate::docked_tool::{
    Link, check_same_map, drawing_material, face_label, number, optional_number,
};
use crate::runtime::DocumentAccess;
use crate::session::{
    Actor, DrawingPlane, Pointer, Session, outside_changes::EditTarget, primitives::Corridor,
};
use crate::{AppWindow, PolygonCorner, PolygonTool, ui::preview_image};

#[derive(Default)]
struct State {
    corners: Rc<VecModel<PolygonCorner>>,
    token: Cell<Option<u64>>,
    revision: Cell<u64>,
    walls: RefCell<Option<(EditTarget, Vec<FaceId>)>>,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    generation: Rc<Cell<u64>>,
    state: Rc<State>,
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

fn show_plane(tool: &PolygonTool, plane: DrawingPlane, depth: f64) {
    tool.set_axis(axis_index(plane.axis));
    tool.set_start(format_number(plane.position).into());
    if !tool.get_depth_edited() {
        tool.set_depth(format_number(depth).into());
    }
}

fn needs_plane(tool: &PolygonTool) -> bool {
    !tool.get_plane_edited() && tool.get_corners().row_count() == 0
}

pub(crate) fn follow_grid(tool: &PolygonTool, session: &Session) {
    if needs_plane(tool) {
        let plane = session.grid_drawing_plane(session.camera().projection);
        show_plane(tool, plane, session.spatial().depth);
    }
}

fn clear_corners(tool: &PolygonTool, session: &mut Session, state: &State) {
    state.corners.clear();
    tool.set_plane_edited(false);
    tool.set_depth_edited(false);
    changed(tool, session, state);
}

fn wall_choices(session: &Session) -> Result<Vec<(FaceId, String)>, String> {
    let (solid, selected) = match (
        session.selected_faces().as_slice(),
        session.selected_ids().as_slice(),
    ) {
        ([face], _) => (face.solid, Some(*face)),
        ([], [ObjectId::Solid(id)]) => (*id, None),
        _ => return Ok(Vec::new()),
    };
    let walls: Vec<_> = map_core::hollow::corridor_walls(session.document(), solid)
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|(face, _)| selected.is_none_or(|chosen| chosen == *face))
        .map(|(face, normal)| (face, face_label(None, face.side, Some(normal))))
        .collect();
    if walls.is_empty() {
        return Err("Select a vertical wall of a room.".into());
    }
    Ok(walls)
}

fn refresh_walls(tool: &PolygonTool, session: &Session, state: &State) {
    if state.corners.row_count() != 0 {
        return;
    }
    let target = session.edit_target();
    if state
        .walls
        .borrow()
        .as_ref()
        .is_some_and(|(shown, _)| *shown == target)
    {
        return;
    }
    let previous = state
        .walls
        .borrow()
        .as_ref()
        .and_then(|(_, walls)| walls.get(tool.get_wall_index() as usize).copied());
    tool.set_wall_error("".into());
    let (walls, labels): (Vec<_>, Vec<slint::SharedString>) = match wall_choices(session) {
        Ok(choices) => choices
            .into_iter()
            .map(|(face, label)| (face, label.into()))
            .unzip(),
        Err(error) => {
            tool.set_wall_error(error.into());
            (Vec::new(), Vec::new())
        }
    };
    let index = previous.and_then(|old| walls.iter().position(|&id| old == id));
    if index.is_none() && tool.get_from_wall() {
        tool.set_from_wall(false);
        tool.set_message("The wall changed. Check the selection before you continue.".into());
    }
    tool.set_wall_names(Rc::new(VecModel::from(labels)).into());
    tool.set_wall_index(index.unwrap_or(0) as i32);
    state.walls.replace(Some((target, walls)));
}

fn use_wall(tool: &PolygonTool, session: &mut Session, state: &State) -> Result<(), String> {
    if !tool.get_from_wall() {
        return Err("Open From wall and check the selection.".into());
    }
    if state.corners.row_count() != 0
        || session.primitive_preview().is_some()
        || session.is_agent_at_risk(&[])
    {
        return Err("Finish the current draft before starting a corridor.".into());
    }
    let walls = state.walls.borrow();
    let (target, choices) = walls.as_ref().ok_or("Select a room or wall.")?;
    if *target != session.edit_target() {
        return Err("The room changed. Check the wall and try again.".into());
    }
    let wall = *choices
        .get(tool.get_wall_index() as usize)
        .ok_or("Choose a wall.")?;
    let corridor = Corridor {
        length: number(&tool.get_length(), "corridor length")?,
        width: optional_number(&tool.get_width(), "corridor width")?,
        offset: number(&tool.get_offset(), "corridor offset")?,
        material: tool.get_material().into(),
    };
    drop(walls);
    session.create_corridor(Actor::User, wall, corridor, true)?;
    if !state.adopt(tool, session) {
        return Err("The corridor has no polygon preview.".into());
    }
    Ok(())
}

fn row(point: DVec2) -> PolygonCorner {
    PolygonCorner {
        u: format_number(point.x).into(),
        v: format_number(point.y).into(),
    }
}

struct Draft {
    points: Vec<DVec2>,
    axis: Axis,
    start: f64,
    depth: f64,
}

fn draft(tool: &PolygonTool, picked: Option<DrawingPlane>) -> Result<Draft, String> {
    let mut depth = number(&tool.get_depth(), "depth")?;
    if depth.abs() < MIN_SIZE {
        return Err(format!("Use a depth of at least {MIN_SIZE} units."));
    }
    let (axis, start) = if let Some(plane) = picked {
        if !tool.get_depth_edited() {
            depth = depth.abs() * plane.outward;
        }
        (plane.axis, plane.position)
    } else {
        (axis(tool), number(&tool.get_start(), "start position")?)
    };
    if start.abs().max((start + depth).abs()) > MAX_COORDINATE {
        return Err(format!(
            "Keep the start and end within ±{MAX_COORDINATE} units."
        ));
    }
    let mut points = Vec::new();
    for (index, corner) in tool.get_corners().iter().enumerate() {
        let name = format!("coordinate at corner {}", index + 1);
        let point = DVec2::new(number(&corner.u, &name)?, number(&corner.v, &name)?);
        if point.abs().max_element() > MAX_COORDINATE {
            return Err(format!(
                "Keep corner {} within ±{MAX_COORDINATE} units.",
                index + 1
            ));
        }
        points.push(point);
    }
    Ok(Draft {
        points,
        axis,
        start,
        depth,
    })
}

fn outline(axis: Axis, position: f64, points: &[DVec2]) -> Vec<DVec3> {
    let [u, v, w] = axis.indices();
    points
        .iter()
        .map(|point| {
            let mut corner = DVec3::ZERO;
            corner[u] = point.x;
            corner[v] = point.y;
            corner[w] = position;
            corner
        })
        .collect()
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

fn drop_preview(tool: &PolygonTool, session: &mut Session, state: &State) {
    if let Some(token) = state.token.take() {
        let _ = session.cancel_primitive_preview(token);
    }
    tool.set_ready(false);
    tool.set_summary("".into());
}

fn changed(tool: &PolygonTool, session: &mut Session, state: &State) {
    follow_grid(tool, session);
    tool.set_ready(false);
    tool.set_message("".into());
    refresh_walls(tool, session, state);
    let ready = match draft(tool, None) {
        Ok(draft) => {
            session.set_polygon_outline(outline(draft.axis, draft.start, &draft.points));
            draft.points.len() >= 3
        }
        Err(error) => {
            session.set_polygon_outline(Vec::new());
            tool.set_message(error.into());
            false
        }
    };
    tool.set_preview_due(ready);
    if !ready {
        drop_preview(tool, session, state);
    }
}

fn preview(tool: &PolygonTool, session: &mut Session, state: &State) -> Result<(), String> {
    let draft = draft(tool, None)?;
    if draft.points.len() < 3 {
        return Ok(());
    }
    let spec = PolygonSpec {
        outline: draft.points,
        axis: draft.axis,
        base: draft.start.min(draft.start + draft.depth),
        depth: draft.depth.abs(),
        material: tool.get_material().into(),
    };
    session.create_polygon(Actor::User, spec, false, true)?;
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
        let (link, generation) = Link::for_drawing(app, access);
        let state = Rc::new(State::default());
        let tool = app.global::<PolygonTool>();
        tool.set_corners(state.corners.clone().into());
        tool.on_use_wall({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<PolygonTool>();
                    if let Err(error) = use_wall(&tool, session, &state) {
                        tool.set_message(error.into());
                    }
                });
            }
        });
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
                    if (index as usize) < state.corners.row_count() {
                        state
                            .corners
                            .set_row_data(index as usize, PolygonCorner { u, v });
                        changed(&tool, session, &state);
                    }
                });
            }
        });
        tool.on_remove_corner({
            let (link, state) = (link.clone(), state.clone());
            move |index| {
                link.with(|app, session| {
                    if (index as usize) < state.corners.row_count() {
                        state.corners.remove(index as usize);
                    }
                    changed(&app.global::<PolygonTool>(), session, &state);
                });
            }
        });
        tool.on_undo_corner({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    if let Some(index) = state.corners.row_count().checked_sub(1) {
                        state.corners.remove(index);
                        changed(&app.global::<PolygonTool>(), session, &state);
                    }
                });
            }
        });
        tool.on_clear_corners({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    clear_corners(&app.global::<PolygonTool>(), session, &state);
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
                        .filter(|_| app.global::<PolygonTool>().get_ready())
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
            generation,
            state,
        }
    }

    pub fn open(&self, session: &mut Session, material: &str) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<PolygonTool>();
        self.generation.set(session.document_generation());
        self.state.revision.set(session.document().revision());
        self.state.token.set(None);
        tool.set_preview_due(false);
        tool.set_message("".into());
        tool.set_summary("".into());
        self.state.walls.take();
        tool.set_from_wall(false);
        tool.set_length("256".into());
        tool.set_width("".into());
        tool.set_offset("0".into());
        if !self.state.adopt(&tool, session) {
            clear_corners(&tool, session, &self.state);
            tool.set_material(material.into());
        }
        show_material(&tool, session);
    }
}

impl State {
    fn adopt(&self, tool: &PolygonTool, session: &mut Session) -> bool {
        let Some(preview) = session
            .primitive_preview()
            .filter(|preview| preview.spec.shape == Shape::Polygon)
        else {
            return false;
        };
        let normal = preview.spec.axis.indices()[2];
        tool.set_plane_edited(true);
        tool.set_depth_edited(true);
        self.token.set(Some(preview.token));
        let points = &preview.spec.outline;
        self.corners
            .set_vec(points.iter().copied().map(row).collect::<Vec<_>>());
        tool.set_axis(axis_index(preview.spec.axis));
        tool.set_start(format_number(preview.spec.mins[normal]).into());
        tool.set_depth(format_number(preview.spec.maxs[normal] - preview.spec.mins[normal]).into());
        tool.set_material(preview.spec.material.clone().into());
        tool.set_summary(count(preview.ids.len(), "brush", "brushes").into());
        tool.set_message("".into());
        tool.set_ready(true);
        tool.set_preview_due(false);
        session.set_polygon_outline(outline(
            preview.spec.axis,
            preview.spec.mins[normal],
            points,
        ));
        true
    }
}

impl Controller {
    pub fn refresh(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if self.generation.get() != session.document_generation() {
            self.open(session, drawing_material(&app.get_material()));
            return;
        }
        let tool = app.global::<PolygonTool>();
        let current = session.primitive_preview().map(|preview| preview.token);
        if current.is_some()
            && current != self.state.token.get()
            && self.state.adopt(&tool, session)
        {
            show_material(&tool, session);
        } else if current != self.state.token.get() {
            self.state.token.set(None);
            tool.set_ready(false);
        }
        let revision = session.document().revision();
        if self.state.revision.replace(revision) != revision {
            let is_shown = current.is_some() && current == self.state.token.get();
            if !is_shown || session.primitive_preview_is_outdated() {
                changed(&tool, session, &self.state);
            }
        }
        refresh_walls(&tool, session, &self.state);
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
        check_same_map(session, self.generation.get())?;
        let app = self.app.upgrade().ok_or("The editor window is closed.")?;
        let tool = app.global::<PolygonTool>();
        if self.state.corners.row_count() >= MAX_CORNERS {
            return Err(format!("A polygon can have at most {MAX_CORNERS} corners."));
        }
        if self.state.corners.row_count() == 0 && tool.get_from_wall() {
            return Err("Click Use wall or close From wall to draw individual corners.".into());
        }
        let picked = if needs_plane(&tool) {
            Some(session.polygon_drawing_plane(camera, pointer)?)
        } else {
            None
        };
        let draft = draft(&tool, picked)?;
        let corner = session.polygon_corner_at(camera, pointer, draft.axis, draft.start)?;
        if draft.points.contains(&corner) {
            return Err("There is already a corner here.".into());
        }
        if let Some(plane) = picked {
            show_plane(&tool, plane, draft.depth);
        }
        self.state.corners.push(row(corner));
        changed(&tool, session, &self.state);
        Ok(())
    }

    pub fn choose_material(&self, session: &mut Session, material: &str) -> Result<(), String> {
        check_same_map(session, self.generation.get())?;
        let app = self.app.upgrade().ok_or("The editor window is closed.")?;
        let tool = app.global::<PolygonTool>();
        tool.set_material(material.into());
        show_material(&tool, session);
        changed(&tool, session, &self.state);
        Ok(())
    }
}
