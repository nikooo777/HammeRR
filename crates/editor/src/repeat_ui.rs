use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
};

use glam::DVec3;
use map_core::{ObjectId, surface::FaceId};
use serde_json::{Value, json};
use slint::ComponentHandle;
use source_formats::vmf::{Entity, Solid};

use crate::{
    AppWindow, RepeatTool,
    count::count,
    docked_tool::{HiddenTint, Link, PREVIEW_REMOVED, check_same_map},
    runtime::DocumentAccess,
    session::{
        Actor, REPEAT, SCATTER, Session,
        clipboard::narrowed_links_note,
        repeat::{PivotSource, Policies, Request, ScatterRequest},
    },
    ui::due_preview::pause,
};

const LISTED_NAMES: usize = 12;

#[derive(Clone, Default, PartialEq)]
struct Selection {
    ids: Vec<ObjectId>,
    faces: Vec<FaceId>,
}

impl Selection {
    fn of(session: &Session) -> Self {
        Self {
            ids: session.selected_ids(),
            faces: session.selected_faces(),
        }
    }
}

/// Brushes and entities as they were when the user chose them.
#[derive(Default, PartialEq)]
struct Stored {
    brushes: Vec<Solid>,
    entities: Vec<Entity>,
}

impl Stored {
    fn of(session: &Session, ids: &[ObjectId], faces: &[FaceId]) -> Self {
        let mut brushes = faces.iter().map(|face| face.solid).collect::<BTreeSet<_>>();
        let mut chosen_entities = BTreeSet::new();
        for id in ids {
            match id {
                ObjectId::Solid(id) => brushes.insert(*id),
                ObjectId::Entity(id) => chosen_entities.insert(*id),
            };
        }
        let vmf = session.document().vmf();
        let brushes = vmf.solids().filter(|brush| brushes.contains(&brush.id));
        let entities = vmf.entities.iter();
        let entities = entities.filter(|entity| chosen_entities.contains(&entity.id));
        Self {
            brushes: brushes.cloned().collect(),
            entities: entities.cloned().collect(),
        }
    }
}

/// Objects and surfaces can be chosen one after the other. What is no longer
/// selected stays in use as long as nobody changes it.
#[derive(Default)]
struct Kept {
    objects: Stored,
    surfaces: Stored,
}

impl Kept {
    fn of(session: &Session, used: &Selection) -> Self {
        Self {
            objects: Stored::of(session, &used.ids, &[]),
            surfaces: Stored::of(session, &[], &used.faces),
        }
    }
}

struct Context {
    seen: Selection,
    used: Selection,
    kept: Kept,
    generation: u64,
    revision: u64,
    definitions: u64,
}

impl Context {
    fn new(tool: &RepeatTool, session: &Session, used: Selection) -> Self {
        let kept = if tool.get_scatter_mode() {
            Kept::of(session, &used)
        } else {
            Kept::default()
        };
        Self {
            seen: Selection::of(session),
            used,
            kept,
            generation: session.document_generation(),
            revision: session.document().revision(),
            definitions: session.definitions_serial(),
        }
    }

    fn current(&self, session: &Session) -> bool {
        self.generation == session.document_generation()
            && self.revision == session.document().revision()
            && self.definitions == session.definitions_serial()
            && self.seen == Selection::of(session)
    }
}

#[derive(Default)]
struct State {
    context: RefCell<Option<Context>>,
    token: Cell<Option<u64>>,
    tint: HiddenTint,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn number(value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| "Enter numbers only.".into())
}

fn vector(values: [slint::SharedString; 3]) -> Result<DVec3, String> {
    Ok(DVec3::new(
        number(&values[0])?,
        number(&values[1])?,
        number(&values[2])?,
    ))
}

fn policies(tool: &RepeatTool) -> Result<Policies, String> {
    let style = match tool.get_name_style() {
        0 => "source_suffix",
        1 => "indexed_prefix",
        2 => "same",
        _ => return Err("Choose a name format".into()),
    };
    let internal = match tool.get_internal_links() {
        0 => "remap",
        1 => "keep_original",
        _ => return Err("Choose an internal link policy".into()),
    };
    let external = match tool.get_external_links() {
        0 => "keep",
        1 => "reject",
        _ => return Err("Choose an external link policy".into()),
    };
    serde_json::from_value(json!({
        "naming":{"style":style,"prefix":tool.get_name_prefix().as_str(),"suffix":tool.get_name_suffix().as_str(),"start_index":tool.get_name_start()},
        "internal":internal,"external":external,
    }))
    .map_err(|error| format!("Invalid naming or reference settings: {error}"))
}

fn pivot_options(tool: &RepeatTool) -> Result<(Option<PivotSource>, Option<DVec3>), String> {
    let pivot_source = match tool.get_pivot_source() {
        0 => PivotSource::SelectionCenter,
        1 => PivotSource::CurrentTransformPivot,
        2 => PivotSource::CustomWorldPoint,
        3 => PivotSource::SelectionBottom,
        _ => return Err("Choose a pivot source".into()),
    };
    Ok((Some(pivot_source), custom_pivot(tool, pivot_source)?))
}

fn custom_pivot(tool: &RepeatTool, source: PivotSource) -> Result<Option<DVec3>, String> {
    if source != PivotSource::CustomWorldPoint {
        return Ok(None);
    }
    vector([tool.get_pivot_x(), tool.get_pivot_y(), tool.get_pivot_z()]).map(Some)
}

fn standing_point(tool: &RepeatTool) -> Result<(Option<PivotSource>, Option<DVec3>), String> {
    let source = match tool.get_stand_on() {
        0 => PivotSource::SelectionBottom,
        1 => return Ok((None, None)),
        2 => PivotSource::SelectionCenter,
        3 => PivotSource::CurrentTransformPivot,
        _ => PivotSource::CustomWorldPoint,
    };
    Ok((Some(source), custom_pivot(tool, source)?))
}

fn options(tool: &RepeatTool) -> Result<Request, String> {
    let local = match tool.get_space_index() {
        0 => false,
        1 => true,
        _ => return Err("Choose World or Object".into()),
    };
    let (pivot_source, pivot) = pivot_options(tool)?;
    Ok(Request {
        count: u32::try_from(tool.get_count()).map_err(|_| "Choose a positive copy count")?,
        translation: vector([tool.get_move_x(), tool.get_move_y(), tool.get_move_z()])?,
        rotation: vector([
            tool.get_rotate_x(),
            tool.get_rotate_y(),
            tool.get_rotate_z(),
        ])?,
        scale: vector([tool.get_scale_x(), tool.get_scale_y(), tool.get_scale_z()])?,
        pivot,
        texture_lock: tool.get_texture_lock(),
        pivot_source,
        local,
        policies: policies(tool)?,
    })
}

fn scatter_options(tool: &RepeatTool, generation: u64) -> Result<ScatterRequest, String> {
    let (pivot_source, pivot) = standing_point(tool)?;
    Ok(ScatterRequest {
        count: u32::try_from(tool.get_count()).map_err(|_| "Choose a positive copy count")?,
        seed: tool
            .get_seed()
            .parse()
            .map_err(|_| "Enter a whole-number seed from 0 to 18446744073709551615")?,
        align_normal: tool.get_align(),
        heading: [
            number(&tool.get_heading_min())?,
            number(&tool.get_heading_max())?,
        ],
        scale: [
            number(&tool.get_uniform_scale_min())?,
            number(&tool.get_uniform_scale_max())?,
        ],
        normal_offset: number(&tool.get_normal_offset())?,
        texture_lock: tool.get_texture_lock(),
        pivot_source,
        pivot,
        policies: policies(tool)?,
        source_generation: generation,
    })
}

fn load_policies(tool: &RepeatTool, policies: &Policies) {
    let policies = json!(policies);
    tool.set_name_style(match policies["naming"]["style"].as_str() {
        Some("indexed_prefix") => 1,
        Some("same") => 2,
        _ => 0,
    });
    tool.set_name_prefix(
        policies["naming"]["prefix"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    tool.set_name_suffix(
        policies["naming"]["suffix"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    tool.set_name_start(policies["naming"]["start_index"].as_u64().unwrap_or(1) as i32);
    tool.set_internal_links(i32::from(policies["internal"] == "keep_original"));
    tool.set_external_links(i32::from(policies["external"] == "reject"));
}

fn load_pivot(tool: &RepeatTool, source: Option<PivotSource>, pivot: Option<DVec3>) {
    tool.set_stand_on(match source {
        Some(PivotSource::SelectionBottom) => 0,
        None => 1,
        Some(PivotSource::SelectionCenter) => 2,
        Some(PivotSource::CurrentTransformPivot) => 3,
        Some(PivotSource::CustomWorldPoint) => 4,
    });
    tool.set_pivot_source(match source.unwrap_or_default() {
        PivotSource::SelectionCenter => 0,
        PivotSource::CurrentTransformPivot => 1,
        PivotSource::CustomWorldPoint => 2,
        PivotSource::SelectionBottom => 3,
    });
    let pivot = pivot.unwrap_or_default();
    tool.set_pivot_x(pivot.x.to_string().into());
    tool.set_pivot_y(pivot.y.to_string().into());
    tool.set_pivot_z(pivot.z.to_string().into());
}

fn report_pivot(
    request: &Value,
    automatic: bool,
) -> Result<(Option<PivotSource>, Option<DVec3>), String> {
    let source = match request["pivot_source"].as_str() {
        None if automatic && request["pivot_source"].is_null() => None,
        Some("selection_center") => Some(PivotSource::SelectionCenter),
        Some("selection_bottom") => Some(PivotSource::SelectionBottom),
        Some("current_transform_pivot") => Some(PivotSource::CurrentTransformPivot),
        Some("custom_world_point") => Some(PivotSource::CustomWorldPoint),
        _ => return Err("Could not read placement pivot source".into()),
    };
    let pivot = if source == Some(PivotSource::CustomWorldPoint) {
        Some(DVec3::from_array(
            serde_json::from_value(request["pivot"].clone())
                .map_err(|_| "Could not read placement custom pivot")?,
        ))
    } else {
        None
    };
    Ok((source, pivot))
}

fn load_settings(tool: &RepeatTool, request: Request) {
    tool.set_count(request.count as i32);
    tool.set_space_index(i32::from(request.local));
    tool.set_move_x(request.translation.x.to_string().into());
    tool.set_move_y(request.translation.y.to_string().into());
    tool.set_move_z(request.translation.z.to_string().into());
    tool.set_rotate_x(request.rotation.x.to_string().into());
    tool.set_rotate_y(request.rotation.y.to_string().into());
    tool.set_rotate_z(request.rotation.z.to_string().into());
    tool.set_scale_x(request.scale.x.to_string().into());
    tool.set_scale_y(request.scale.y.to_string().into());
    tool.set_scale_z(request.scale.z.to_string().into());
    load_pivot(tool, request.pivot_source, request.pivot);
    tool.set_texture_lock(request.texture_lock);
    load_policies(tool, &request.policies);
}

fn preview_settings(preview: &Value) -> Result<Request, String> {
    let request = &preview["request"];
    let vector = |key: &str| -> Result<DVec3, String> {
        serde_json::from_value::<[f64; 3]>(request[key].clone())
            .map(DVec3::from_array)
            .map_err(|_| format!("Could not read repeat {key}"))
    };
    let (pivot_source, pivot) = report_pivot(request, false)?;
    Ok(Request {
        count: request["count"]
            .as_u64()
            .and_then(|count| u32::try_from(count).ok())
            .ok_or("Could not read repeat count")?,
        translation: vector("translation")?,
        rotation: vector("rotation")?,
        scale: vector("scale")?,
        local: request["space"] == "local",
        texture_lock: request["texture_lock"] == true,
        pivot_source,
        pivot,
        policies: serde_json::from_value(request["policies"].clone())
            .map_err(|error| format!("Could not read placement policies: {error}"))?,
    })
}

fn scatter_settings(preview: &Value) -> Result<ScatterRequest, String> {
    let request = &preview["request"];
    let (pivot_source, pivot) = report_pivot(request, true)?;
    Ok(ScatterRequest {
        count: request["count"]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .ok_or("Could not read scatter count")?,
        seed: request["seed"]
            .as_u64()
            .ok_or("Could not read scatter seed")?,
        align_normal: request["align_normal"]
            .as_bool()
            .ok_or("Could not read scatter alignment")?,
        heading: serde_json::from_value(request["heading"].clone())
            .map_err(|_| "Could not read scatter heading range")?,
        scale: serde_json::from_value(request["scale"].clone())
            .map_err(|_| "Could not read scatter scale range")?,
        normal_offset: request["normal_offset"]
            .as_f64()
            .ok_or("Could not read scatter offset")?,
        texture_lock: request["texture_lock"]
            .as_bool()
            .ok_or("Could not read scatter texture policy")?,
        pivot_source,
        pivot,
        policies: serde_json::from_value(request["policies"].clone())
            .map_err(|error| format!("Could not read scatter policies: {error}"))?,
        source_generation: request["source_generation"]
            .as_u64()
            .ok_or("Could not read scatter source generation")?,
    })
}

fn load_scatter_settings(tool: &RepeatTool, request: &ScatterRequest) {
    tool.set_count(request.count as i32);
    tool.set_seed(request.seed.to_string().into());
    tool.set_align(request.align_normal);
    tool.set_heading_min(request.heading[0].to_string().into());
    tool.set_heading_max(request.heading[1].to_string().into());
    tool.set_uniform_scale_min(request.scale[0].to_string().into());
    tool.set_uniform_scale_max(request.scale[1].to_string().into());
    tool.set_normal_offset(request.normal_offset.to_string().into());
    tool.set_texture_lock(request.texture_lock);
    load_pivot(tool, request.pivot_source, request.pivot);
    load_policies(tool, &request.policies);
}

fn drop_draft(tool: &RepeatTool, session: &mut Session, state: &State) {
    session.set_repeat_refused(false);
    if let Some(token) = state.token.take() {
        let _ = session.cancel_repeat_array(token);
    }
    tool.set_ready(false);
    tool.set_summary("".into());
    tool.set_detail("".into());
    tool.set_instances_notice("".into());
    tool.set_message("".into());
}

fn name_changes(preview: &Value) -> Vec<String> {
    preview["copies"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|copy| copy["names"].as_array().into_iter().flatten())
        .map(|name| {
            format!(
                "{} → {}",
                name["before"].as_str().unwrap_or_default(),
                name["after"].as_str().unwrap_or_default()
            )
        })
        .collect()
}

fn present(tool: &RepeatTool, report: &Value) {
    let preview = &report["preview"];
    tool.set_ready(preview["valid"] == true);
    tool.set_message(preview["stale_error"].as_str().unwrap_or_default().into());
    let number = |key: &str| preview[key].as_u64().unwrap_or_default() as usize;
    let (copies, objects) = (number("count"), number("object_count"));
    let made = if copies == objects {
        count(copies, "new object", "new objects")
    } else {
        format!(
            "{} · {}",
            count(copies, "copy", "copies"),
            count(objects, "new object", "new objects")
        )
    };
    let narrowed = narrowed_links_note(number("narrowed_references"));
    tool.set_summary(
        [Some(made), narrowed]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
            .into(),
    );
    let names = name_changes(preview);
    let problem = preview["instances_error"].as_str();
    let notice = problem.map(Session::notice_of);
    tool.set_instances_notice(notice.unwrap_or_default().into());
    let hidden = names.len().saturating_sub(LISTED_NAMES);
    let mut lines = names.into_iter().take(LISTED_NAMES).collect::<Vec<_>>();
    if hidden > 0 {
        lines.push(format!("and {hidden} more"));
    }
    tool.set_detail(lines.join("\n").into());
}

fn preview(tool: &RepeatTool, session: &mut Session, state: &State) -> Result<(), String> {
    let is_current = match state.context.borrow().as_ref() {
        Some(context) => {
            check_same_map(session, context.generation)?;
            context.current(session)
        }
        None => return Ok(()),
    };
    if !is_current {
        use_selection(tool, session, state);
    }
    let context = state.context.borrow();
    let Some(context) = context.as_ref() else {
        return Ok(());
    };
    let used = &context.used;
    if used.ids.is_empty() || (tool.get_scatter_mode() && used.faces.is_empty()) {
        return Ok(());
    }
    let snapshot = session.repeat_stamp();
    let report = if tool.get_scatter_mode() {
        let request = scatter_options(tool, context.generation)?;
        session.preview_surface_scatter(&used.ids, &used.faces, request, &snapshot)?
    } else {
        session.preview_repeat_array_request(&used.ids, options(tool)?, &snapshot)?
    };
    state.token.set(report["preview"]["token"].as_u64());
    present(tool, &report);
    if session.show_repeat_preview() == Some(true) {
        tool.set_held(tool.get_held() + 1);
        tool.set_message(
            "An instance changed, so links or names may be different. Check the preview, then create the copies."
                .into(),
        );
    }
    Ok(())
}

fn preview_or_explain(tool: &RepeatTool, session: &mut Session, state: &State) {
    if let Err(error) = preview(tool, session, state) {
        drop_draft(tool, session, state);
        session.set_repeat_refused(true);
        tool.set_message(error.into());
    }
}

/// Another action closed the preview, or put another one in its place.
fn lose_preview(tool: &RepeatTool, state: &State) {
    if state.token.take().is_some() {
        tool.set_ready(false);
        tool.set_summary("".into());
        tool.set_detail("".into());
        tool.set_instances_notice("".into());
        tool.set_message(PREVIEW_REMOVED.into());
    }
}

fn edited(tool: &RepeatTool) {
    tool.set_ready(false);
    tool.set_message("".into());
    tool.set_preview_due(true);
}

fn describe(tool: &RepeatTool, used: &Selection) {
    tool.set_has_sources(!used.ids.is_empty());
    tool.set_has_faces(!used.faces.is_empty());
    tool.set_selection(if used.ids.is_empty() {
        "Nothing selected".into()
    } else {
        count(used.ids.len(), "object", "objects").into()
    });
    tool.set_target_faces(if used.faces.is_empty() {
        "No surfaces selected".into()
    } else {
        count(used.faces.len(), "surface", "surfaces").into()
    });
}

/// Returns whether there is enough for a preview.
fn use_selection(tool: &RepeatTool, session: &Session, state: &State) -> bool {
    let mut used = Selection::of(session);
    if tool.get_scatter_mode()
        && let Some(previous) = state.context.borrow().as_ref()
        && previous.generation == session.document_generation()
    {
        let Kept { objects, surfaces } = &previous.kept;
        if used.ids.is_empty() && Stored::of(session, &previous.used.ids, &[]) == *objects {
            used.ids.clone_from(&previous.used.ids);
        }
        if used.faces.is_empty() && Stored::of(session, &[], &previous.used.faces) == *surfaces {
            used.faces.clone_from(&previous.used.faces);
        }
    }
    describe(tool, &used);
    let is_enough = !used.ids.is_empty() && (!tool.get_scatter_mode() || !used.faces.is_empty());
    let context = Context::new(tool, session, used);
    *state.context.borrow_mut() = Some(context);
    is_enough
}

fn follow_selection(tool: &RepeatTool, session: &mut Session, state: &State) {
    drop_draft(tool, session, state);
    if use_selection(tool, session, state) {
        tool.set_preview_due(true);
    }
}

fn array_step(session: &Session) -> f64 {
    let grid = session.spatial().grid_size.max(1.0);
    let width = session
        .selection_bounds()
        .map_or(64.0, |(mins, maxs)| maxs.x - mins.x);
    ((width / grid).ceil() * grid).max(grid)
}

fn array_defaults(session: &Session) -> Request {
    Request {
        count: 3,
        translation: DVec3::X * array_step(session),
        rotation: DVec3::ZERO,
        scale: DVec3::ONE,
        local: false,
        texture_lock: session.transform_tool().texture_lock,
        pivot_source: Some(PivotSource::SelectionCenter),
        pivot: None,
        policies: Policies::default(),
    }
}

fn scatter_defaults(session: &Session) -> ScatterRequest {
    ScatterRequest {
        count: 16,
        seed: 1,
        align_normal: true,
        heading: [0.0, 360.0],
        scale: [1.0, 1.0],
        normal_offset: 0.0,
        texture_lock: session.transform_tool().texture_lock,
        pivot_source: Some(PivotSource::SelectionBottom),
        pivot: None,
        policies: Policies::default(),
        source_generation: session.document_generation(),
    }
}

fn shared_selection(preview: &Value) -> Result<Selection, String> {
    let ids = preview["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|id| crate::identity::parse_id(id.as_str().unwrap_or_default()))
        .collect::<Result<Vec<_>, String>>()?;
    let faces = serde_json::from_value::<Vec<Value>>(preview["faces"].clone())
        .unwrap_or_default()
        .iter()
        .filter_map(|face| {
            Some(FaceId {
                solid: u32::try_from(face["solid"].as_u64()?).ok()?,
                side: u32::try_from(face["side"].as_u64()?).ok()?,
            })
        })
        .collect();
    Ok(Selection { ids, faces })
}

fn adopt_shared(tool: &RepeatTool, session: &mut Session, state: &State) -> Result<bool, String> {
    let report = session.repeat_array();
    let preview = &report["preview"];
    let scatter = preview["kind"] == "surface_scatter";
    if preview["valid"] != true || scatter != tool.get_scatter_mode() {
        return Ok(false);
    }
    if scatter {
        load_scatter_settings(tool, &scatter_settings(preview)?);
    } else {
        load_settings(tool, preview_settings(preview)?);
    }
    let used = shared_selection(preview)?;
    describe(tool, &used);
    *state.context.borrow_mut() = Some(Context::new(tool, session, used));
    state.token.set(preview["token"].as_u64());
    session.show_repeat_preview();
    tool.set_preview_due(false);
    present(tool, &report);
    Ok(true)
}

fn shuffle(tool: &RepeatTool) {
    let seed = tool.get_seed().trim().parse::<u64>().unwrap_or_default();
    tool.set_seed(seed.wrapping_add(1).to_string().into());
    edited(tool);
}

fn bind(app: &AppWindow, access: &DocumentAccess, state: &Rc<State>) {
    let link = Link::new(app, access);
    let tool = app.global::<RepeatTool>();
    tool.on_invalidate({
        let link = link.clone();
        move || {
            link.with(|app, _| edited(&app.global::<RepeatTool>()));
        }
    });
    tool.on_shuffle({
        let link = link.clone();
        move || {
            link.with(|app, _| shuffle(&app.global::<RepeatTool>()));
        }
    });
    tool.on_preview({
        let (link, state) = (link.clone(), state.clone());
        move || {
            link.with(|app, session| {
                preview_or_explain(&app.global::<RepeatTool>(), session, &state);
            });
        }
    });
    tool.on_use_last_settings({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                if let Some(request) = session.last_repeat_array_settings() {
                    let tool = app.global::<RepeatTool>();
                    load_settings(&tool, request);
                    edited(&tool);
                }
            });
        }
    });
    tool.on_apply({
        let (link, state) = (link.clone(), state.clone());
        move || {
            let applied = link.with(|app, session| {
                let tool = app.global::<RepeatTool>();
                let Some(token) = state.token.get().filter(|_| tool.get_ready()) else {
                    return false;
                };
                match session.apply_repeat_array(Actor::User, token) {
                    Ok(_) => {
                        state.token.set(None);
                        state.tint.restore(session);
                        true
                    }
                    Err(_) if session.repeat_token() != Some(token) => {
                        lose_preview(&tool, &state);
                        false
                    }
                    Err(error) => {
                        if !session.may_renew(&[REPEAT, SCATTER]) {
                            pause(app, session, &error);
                            return false;
                        }
                        preview_or_explain(&tool, session, &state);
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
                drop_draft(&app.global::<RepeatTool>(), session, &state);
                state.tint.restore(session);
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

    pub fn open(&self, session: &mut Session, scatter: bool) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<RepeatTool>();
        tool.set_scatter_mode(scatter);
        if scatter {
            self.state.tint.hide(session);
        } else {
            self.state.tint.restore(session);
        }
        tool.set_last_settings_available(session.last_repeat_array_settings().is_some());
        tool.set_held(0);
        session.forget_shown_repeat();
        match adopt_shared(&tool, session, &self.state) {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => app.set_message(error.into()),
        }
        if scatter {
            load_scatter_settings(&tool, &scatter_defaults(session));
        } else {
            load_settings(&tool, array_defaults(session));
        }
        self.state.context.borrow_mut().take();
        follow_selection(&tool, session, &self.state);
    }

    pub fn refresh(&self, session: &mut Session, may_renew: bool) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<RepeatTool>();
        let token = session.repeat_token();
        if token != self.state.token.get() {
            lose_preview(&tool, &self.state);
            match adopt_shared(&tool, session, &self.state) {
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => tool.set_message(error.into()),
            }
        }
        let current = self
            .state
            .context
            .borrow()
            .as_ref()
            .is_some_and(|context| context.current(session));
        if !current {
            follow_selection(&tool, session, &self.state);
        } else if may_renew
            && !tool.get_preview_due()
            && session.repeat_is_behind(self.state.token.get())
        {
            preview_or_explain(&tool, session, &self.state);
        }
    }
}
