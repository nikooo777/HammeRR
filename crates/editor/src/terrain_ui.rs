use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
};

use editor_core::session::terrain_removal::Request;
use editor_core::session::terrain_vertices::{
    MAX_HEIGHT_CSV_BYTES, VertexSetFace, parse_height_csv,
};
use glam::{DVec2, DVec3};
use map_core::clip::TerrainBlendMode;
use map_core::displacement::{
    Operation, VertexSet, VertexValue,
    brush::{Axis, Blend, Brush, Sculpt},
    collision::Settings,
    edit::TerrainGrid,
    triangles::{Choice, Settings as TriangleAccess, Triangle},
};
use map_core::{query::Ray, surface::FaceId};
use render::BrushGuide;
use slint::{ComponentHandle, SharedString};
use source_formats::vmf::Side;

use crate::count::count;
use crate::docked_tool::{HiddenTint, Link, SelectionStart, WAITS_TO_START, check_same_map};
use crate::face_edit_ui::stored_sides;
use crate::path_picker::{self, Picker};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Pointer, Session, TERRAIN_HANDLES};
use crate::{AppWindow, DockedTool, TerrainBrush, TerrainChange, TerrainMode, TerrainTool};

const PAINT_START_PIXELS: f64 = 6.0;
const ARROWS_REMOVED: &str = "Another action removed the arrows. Click a point to see them again.";
const TERRAIN_CHANGED: &str =
    "Something else was changed or opened meanwhile. Choose the height file again.";

type Points = Vec<(FaceId, Vec<usize>)>;

#[derive(Clone, PartialEq)]
struct Target {
    faces: Vec<FaceId>,
    generation: u64,
    revision: u64,
    highlight: Option<u64>,
}

impl Target {
    fn current(session: &Session) -> Self {
        let vmf = session.document().vmf();
        Self {
            faces: session
                .selected_faces()
                .into_iter()
                .filter(|face| map_core::overlay::is_terrain(vmf, *face))
                .collect(),
            generation: session.document_generation(),
            revision: session.document().revision(),
            highlight: session.terrain_highlight_token(),
        }
    }
}

#[derive(Default)]
struct State {
    target: RefCell<Option<Target>>,
    sizes: RefCell<Vec<usize>>,
    sides: RefCell<Vec<Side>>,
    points: RefCell<Points>,
    triangles: RefCell<Points>,
    heights: RefCell<Option<Vec<VertexSetFace>>>,
    mask: Cell<Option<u64>>,
    preview: Cell<Option<u64>>,
    removal: Cell<Option<u64>>,
    stroke: Cell<Option<u64>>,
    handles: Cell<Option<u64>>,
    are_handles_closed: Cell<bool>,
    own_highlight: Cell<Option<u64>>,
    followed_highlight: Cell<Option<u64>>,
    pressed: Cell<bool>,
    pressed_at: Cell<Option<DVec2>>,
    dragging: Cell<bool>,
    start: SelectionStart,
    tint: HiddenTint,
}

/// What an operation of the panel put into the view.
enum Shown {
    Nothing,
    Faces,
    Removal,
}

impl State {
    fn faces(&self) -> Vec<FaceId> {
        self.target
            .borrow()
            .as_ref()
            .map(|target| target.faces.clone())
            .unwrap_or_default()
    }

    fn release(&self, session: &mut Session) {
        self.dragging.set(false);
        if let Some(token) = self.handles.take() {
            let _ = session.cancel_terrain_move_handles(token);
        }
        if let Some(token) = self.stroke.take() {
            let _ = session.cancel_terrain_stroke(token);
        }
        if let Some(token) = self.preview.take()
            && session.face_preview_token() == Some(token)
        {
            session.cancel_face_preview();
        }
        if let Some(token) = self.removal.take() {
            let _ = session.cancel_terrain_triangle_removal(token);
        }
    }

    /// The arrows of the panel only disappear by themselves when an agent ends
    /// them. They come back when the user chooses points again.
    fn note_closed_handles(&self, tool: &TerrainTool, session: &Session) {
        let Some(token) = self.handles.get() else {
            return;
        };
        if session.draft_of(TERRAIN_HANDLES) != Some(token.into()) {
            self.handles.set(None);
            self.are_handles_closed.set(true);
            tool.set_message(ARROWS_REMOVED.into());
        }
    }

    /// An agent chose other points or triangles, or none.
    fn follow_highlight(&self, session: &Session) {
        let now = session.terrain_highlight_token();
        if self.followed_highlight.replace(now) != now {
            self.own_highlight.set(None);
            self.points.borrow_mut().clear();
            self.triangles.borrow_mut().clear();
        }
    }

    fn component(&self, mode: TerrainMode) -> &RefCell<Points> {
        match mode {
            TerrainMode::Triangles => &self.triangles,
            _ => &self.points,
        }
    }

    fn highlight(
        &self,
        session: &mut Session,
        mode: TerrainMode,
        targets: &Points,
    ) -> Result<(), String> {
        if targets.is_empty() {
            self.own_highlight.set(None);
            self.followed_highlight.set(None);
            return session.clear_terrain_triangle_highlight(None);
        }
        let token = match mode {
            TerrainMode::Triangles => session.highlight_terrain_triangles(Actor::User, targets)?,
            _ => session.highlight_terrain_vertices(Actor::User, targets)?,
        };
        self.own_highlight.set(Some(token));
        self.followed_highlight.set(Some(token));
        Ok(())
    }
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn number(value: SharedString, name: &str) -> Result<f64, String> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("Enter the {name} as a number."))
}

fn vector(values: [SharedString; 3], name: &str) -> Result<DVec3, String> {
    let [x, y, z] = values;
    Ok(DVec3::new(
        number(x, name)?,
        number(y, name)?,
        number(z, name)?,
    ))
}

fn center(tool: &TerrainTool) -> Result<DVec3, String> {
    vector(
        [
            tool.get_center_x(),
            tool.get_center_y(),
            tool.get_center_z(),
        ],
        "center",
    )
}

fn brush_operation(tool: &TerrainTool, center: DVec3) -> Result<Operation, String> {
    let brush = Brush {
        center,
        radius: number(tool.get_radius(), "radius")?,
        axis: if tool.get_along_face() && tool.get_brush() != TerrainBrush::Paint {
            Axis::FaceNormal
        } else {
            Axis::WorldZ
        },
    };
    let strength = || Ok::<_, String>(number(tool.get_strength(), "strength")? / 100.0);
    let sculpt = |operation| Operation::Sculpt { brush, operation };
    Ok(match tool.get_brush() {
        TerrainBrush::Raise => {
            let height = number(tool.get_height(), "height")?;
            sculpt(Sculpt::Raise(if tool.get_lower() {
                -height
            } else {
                height
            }))
        }
        TerrainBrush::Flatten => sculpt(Sculpt::Flatten(strength()?)),
        TerrainBrush::Smooth => sculpt(Sculpt::Smooth(strength()?)),
        TerrainBrush::Noise => sculpt(Sculpt::Noise {
            amplitude: number(tool.get_noise(), "bump height")?,
            seed: tool
                .get_seed()
                .trim()
                .parse()
                .map_err(|_| "Enter the seed as a whole number.")?,
        }),
        TerrainBrush::Paint => Operation::Blend {
            brush,
            operation: Blend::Paint {
                value: number(tool.get_blend(), "blend")?,
                strength: strength()?,
            },
        },
    })
}

fn blend_operation(operation: Blend) -> Operation {
    Operation::Blend {
        brush: Brush {
            center: DVec3::ZERO,
            radius: 128.0,
            axis: Axis::WorldZ,
        },
        operation,
    }
}

fn collision_choice(index: i32) -> Option<bool> {
    match index {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

fn mask(tool: &TerrainTool, state: &State) -> Option<u64> {
    state.mask.get().filter(|_| tool.get_only_points())
}

fn preview_edit(
    session: &mut Session,
    faces: &[FaceId],
    operation: Operation,
    mask: Option<u64>,
) -> Result<Shown, String> {
    match mask {
        Some(mask) => session.preview_terrain_masked_edit(Actor::User, faces, operation, mask),
        None => session.preview_terrain_edit(Actor::User, faces, operation),
    }
    .map(|_| Shown::Faces)
}

fn preview_change(
    tool: &TerrainTool,
    session: &mut Session,
    state: &State,
    faces: &[FaceId],
) -> Result<Shown, String> {
    let (operation, mask) = match tool.get_change() {
        TerrainChange::Round => {
            return session
                .preview_terrain_subdivision(Actor::User, faces)
                .map(|_| Shown::Faces);
        }
        TerrainChange::Sew => {
            return session
                .preview_terrain_sew(Actor::User, faces, tool.get_sew_blend())
                .map(|_| Shown::Faces);
        }
        TerrainChange::Fill => (
            blend_operation(Blend::Fill(number(tool.get_blend(), "blend")?)),
            mask(tool, state),
        ),
        TerrainChange::Invert => (blend_operation(Blend::Invert), mask(tool, state)),
        TerrainChange::Resolution => (
            Operation::Resolution(tool.get_resolution().clamp(0, 2) as u32 + 2),
            None,
        ),
        TerrainChange::Borders => (
            Operation::Smoothing(match tool.get_borders() {
                0 => None,
                1 => Some(0.0),
                _ => Some(number(tool.get_border_angle(), "angle")?),
            }),
            None,
        ),
        TerrainChange::Collision => (
            Operation::Collision(Settings {
                physics: collision_choice(tool.get_physics()),
                player: collision_choice(tool.get_players()),
                ray: collision_choice(tool.get_shots()),
            }),
            None,
        ),
    };
    preview_edit(session, faces, operation, mask)
}

fn preview_points(
    tool: &TerrainTool,
    session: &mut Session,
    state: &State,
    faces: &[FaceId],
) -> Result<Shown, String> {
    let source = session.terrain_vertex_source();
    if tool.get_height_file().is_empty() {
        state.heights.take();
    }
    if let Some(heights) = state.heights.borrow().as_ref() {
        return session
            .preview_terrain_vertex_set(Actor::User, heights, source)
            .map(|_| Shown::Faces);
    }
    if !tool.get_exact_height().trim().is_empty() {
        let height = number(tool.get_exact_height(), "height")?;
        let targets = state
            .points
            .borrow()
            .iter()
            .map(|(face, vertices)| VertexSetFace {
                face: *face,
                vertices: vertices
                    .iter()
                    .map(|vertex| VertexSet {
                        vertex: *vertex,
                        value: VertexValue::WorldZ(height),
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        return session
            .preview_terrain_vertex_set(Actor::User, &targets, source)
            .map(|_| Shown::Faces);
    }
    let offset = vector(
        [tool.get_move_x(), tool.get_move_y(), tool.get_move_z()],
        "distance",
    )?;
    let mask = state.mask.get().ok_or("Click a point first.")?;
    session
        .preview_terrain_vertex_move(Actor::User, faces, offset, mask)
        .map(|_| Shown::Faces)
}

fn access_choice(index: i32) -> Option<Choice> {
    match index {
        1 => Some(Choice::Automatic),
        2 => Some(Choice::Enabled),
        3 => Some(Choice::Disabled),
        _ => None,
    }
}

fn changes_triangles(tool: &TerrainTool) -> bool {
    tool.get_triangles() > 0
        && (tool.get_removing() || tool.get_walking() > 0 || tool.get_building() > 0)
}

fn preview_triangles(
    tool: &TerrainTool,
    session: &mut Session,
    state: &State,
    faces: &[FaceId],
) -> Result<Shown, String> {
    if !changes_triangles(tool) {
        return Ok(Shown::Nothing);
    }
    let mut targets = state.triangles.borrow().clone();
    if !tool.get_removing() {
        return session
            .preview_terrain_triangle_tags(
                Actor::User,
                &targets,
                TriangleAccess {
                    walkable: access_choice(tool.get_walking()),
                    buildable: access_choice(tool.get_building()),
                },
            )
            .map(|_| Shown::Faces);
    }
    let partition_neighbors = tool.get_split_neighbors();
    if partition_neighbors {
        for face in faces {
            if !targets.iter().any(|(chosen, _)| chosen == face) {
                targets.push((*face, Vec::new()));
            }
        }
    }
    let source = session.terrain_vertex_source();
    session
        .preview_terrain_triangle_removal(Request {
            targets: &targets,
            source,
            blend_mode: match tool.get_cut_blend() {
                0 => TerrainBlendMode::Exact,
                1 => TerrainBlendMode::NativeFloat,
                _ => TerrainBlendMode::NearestByte,
            },
            partition_neighbors,
        })
        .map(|()| Shown::Removal)
}

fn follow_other_map(tool: &TerrainTool, session: &mut Session, state: &State) -> bool {
    let generation = state
        .target
        .borrow()
        .as_ref()
        .map(|target| target.generation);
    let Some(Err(error)) = generation.map(|generation| check_same_map(session, generation)) else {
        return false;
    };
    load(tool, session, state);
    tool.set_message(error.into());
    true
}

fn preview(tool: &TerrainTool, session: &mut Session, state: &State) {
    let faces = state.faces();
    if faces.is_empty() {
        return;
    }
    if follow_other_map(tool, session, state) {
        return;
    }
    if !is_current(session, state) {
        if !follow_unrelated_edit(tool, session, state) {
            load(tool, session, state);
            return;
        }
        tool.set_preview_due(false);
    }
    state.release(session);
    state.are_handles_closed.set(false);
    let result = match tool.get_mode() {
        TerrainMode::Brush => center(tool)
            .and_then(|center| brush_operation(tool, center))
            .and_then(|operation| preview_edit(session, &faces, operation, mask(tool, state))),
        TerrainMode::Points => preview_points(tool, session, state, &faces),
        TerrainMode::Triangles => preview_triangles(tool, session, state, &faces),
        TerrainMode::Surface => preview_change(tool, session, state, &faces),
    };
    tool.set_summary("".into());
    match result {
        Ok(shown) => {
            match shown {
                Shown::Nothing => {}
                Shown::Faces => state.preview.set(session.face_preview_token()),
                Shown::Removal => state.removal.set(session.terrain_removal_preview_token()),
            }
            tool.set_message("".into());
        }
        Err(error) => tool.set_message(error.into()),
    }
    show_ready(tool, session, state);
}

fn repeatable(change: TerrainChange) -> bool {
    matches!(
        change,
        TerrainChange::Fill | TerrainChange::Invert | TerrainChange::Round | TerrainChange::Sew
    )
}

fn show_ready(tool: &TerrainTool, session: &Session, state: &State) {
    let previewed = state.stroke.get().is_none()
        && (state.preview.get().is_some() && state.preview.get() == session.face_preview_token()
            || state.removal.get().is_some()
                && state.removal.get() == session.terrain_removal_preview_token());
    let repeats = tool.get_mode() == TerrainMode::Surface
        && tool.get_surfaces() > 0
        && tool.get_message().is_empty()
        && repeatable(tool.get_change());
    tool.set_ready(previewed || repeats);
}

fn keep_preview(
    tool: &TerrainTool,
    session: &mut Session,
    state: &State,
    token: u64,
) -> Result<(), String> {
    session.check_face_preview_token(Some(token))?;
    let changed = session.commit_face_preview(Actor::User)?;
    state.preview.set(None);
    tool.set_message("".into());
    tool.set_summary(
        if changed == 0 {
            "Nothing changed".to_owned()
        } else {
            format!("Changed {}", count(changed, "surface", "surfaces"))
        }
        .into(),
    );
    Ok(())
}

fn remove_triangles(tool: &TerrainTool, session: &mut Session, state: &State, token: u64) {
    match session.commit_terrain_triangle_removal(Actor::User, token) {
        Ok(_) => {
            state.removal.set(None);
            state.triangles.borrow_mut().clear();
            tool.set_message("".into());
            tool.set_summary(
                format!(
                    "Removed {}",
                    count(tool.get_triangles() as usize, "triangle", "triangles")
                )
                .into(),
            );
        }
        Err(error) => tool.set_message(error.into()),
    }
}

fn commit(tool: &TerrainTool, session: &mut Session, state: &State) {
    let previewed = state.preview.get().is_some() || state.removal.get().is_some();
    if tool.get_preview_due() || !previewed {
        tool.set_preview_due(false);
        preview(tool, session, state);
    }
    if let Some(token) = state.removal.get() {
        remove_triangles(tool, session, state, token);
    }
    if let Some(token) = state.preview.get()
        && let Err(error) = keep_preview(tool, session, state, token)
    {
        tool.set_message(error.into());
    }
    tool.set_walking(0);
    tool.set_building(0);
    refresh(tool, session, state);
}

fn common(grids: &[TerrainGrid], field: fn(&TerrainGrid) -> bool) -> &'static str {
    let first = field(&grids[0]);
    match (grids.iter().all(|grid| field(grid) == first), first) {
        (false, _) => "mixed",
        (true, true) => "on",
        (true, false) => "off",
    }
}

fn show_surfaces(tool: &TerrainTool, session: &Session, grids: &[TerrainGrid]) {
    let size = grids[0].mesh.size;
    let same_size = grids.iter().all(|grid| grid.mesh.size == size);
    tool.set_grid(
        if same_size {
            format!("{size} × {size} grid")
        } else {
            "mixed grids".into()
        }
        .into(),
    );
    tool.set_resolution(if same_size {
        grids[0].power as i32 - 2
    } else {
        -1
    });
    tool.set_physics_now(common(grids, |grid| grid.collision.physics).into());
    tool.set_players_now(common(grids, |grid| grid.collision.player).into());
    tool.set_shots_now(common(grids, |grid| grid.collision.ray).into());
    tool.set_physics(0);
    tool.set_players(0);
    tool.set_shots(0);
    let angle = grids[0].smoothing_angle;
    let invalid = grids.iter().any(|grid| grid.smoothing_error.is_some());
    let same_angle = grids.iter().all(|grid| grid.smoothing_angle == angle);
    tool.set_borders_now(
        if invalid {
            "The current setting is not valid. Choose one to repair it."
        } else if same_angle {
            ""
        } else {
            "The selected surfaces have different settings."
        }
        .into(),
    );
    tool.set_borders(match angle.filter(|_| same_angle && !invalid) {
        None => 0,
        Some(0.0) => 1,
        Some(angle) => {
            tool.set_border_angle(format!("{angle}").into());
            2
        }
    });
    let vmf = session.document().vmf();
    tool.set_blends(grids.iter().any(|grid| {
        vmf.solids()
            .find(|solid| solid.id == grid.face.solid)
            .and_then(|solid| solid.sides.iter().find(|side| side.id == grid.face.side))
            .is_some_and(|side| session.material_blends(&side.material))
    }));
}

fn place_brush(tool: &TerrainTool, grids: &[TerrainGrid]) {
    let positions = || grids.iter().flat_map(|grid| &grid.mesh.positions);
    let total = positions().count().max(1) as f64;
    let center = (positions().sum::<DVec3>() / total).round();
    tool.set_center_x(format!("{}", center.x).into());
    tool.set_center_y(format!("{}", center.y).into());
    tool.set_center_z(format!("{}", center.z).into());
    let shortest = grids
        .iter()
        .map(|grid| {
            let base = &grid.mesh.base_positions;
            let last = grid.mesh.size - 1;
            base[0]
                .distance(base[last])
                .min(base[0].distance(base[last * grid.mesh.size]))
        })
        .fold(f64::INFINITY, f64::min);
    let radius = (shortest / 32.0).round() * 8.0;
    tool.set_default_radius(format!("{}", radius.clamp(16.0, 256.0)).into());
    if !tool.get_radius_chosen() {
        tool.set_radius(tool.get_default_radius());
    }
}

fn component_count(points: &Points) -> i32 {
    points.iter().map(|(_, ids)| ids.len()).sum::<usize>() as i32
}

fn show_points(tool: &TerrainTool, session: &mut Session, state: &State, faces: &[FaceId]) {
    state
        .points
        .borrow_mut()
        .retain(|(face, _)| faces.contains(face));
    let own_triangles = session.highlighted_terrain_triangles().is_some()
        && state.own_highlight.get() == session.terrain_highlight_token();
    let mut mask = session.terrain_vertex_mask(faces, None).ok();
    let is_free = session.terrain_highlight_token() == state.own_highlight.get();
    let kept = match &mask {
        Some(mask) if own_triangles => mask
            .faces
            .iter()
            .map(|face| (face.face, face.vertices.clone()))
            .collect(),
        Some(_) => Points::new(),
        None if is_free => state.points.borrow().clone(),
        None => Points::new(),
    };
    if !kept.is_empty() {
        let _ = state.highlight(session, TerrainMode::Points, &kept);
        mask = session.terrain_vertex_mask(faces, None).ok();
    }
    state.mask.set(mask.as_ref().map(|mask| mask.token));
    let points = mask
        .map(|mask| {
            mask.faces
                .into_iter()
                .map(|face| (face.face, face.vertices))
                .collect::<Points>()
        })
        .unwrap_or_default();
    tool.set_points(component_count(&points));
    if points.is_empty() {
        tool.set_only_points(false);
    }
    state.points.replace(points);
}

fn shared_access(triangles: &[&Triangle], enabled: fn(&Triangle) -> bool) -> &'static str {
    let mut values = triangles.iter().map(|triangle| enabled(triangle));
    match values.next() {
        None => "",
        Some(first) if values.any(|value| value != first) => "mixed",
        Some(true) => "yes",
        Some(false) => "no",
    }
}

fn show_triangles(tool: &TerrainTool, session: &mut Session, state: &State, faces: &[FaceId]) {
    if let Some(highlighted) = session.highlighted_terrain_triangles() {
        state.triangles.replace(highlighted);
    }
    let mut chosen = state.triangles.take();
    chosen.retain(|(face, ids)| faces.contains(face) && !ids.is_empty());
    let shown = session.highlighted_terrain_triangles().is_some();
    if !shown && (!chosen.is_empty() || state.own_highlight.get().is_some()) {
        let _ = state.highlight(session, TerrainMode::Triangles, &chosen);
    }
    tool.set_triangles(component_count(&chosen));
    let reports = session.terrain_triangles(faces, false).unwrap_or_default();
    let selected = reports
        .iter()
        .flat_map(|report| {
            let ids = chosen
                .iter()
                .find(|(face, _)| *face == report.face)
                .map(|(_, ids)| ids.as_slice())
                .unwrap_or_default();
            ids.iter().filter_map(|id| report.triangles.get(*id))
        })
        .collect::<Vec<_>>();
    tool.set_walking_now(shared_access(&selected, |triangle| triangle.walkable).into());
    tool.set_building_now(shared_access(&selected, |triangle| triangle.buildable).into());
    state.triangles.replace(chosen);
    state.mask.set(None);
}

fn show_components(tool: &TerrainTool, session: &mut Session, state: &State) {
    let faces = state.faces();
    if faces.is_empty() {
        return;
    }
    state.follow_highlight(session);
    if tool.get_mode() == TerrainMode::Triangles {
        show_triangles(tool, session, state, &faces);
    } else {
        show_points(tool, session, state, &faces);
    }
    state.target.replace(Some(Target {
        faces,
        ..Target::current(session)
    }));
}

fn cancel_drag(tool: &TerrainTool) {
    if tool.invoke_cancel_drag() {
        tool.set_preview_due(
            tool.get_mode() == TerrainMode::Surface && repeatable(tool.get_change()),
        );
    }
}

fn load(tool: &TerrainTool, session: &mut Session, state: &State) {
    state.note_closed_handles(tool, session);
    state.release(session);
    tool.set_preview_due(false);
    let faces = Target::current(session).faces;
    if faces.is_empty() {
        cancel_drag(tool);
        tool.set_preview_due(false);
    }
    let other_map = state
        .target
        .borrow()
        .as_ref()
        .is_some_and(|target| target.generation != session.document_generation());
    let other_faces = other_map || state.faces() != faces;
    let grids = if faces.is_empty() {
        Vec::new()
    } else {
        match session.terrain_grids(&faces, false) {
            Ok(grids) => grids,
            Err(error) => {
                tool.set_message(error.into());
                Vec::new()
            }
        }
    };
    let sizes = grids.iter().map(|grid| grid.mesh.size).collect::<Vec<_>>();
    if other_map || !other_faces && *state.sizes.borrow() != sizes {
        state.points.borrow_mut().clear();
        state.triangles.borrow_mut().clear();
    }
    state.sizes.replace(sizes);
    state.sides.replace(stored_sides(session, &faces));
    state.heights.take();
    tool.set_height_file("".into());
    tool.set_exact_height("".into());
    tool.set_surfaces(grids.len() as i32);
    tool.set_move_x("0".into());
    tool.set_move_y("0".into());
    tool.set_move_z("0".into());
    if grids.is_empty() {
        state.mask.set(None);
        tool.set_points(0);
        tool.set_triangles(0);
    } else {
        show_surfaces(tool, session, &grids);
        state.target.replace(Some(Target {
            faces,
            ..Target::current(session)
        }));
        show_components(tool, session, state);
        if other_faces {
            state.are_handles_closed.set(false);
            tool.set_target_number(tool.get_target_number().wrapping_add(1));
            tool.set_message("".into());
            tool.set_summary("".into());
            place_brush(tool, &grids);
            tool.set_preview_due(
                tool.get_mode() == TerrainMode::Surface && repeatable(tool.get_change()),
            );
        }
    }
    if grids.is_empty() {
        state.target.replace(Some(Target::current(session)));
    }
    arm_handles(tool, session, state);
    show_ready(tool, session, state);
}

fn arm_handles(tool: &TerrainTool, session: &mut Session, state: &State) {
    let marked = match tool.get_mode() {
        TerrainMode::Points => state.faces(),
        _ => Vec::new(),
    };
    session.show_terrain_points(&marked);
    if let Some(token) = state.handles.get() {
        if tool.get_mode() == TerrainMode::Points && session.check_terrain_move_token(token).is_ok()
        {
            return;
        }
        state.handles.set(None);
        state.dragging.set(false);
        let _ = session.cancel_terrain_move_handles(token);
    }
    if tool.get_mode() == TerrainMode::Points
        && !state.are_handles_closed.get()
        && session.face_preview_token().is_none()
        && let Some(mask) = state.mask.get()
    {
        match session.enable_terrain_move_handles(Actor::User, &state.faces(), mask) {
            Ok(token) => state.handles.set(Some(token)),
            Err(_) if session.is_agent_at_risk(&[]) => {}
            Err(error) => {
                state.mask.set(None);
                tool.set_message(error.into());
            }
        }
    }
}

fn follow_unrelated_edit(tool: &TerrainTool, session: &mut Session, state: &State) -> bool {
    let now = Target::current(session);
    let unrelated = !now.faces.is_empty()
        && state.target.borrow().as_ref().is_some_and(|before| {
            before.revision != now.revision
                && Target {
                    revision: now.revision,
                    ..before.clone()
                } == now
        })
        && *state.sides.borrow() == stored_sides(session, &now.faces);
    if unrelated {
        let previewed = state.preview.get().is_some() || state.removal.get().is_some();
        state.release(session);
        show_components(tool, session, state);
        if previewed {
            tool.set_preview_due(true);
        }
    }
    unrelated
}

fn is_current(session: &Session, state: &State) -> bool {
    state.target.borrow().as_ref() == Some(&Target::current(session))
}

fn refresh(tool: &TerrainTool, session: &mut Session, state: &State) {
    state.note_closed_handles(tool, session);
    if !is_current(session, state) && !follow_unrelated_edit(tool, session, state) {
        load(tool, session, state);
        return;
    }
    arm_handles(tool, session, state);
    show_ready(tool, session, state);
}

fn choose_components(tool: &TerrainTool, session: &mut Session, state: &State, chosen: Points) {
    let mode = tool.get_mode();
    state.release(session);
    state.are_handles_closed.set(false);
    let result = state.highlight(session, mode, &chosen);
    state.component(mode).replace(chosen);
    match result {
        Ok(()) => tool.set_message("".into()),
        Err(error) => tool.set_message(error.into()),
    }
    load(tool, session, state);
    tool.set_preview_due(mode == TerrainMode::Triangles && changes_triangles(tool));
}

fn toggled(mut points: Points, face: FaceId, vertex: usize) -> Points {
    let Some((_, ids)) = points.iter_mut().find(|(chosen, _)| *chosen == face) else {
        points.push((face, vec![vertex]));
        return points;
    };
    match ids.iter().position(|id| *id == vertex) {
        Some(index) => {
            ids.remove(index);
        }
        None => ids.push(vertex),
    }
    points.retain(|(_, ids)| !ids.is_empty());
    points
}

fn face_axis(session: &Session, face: FaceId) -> DVec3 {
    session
        .terrain_grids(&[face], false)
        .ok()
        .and_then(|grids| {
            let mesh = &grids.first()?.mesh;
            let base = &mesh.base_positions;
            (base[1] - base[0])
                .cross(base[mesh.size] - base[0])
                .try_normalize()
        })
        .unwrap_or(DVec3::Z)
}

fn show_brush(tool: &TerrainTool, session: &mut Session, state: &State, ray: &Ray) {
    let faces = state.faces();
    let brush = (tool.get_mode() == TerrainMode::Brush && !faces.is_empty())
        .then(|| {
            let radius = number(tool.get_radius(), "radius").ok()?;
            let hit = session.pick_terrain_triangle(ray, &faces).ok()??;
            let axis = if tool.get_along_face() && tool.get_brush() != TerrainBrush::Paint {
                face_axis(session, hit.triangle.face)
            } else {
                DVec3::Z
            };
            Some(BrushGuide {
                center: hit.point.as_vec3(),
                axis: axis.as_vec3(),
                radius: radius as f32,
            })
        })
        .flatten();
    session.show_terrain_brush(brush);
}

fn extend_stroke(session: &mut Session, state: &State, ray: &Ray) -> Result<(), String> {
    let Some(token) = state.stroke.get() else {
        return Ok(());
    };
    match session.pick_terrain_triangle(ray, &state.faces())? {
        Some(hit) => session
            .update_terrain_stroke(Actor::User, token, &[hit.point])
            .map(|_| ()),
        None => session.interrupt_terrain_stroke(token),
    }
}

fn press_brush(
    tool: &TerrainTool,
    session: &mut Session,
    state: &State,
    ray: &Ray,
    is_settled: bool,
) -> Result<bool, String> {
    let faces = state.faces();
    let Some(hit) = session.pick_terrain_triangle(ray, &faces)? else {
        return Ok(false);
    };
    if state.preview.get().is_some() && is_settled {
        commit(tool, session, state);
    }
    state.release(session);
    let operation = brush_operation(tool, hit.point)?;
    let token = session.begin_terrain_stroke(Actor::User, &faces, operation, mask(tool, state))?;
    state.stroke.set(Some(token));
    state.dragging.set(true);
    extend_stroke(session, state, ray)?;
    Ok(true)
}

fn component_at(
    session: &mut Session,
    state: &State,
    mode: TerrainMode,
    ray: &Ray,
) -> Result<Option<(FaceId, usize)>, String> {
    let faces = state.faces();
    Ok(match mode {
        TerrainMode::Triangles => session
            .pick_terrain_triangle(ray, &faces)?
            .map(|hit| (hit.triangle.face, hit.triangle.triangle)),
        _ => session
            .pick_terrain_vertex(ray, &faces)?
            .map(|hit| (hit.vertex.face, hit.vertex.vertex)),
    })
}

fn press_component(
    tool: &TerrainTool,
    session: &mut Session,
    state: &State,
    ray: &Ray,
    pointer: Pointer,
    (add, is_settled): (bool, bool),
) -> Result<bool, String> {
    let mode = tool.get_mode();
    if !add
        && let Some(token) = state.handles.get()
        && let Some(handle) = session.pick_terrain_move_handle(pointer)
    {
        session.begin_terrain_move_drag(token, handle, Some(pointer))?;
        state.dragging.set(true);
        return Ok(true);
    }
    let is_kept = is_settled && !(add && mode == TerrainMode::Triangles);
    if state.preview.get().is_some() && is_kept {
        commit(tool, session, state);
    }
    state.release(session);
    let Some((face, id)) = component_at(session, state, mode, ray)? else {
        refresh(tool, session, state);
        return Ok(false);
    };
    let chosen = if add {
        toggled(state.component(mode).borrow().clone(), face, id)
    } else {
        vec![(face, vec![id])]
    };
    choose_components(tool, session, state, chosen);
    state.pressed_at.set(Some(pointer.position));
    Ok(true)
}

fn paint_component(
    tool: &TerrainTool,
    session: &mut Session,
    state: &State,
    ray: &Ray,
    pointer: Pointer,
) -> Result<(), String> {
    let Some(start) = state.pressed_at.get() else {
        return Ok(());
    };
    if start.distance(pointer.position) < PAINT_START_PIXELS {
        return Ok(());
    }
    state.pressed_at.set(Some(DVec2::INFINITY));
    let mode = tool.get_mode();
    if tool.get_removing() {
        state.release(session);
    }
    let Some((face, id)) = component_at(session, state, mode, ray)? else {
        return Ok(());
    };
    let chosen = state.component(mode).borrow().clone();
    let known = chosen
        .iter()
        .any(|(known, ids)| *known == face && ids.contains(&id));
    if !known {
        choose_components(tool, session, state, toggled(chosen, face, id));
    }
    Ok(())
}

fn read_heights(path: &std::path::Path) -> Result<Vec<VertexSetFace>, String> {
    let size = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .len();
    if size > MAX_HEIGHT_CSV_BYTES as u64 {
        return Err(format!(
            "The height file is larger than {} KiB.",
            MAX_HEIGHT_CSV_BYTES / 1024
        ));
    }
    parse_height_csv(&std::fs::read_to_string(path).map_err(|error| error.to_string())?)
}

fn use_heights(
    tool: &TerrainTool,
    session: &mut Session,
    state: &State,
    path: &std::path::Path,
) -> Result<(), String> {
    let heights = read_heights(path)?;
    let faces = heights.iter().map(|height| height.face).collect::<Vec<_>>();
    session.terrain_grids(&faces, false)?;
    session.select_faces(&faces, crate::session::SelectMode::Replace)?;
    load(tool, session, state);
    tool.set_height_file(
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref()
            .into(),
    );
    state.heights.replace(Some(heights));
    tool.set_message("".into());
    tool.set_preview_due(true);
    Ok(())
}

fn drag(session: &mut Session, state: &State, ray: &Ray, pointer: Pointer) -> Result<(), String> {
    match state.handles.get() {
        Some(token) => session
            .update_terrain_move_drag(Actor::User, token, Some(pointer), None)
            .map(|_| ()),
        None => extend_stroke(session, state, ray),
    }
}

fn drop_drag(tool: &TerrainTool, session: &mut Session, state: &State) -> Result<(), String> {
    let token = if let Some(token) = state.handles.get() {
        if session.terrain_move_offset(token)? == DVec3::ZERO {
            return Ok(());
        }
        session.finish_terrain_move_drag(token)?
    } else if let Some(token) = state.stroke.get() {
        session.finish_terrain_stroke(Actor::User, token)?
    } else {
        return Ok(());
    };
    state.handles.set(None);
    state.stroke.set(None);
    keep_preview(tool, session, state, token)
}

/// The panel works on the terrain among the selected faces, or among the faces of
/// the selected brushes.
fn begin_selection(session: &mut Session, state: &State) {
    let selected = session
        .selected_faces()
        .into_iter()
        .collect::<BTreeSet<_>>();
    let terrain = Target::current(session).faces.len();
    let is_ready = session.face_mode() && (terrain == 0 || terrain == selected.len());
    if is_ready {
        state.start.forget();
        return;
    }
    if !state.start.may_begin(session) {
        return;
    }
    session.select_faces_of_selection();
    let selected = session
        .selected_faces()
        .into_iter()
        .collect::<BTreeSet<_>>();
    let terrain = Target::current(session).faces;
    if !terrain.is_empty() && terrain.len() < selected.len() {
        let _ = session.select_faces(&terrain, crate::session::SelectMode::Replace);
    }
}

fn show_waiting(tool: &TerrainTool, state: &State) {
    let waits = state.start.is_waiting();
    if waits || tool.get_message() == WAITS_TO_START {
        tool.set_message(if waits { WAITS_TO_START } else { "" }.into());
    }
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let state = Rc::new(State::default());
        let tool = app.global::<TerrainTool>();
        tool.on_chosen({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<TerrainTool>();
                    state.release(session);
                    state.are_handles_closed.set(false);
                    session.show_terrain_brush(None);
                    tool.set_message("".into());
                    tool.set_summary("".into());
                    show_components(&tool, session, &state);
                    refresh(&tool, session, &state);
                    tool.set_preview_due(match tool.get_mode() {
                        TerrainMode::Surface => repeatable(tool.get_change()),
                        TerrainMode::Triangles => changes_triangles(&tool),
                        _ => false,
                    });
                });
            }
        });
        tool.on_select_all({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<TerrainTool>();
                    let components = |size: usize| match tool.get_mode() {
                        TerrainMode::Triangles => 2 * (size - 1) * (size - 1),
                        _ => size * size,
                    };
                    let chosen = state
                        .faces()
                        .into_iter()
                        .zip(state.sizes.borrow().iter())
                        .map(|(face, size)| (face, (0..components(*size)).collect()))
                        .collect();
                    choose_components(&tool, session, &state, chosen);
                });
            }
        });
        tool.on_clear_selected({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    choose_components(&app.global::<TerrainTool>(), session, &state, Points::new());
                });
            }
        });
        tool.on_frame_selected({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<TerrainTool>();
                    let aspect = app.get_viewport_width() / app.get_viewport_height().max(1.0);
                    let chosen = state.component(tool.get_mode()).borrow().clone();
                    let result = match tool.get_mode() {
                        TerrainMode::Triangles => {
                            session.frame_terrain_triangles(Actor::User, &chosen, aspect)
                        }
                        _ => session.frame_terrain_vertices(Actor::User, &chosen, aspect),
                    };
                    if let Err(error) = result {
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_browse_heights({
            let (link, state) = (link.clone(), state.clone());
            move || {
                let (link, state) = (link.clone(), state.clone());
                let context = |session: &Session| {
                    let takeovers = session.outside_changes().takeovers;
                    let highlight = session.terrain_highlight_token();
                    (session.edit_target(), highlight, takeovers)
                };
                let before = link.with(|_, session| context(session));
                Picker {
                    title: "Choose a height file",
                    target: path_picker::Target::File,
                    filter: Some(("CSV", "csv")),
                }
                .open("", move |path| {
                    link.with(|app, session| {
                        let tool = app.global::<TerrainTool>();
                        let is_open = app.get_docked_tool() == DockedTool::Terrain
                            && tool.get_mode() == TerrainMode::Points;
                        if !is_open {
                            return;
                        }
                        let used = if before.as_ref() == Some(&context(session)) {
                            use_heights(&tool, session, &state, &path)
                        } else {
                            Err(TERRAIN_CHANGED.into())
                        };
                        if let Err(error) = used {
                            tool.set_message(error.into());
                        }
                    });
                });
            }
        });
        tool.on_preview({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    preview(&app.global::<TerrainTool>(), session, &state);
                });
            }
        });
        tool.on_apply({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| commit(&app.global::<TerrainTool>(), session, &state));
            }
        });
        tool.on_cancel({
            let state = state.clone();
            move || {
                link.with(|app, session| {
                    state.release(session);
                    session.show_terrain_brush(None);
                    session.show_terrain_points(&[]);
                    state.followed_highlight.set(None);
                    if let Some(token) = state.own_highlight.take() {
                        let _ = session.clear_terrain_triangle_highlight(Some(token));
                    }
                    state.target.take();
                    state.points.borrow_mut().clear();
                    state.triangles.borrow_mut().clear();
                    app.global::<TerrainTool>().set_preview_due(false);
                    state.start.forget();
                    state.tint.restore(session);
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
        let tool = app.global::<TerrainTool>();
        tool.set_message("".into());
        tool.set_summary("".into());
        self.state.are_handles_closed.set(false);
        self.state.own_highlight.set(None);
        begin_selection(session, &self.state);
        self.state.tint.hide(session);
        self.state.target.take();
        load(&tool, session, &self.state);
        show_waiting(&tool, &self.state);
    }

    pub fn refresh(&self, session: &mut Session) {
        if let Some(app) = self.app.upgrade()
            && !self.state.dragging.get()
        {
            let tool = app.global::<TerrainTool>();
            if self.state.start.ends_waiting(session) {
                begin_selection(session, &self.state);
            }
            if self.state.target.borrow().as_ref() != Some(&Target::current(session)) {
                tool.set_summary("".into());
            }
            refresh(&tool, session, &self.state);
            show_waiting(&tool, &self.state);
        }
    }

    pub fn dragging(&self) -> bool {
        self.state.dragging.get()
    }

    /// A slider that disappeared while it was held cannot end its drag itself.
    pub fn end_lost_drag(&self) {
        if let Some(app) = self.app.upgrade() {
            cancel_drag(&app.global::<TerrainTool>());
        }
    }

    /// Only a preview with the settings of the panel is kept by a click.
    pub fn press(
        &self,
        session: &mut Session,
        ray: &Ray,
        pointer: Pointer,
        (add, is_settled): (bool, bool),
    ) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let tool = app.global::<TerrainTool>();
        if tool.get_surfaces() == 0 {
            return false;
        }
        if follow_other_map(&tool, session, &self.state) {
            self.state.pressed.set(true);
            return true;
        }
        let result = match tool.get_mode() {
            TerrainMode::Brush if !add => press_brush(&tool, session, &self.state, ray, is_settled),
            TerrainMode::Points | TerrainMode::Triangles => {
                press_component(&tool, session, &self.state, ray, pointer, (add, is_settled))
            }
            _ => Ok(false),
        };
        let consumed = result.unwrap_or_else(|error| {
            self.state.release(session);
            tool.set_message(error.into());
            true
        });
        self.state.pressed.set(consumed);
        consumed
    }

    pub fn moved(&self, session: &mut Session, ray: &Ray, pointer: Pointer) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let tool = app.global::<TerrainTool>();
        if !self.state.dragging.get() {
            show_brush(&tool, session, &self.state, ray);
            if self.state.pressed.get()
                && let Err(error) = paint_component(&tool, session, &self.state, ray, pointer)
            {
                tool.set_message(error.into());
            }
            return self.state.pressed.get();
        }
        match drag(session, &self.state, ray, pointer) {
            Ok(()) => tool.set_message("".into()),
            Err(error) => tool.set_message(error.into()),
        }
        true
    }

    pub fn release(&self, session: &mut Session) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let tool = app.global::<TerrainTool>();
        if self.state.dragging.replace(false) {
            self.state.note_closed_handles(&tool, session);
            if let Err(error) = drop_drag(&tool, session, &self.state) {
                self.state.release(session);
                tool.set_message(error.into());
            }
            self.state.release(session);
            refresh(&tool, session, &self.state);
        }
        self.state.pressed_at.set(None);
        self.state.pressed.replace(false)
    }

    pub fn abort(&self, session: &mut Session) {
        self.state.pressed.set(false);
        self.state.pressed_at.set(None);
        if self.state.dragging.get() {
            self.state.release(session);
        }
    }
}
