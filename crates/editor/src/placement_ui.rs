use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use map_core::{ObjectId, query::Ray, subobject::Component};
use serde_json::Value;
use slint::ComponentHandle;

use crate::{
    AppWindow, PlacementTool,
    docked_tool::{Link, PREVIEW_REMOVED, check_same_map},
    runtime::DocumentAccess,
    session::{
        Actor, Session,
        placement::{Method, Options, SourceCorner},
    },
};

const PICK_SURFACE: i32 = 2;
const PICK_CORNER: i32 = 3;

struct Context {
    ids: Vec<ObjectId>,
    generation: u64,
    revision: u64,
    corners: Vec<Component>,
}

impl Context {
    fn current(&self, session: &Session) -> bool {
        self.generation == session.document_generation()
            && self.revision == session.document().revision()
            && self.ids == session.selected_ids()
    }
}

#[derive(Default)]
struct State {
    context: RefCell<Option<Context>>,
    token: Cell<Option<u64>>,
    ray: Cell<Option<Ray>>,
    edited: Cell<bool>,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn source_label(session: &Session, source: &SourceCorner) -> slint::SharedString {
    let label = match source.owner {
        ObjectId::Entity(id) => session.rename_entity_label(id),
        ObjectId::Solid(id) => session
            .document()
            .solid(id)
            .and_then(|brush| brush.sides.first())
            .map_or_else(
                || "World brush".into(),
                |side| format!("{} brush", side.material),
            ),
    };
    format!(
        "{:.0} {:.0} {:.0} · {label}",
        source.position.x, source.position.y, source.position.z
    )
    .into()
}

fn source_corner(tool: &PlacementTool, state: &State) -> Option<Component> {
    let index = usize::try_from(tool.get_source_index() - 1).ok()?;
    state
        .context
        .borrow()
        .as_ref()
        .and_then(|context| context.corners.get(index).cloned())
}

fn options(tool: &PlacementTool, state: &State) -> Result<Options, String> {
    let offset = tool
        .get_offset()
        .trim()
        .parse::<f64>()
        .map_err(|_| "Enter the distance as a number.")?;
    Ok(Options {
        source_corner: if tool.get_method() == PICK_CORNER {
            Some(source_corner(tool, state).ok_or("Choose which corner to move first.")?)
        } else {
            None
        },
        align: tool.get_align(),
        offset,
        texture_lock: tool.get_texture_lock(),
    })
}

fn selected(session: &Session, state: &State) -> Result<Vec<ObjectId>, String> {
    match state.context.borrow().as_ref() {
        Some(context) => {
            check_same_map(session, context.generation)?;
            Ok(context.ids.clone())
        }
        None => Ok(Vec::new()),
    }
}

fn drop_draft(tool: &PlacementTool, session: &mut Session, state: &State) {
    if let Some(token) = state.token.take() {
        let _ = session.cancel_surface_placement(token);
    }
    state.ray.set(None);
    state.edited.set(false);
    tool.set_ready(false);
    tool.set_picking(false);
    tool.set_summary("".into());
    tool.set_message("".into());
}

fn adopt(tool: &PlacementTool, session: &Session, state: &State, report: &Value) {
    state.token.set(report["token"].as_u64());
    state.ray.set(session.surface_placement_ray());
    state.edited.set(false);
    present(tool, report);
}

/// Another action closed the placement. The chosen surface stays.
fn lose_draft(tool: &PlacementTool, state: &State) {
    state.token.set(None);
    state.edited.set(false);
    tool.set_ready(false);
    tool.set_picking(false);
    tool.set_summary("".into());
    tool.set_message(PREVIEW_REMOVED.into());
}

fn present(tool: &PlacementTool, report: &Value) {
    let plan = &report["plan"];
    tool.set_ready(report["valid"] == true && !plan.is_null());
    tool.set_picking(report["picking"] == true);
    tool.set_message(report["error"].as_str().unwrap_or_default().into());
    let distance = |axis: usize| {
        (plan["translation"][axis].as_f64().unwrap_or_default() * 100.0).round() / 100.0 + 0.0
    };
    tool.set_summary(if plan.is_null() {
        "".into()
    } else {
        format!(
            "Moves by X {} · Y {} · Z {}",
            distance(0),
            distance(1),
            distance(2)
        )
        .into()
    });
}

fn is_current(session: &Session, state: &State) -> bool {
    let context = state.context.borrow();
    context
        .as_ref()
        .is_some_and(|context| context.current(session))
}

fn preview(tool: &PlacementTool, session: &mut Session, state: &State) -> Result<(), String> {
    selected(session, state)?;
    if !is_current(session, state) {
        tool.set_preview_due(false);
        follow_selection(tool, session, state);
        if !tool.get_preview_due() {
            return Ok(());
        }
        tool.set_preview_due(false);
    }
    let ids = selected(session, state)?;
    let method = match tool.get_method() {
        0 => Method::Floor,
        1 => Method::Ceiling,
        PICK_SURFACE => Method::Ray,
        _ => Method::BrushCorner,
    };
    let ray = state.ray.get();
    if ids.is_empty() || (tool.get_method() >= PICK_SURFACE && ray.is_none()) {
        return Ok(());
    }
    let options = options(tool, state)?;
    let report = session.preview_surface_placement(
        Actor::User,
        &ids,
        method,
        ray.filter(|_| tool.get_method() >= PICK_SURFACE),
        options,
    )?;
    adopt(tool, session, state, &report);
    Ok(())
}

fn pick(tool: &PlacementTool, session: &mut Session, state: &State) {
    drop_draft(tool, session, state);
    let result = selected(session, state).and_then(|ids| {
        let options = options(tool, state)?;
        session.begin_surface_placement_pick(&ids, options)
    });
    match result {
        Ok(report) => adopt(tool, session, state, &report),
        Err(error) => tool.set_message(error.into()),
    }
}

fn choose_method(tool: &PlacementTool, session: &mut Session, state: &State) {
    drop_draft(tool, session, state);
    if tool.get_method() == PICK_CORNER {
        tool.set_align(false);
        tool.set_offset("0".into());
    }
    if selected(session, state).is_ok_and(|ids| ids.is_empty()) {
        return;
    }
    if tool.get_method() < PICK_SURFACE {
        tool.set_preview_due(true);
    } else if tool.get_method() == PICK_SURFACE || tool.get_source_index() > 0 {
        pick(tool, session, state);
    }
}

fn edited(tool: &PlacementTool, session: &mut Session, state: &State) {
    let was_removed = tool.get_message() == PREVIEW_REMOVED;
    state.edited.set(true);
    tool.set_ready(false);
    tool.set_message("".into());
    if tool.get_method() < PICK_SURFACE || state.ray.get().is_some() {
        tool.set_preview_due(true);
    } else if was_removed {
        pick(tool, session, state);
    }
}

fn corner_choices(
    session: &mut Session,
    ids: &[ObjectId],
    report: Option<&Value>,
) -> (Vec<SourceCorner>, Option<usize>, Option<String>) {
    let chosen = if let Some(report) = report {
        report["source_corner"]["solid"]
            .as_u64()
            .map(|solid| Component {
                solid: solid as u32,
                sides: report["source_corner"]["sides"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|side| side.as_u64().unwrap() as u32)
                    .collect(),
            })
    } else if session.component_selection().len() == 1 {
        session.component_selection().iter().next().cloned()
    } else {
        None
    };
    let choices = session.surface_placement_source_corners(ids);
    let error = choices.as_ref().err().cloned();
    let mut choices = choices.unwrap_or_default();
    if let Some(component) = &chosen
        && !choices.iter().any(|choice| &choice.component == component)
        && let Ok(shapes) = session.component_topology(&[component.solid])
        && let Some(shape) = shapes.first()
        && let Ok(indices) = shape.resolve(&component.sides)
        && indices.len() == 1
        && component.sides.len() >= 3
        && let Some(owner) = session.document().owner_of_solid(component.solid)
        && ids.contains(&owner)
    {
        choices.push(SourceCorner {
            component: component.clone(),
            owner,
            position: report
                .and_then(|report| {
                    serde_json::from_value::<[f64; 3]>(report["source_position"].clone()).ok()
                })
                .map_or(shape.vertices[indices[0]].position, glam::DVec3::from_array),
        });
    }
    let index =
        chosen.and_then(|corner| choices.iter().position(|choice| choice.component == corner));
    (choices, index, error)
}

fn load(tool: &PlacementTool, report: &Value) {
    tool.set_offset(report["offset"].as_f64().unwrap().to_string().into());
    tool.set_align(report["align"] == true);
    tool.set_texture_lock(report["texture_lock"] == true);
    tool.set_method(match report["method"].as_str() {
        Some("ceiling") => 1,
        Some("ray") => PICK_SURFACE,
        Some("brush_corner") => PICK_CORNER,
        _ => 0,
    });
}

fn follow_selection(tool: &PlacementTool, session: &mut Session, state: &State) {
    let ids = session.selected_ids();
    let report = session.surface_placement();
    let shared = report["valid"] == true
        && report["ids"]
            == serde_json::json!(
                ids.iter()
                    .copied()
                    .map(crate::identity::id_string)
                    .collect::<Vec<_>>()
            );
    if !shared {
        drop_draft(tool, session, state);
    }
    let (choices, index, error) = if ids.is_empty() {
        (Vec::new(), None, None)
    } else {
        corner_choices(session, &ids, shared.then_some(&report))
    };
    tool.set_source_error(
        error
            .unwrap_or_else(|| {
                if choices.is_empty() {
                    "Only flat brushes have corners to move.".into()
                } else {
                    String::new()
                }
            })
            .into(),
    );
    tool.set_source_choices(slint::ModelRc::new(slint::VecModel::from(
        std::iter::once("Choose a corner".into())
            .chain(choices.iter().map(|choice| source_label(session, choice)))
            .collect::<Vec<slint::SharedString>>(),
    )));
    tool.set_source_index(index.map_or(0, |index| index as i32 + 1));
    tool.set_has_selection(!ids.is_empty());
    let root_objects = session.require_root_objects(&ids);
    *state.context.borrow_mut() = Some(Context {
        ids: ids.clone(),
        generation: session.document_generation(),
        revision: session.document().revision(),
        corners: choices.into_iter().map(|choice| choice.component).collect(),
    });
    if shared {
        load(tool, &report);
        adopt(tool, session, state, &report);
    } else if let Err(error) = root_objects {
        tool.set_message(error.into());
    } else if !ids.is_empty() && tool.get_method() < PICK_SURFACE {
        tool.set_preview_due(true);
    }
}

fn bind(app: &AppWindow, access: &DocumentAccess, state: &Rc<State>) {
    let link = Link::new(app, access);
    let tool = app.global::<PlacementTool>();
    tool.on_invalidate({
        let (link, state) = (link.clone(), state.clone());
        move || {
            link.with(|app, session| {
                edited(&app.global::<PlacementTool>(), session, &state);
            });
        }
    });
    tool.on_choose_method({
        let (link, state) = (link.clone(), state.clone());
        move || {
            link.with(|app, session| {
                choose_method(&app.global::<PlacementTool>(), session, &state);
            });
        }
    });
    tool.on_choose_source({
        let (link, state) = (link.clone(), state.clone());
        move |index| {
            link.with(|app, session| {
                let tool = app.global::<PlacementTool>();
                if index > 0 {
                    pick(&tool, session, &state);
                } else {
                    drop_draft(&tool, session, &state);
                }
            });
        }
    });
    tool.on_pick({
        let (link, state) = (link.clone(), state.clone());
        move || {
            link.with(|app, session| pick(&app.global::<PlacementTool>(), session, &state));
        }
    });
    tool.on_preview({
        let (link, state) = (link.clone(), state.clone());
        move || {
            link.with(|app, session| {
                let tool = app.global::<PlacementTool>();
                if let Err(error) = preview(&tool, session, &state) {
                    tool.set_summary("".into());
                    tool.set_message(error.into());
                }
            });
        }
    });
    tool.on_frame({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let aspect = app.get_viewport_width() / app.get_viewport_height().max(1.0);
                if let Err(error) = session.frame_selection(Actor::User, aspect) {
                    app.global::<PlacementTool>().set_message(error.into());
                }
            });
        }
    });
    tool.on_apply({
        let (link, state) = (link.clone(), state.clone());
        move || {
            let applied = link.with(|app, session| {
                let Some(token) = state.token.get().filter(|_| !state.edited.get()) else {
                    return false;
                };
                match session.apply_surface_placement(Actor::User, token) {
                    Ok(_) => {
                        state.token.set(None);
                        true
                    }
                    Err(error) => {
                        app.global::<PlacementTool>().set_message(error.into());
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
                drop_draft(&app.global::<PlacementTool>(), session, &state);
            });
            link.finish();
        }
    });
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let state = Rc::new(State::default());
        bind(app, access, &state);
        Self {
            app: app.as_weak(),
            state,
        }
    }

    pub fn open(&self, session: &mut Session) {
        if let Some(app) = self.app.upgrade() {
            let tool = app.global::<PlacementTool>();
            tool.set_texture_lock(session.transform_tool().texture_lock);
            follow_selection(&tool, session, &self.state);
        }
    }

    pub fn refresh(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<PlacementTool>();
        let report = session.surface_placement();
        let token = report["token"].as_u64();
        let shown = self.state.token.get();
        let is_other = token != shown && report["valid"] == true;
        if !is_current(session, &self.state) || is_other {
            follow_selection(&tool, session, &self.state);
        } else if shown.is_some() && token != shown {
            lose_draft(&tool, &self.state);
        } else if token.is_some() && !self.state.edited.get() {
            self.state.ray.set(session.surface_placement_ray());
            present(&tool, &report);
        } else if tool.get_picking()
            && let Some(ray) = session.surface_placement_ray()
        {
            self.state.ray.set(Some(ray));
            tool.set_picking(false);
            tool.set_preview_due(true);
        }
    }

    pub fn pick_at_ray(&self, session: &mut Session, ray: Ray) -> Result<(), String> {
        let app = self.app.upgrade().ok_or("The editor window is closed")?;
        let tool = app.global::<PlacementTool>();
        if self.state.edited.get() {
            let ids = selected(session, &self.state)?;
            let options = options(&tool, &self.state)?;
            let report = session.begin_surface_placement_pick(&ids, options)?;
            adopt(&tool, session, &self.state, &report);
        }
        let token = self
            .state
            .token
            .get()
            .ok_or("Click Pick a surface first.")?;
        let report = session.pick_surface_placement(Actor::User, token, ray)?;
        adopt(&tool, session, &self.state, &report);
        Ok(())
    }

    pub fn cancel_pick(&self, session: &mut Session) {
        if let Some(app) = self.app.upgrade() {
            drop_draft(&app.global::<PlacementTool>(), session, &self.state);
        }
    }
}
