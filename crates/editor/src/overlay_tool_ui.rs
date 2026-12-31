use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use map_core::ObjectId;
use map_core::overlay::{Options, Placement};
use map_core::surface::FaceId;
use serde_json::Value;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use source_formats::vmf::{Entity, format_number};

use crate::count::count;
use crate::docked_tool::{HiddenTint, Link, SelectionStart, WAITS_TO_START, check_same_map};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, OverlaySpot, Pointer, SelectMode, Session, overlay::Request};
use crate::{AppWindow, OverlayCorner, OverlayMode, OverlayRow, OverlayTool, ui::preview_image};

const UNITS_PER_TEXEL: f64 = 0.25;
const FALLBACK_SIZE: [f64; 2] = [64.0, 64.0];
const LISTED_OVERLAYS: usize = 50;

type Corners = [[f64; 2]; 4];

#[derive(PartialEq)]
struct ListKey {
    generation: u64,
    revision: u64,
    search: String,
}

struct State {
    token: Cell<Option<u64>>,
    spot: RefCell<Option<OverlaySpot>>,
    /// What a placed overlay keeps that the panel has no fields for.
    placed_options: RefCell<Options>,
    spot_map: Cell<u64>,
    texture: Cell<[f64; 2]>,
    sized: Cell<bool>,
    seen: RefCell<String>,
    faces: RefCell<Vec<FaceId>>,
    target: Cell<Option<u32>>,
    target_map: Cell<u64>,
    original: Cell<Option<Corners>>,
    shown: Cell<Corners>,
    edited: RefCell<Option<Entity>>,
    list: RefCell<Option<(ListKey, Vec<Value>)>>,
    dragging: Cell<bool>,
    view: Cell<Option<(render::Camera, (u32, u32))>>,
    start: SelectionStart,
    tint: HiddenTint,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn number(value: &str, name: &str) -> Result<f64, String> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("Enter the {name} as a number."))
}

fn show_material(tool: &OverlayTool, session: &Session, state: &State) {
    let preview = session.material_preview(&tool.get_material()).ok();
    state.texture.set(
        preview
            .as_ref()
            .filter(|preview| !preview.missing && preview.width > 0 && preview.height > 0)
            .map_or(FALLBACK_SIZE, |preview| {
                [preview.width, preview.height].map(|size| f64::from(size) * UNITS_PER_TEXEL)
            }),
    );
    tool.set_material_image(
        preview
            .map(|preview| preview_image(&preview))
            .unwrap_or_default(),
    );
}

fn show_texture_size(tool: &OverlayTool, state: &State) {
    let [width, height] = state.texture.get();
    tool.set_overlay_width(format_number(width).into());
    tool.set_overlay_height(format_number(height).into());
}

fn follow_material_size(tool: &OverlayTool, state: &State) {
    let [width, height] = state.texture.get();
    match number(&tool.get_overlay_width(), "width") {
        Ok(chosen) if state.sized.get() && tool.get_keep_proportions() => {
            tool.set_overlay_height(format_number(chosen * height / width).into());
        }
        Ok(_) if state.sized.get() => (),
        _ => show_texture_size(tool, state),
    }
}

fn drop_preview(tool: &OverlayTool, session: &mut Session, state: &State) {
    if let Some(token) = state.token.take() {
        let _ = session.cancel_overlay(Actor::User, token);
    }
    tool.set_ready(false);
}

fn face(value: &Value) -> Option<FaceId> {
    Some(FaceId {
        solid: value["solid"].as_u64()?.try_into().ok()?,
        side: value["side"].as_u64()?.try_into().ok()?,
    })
}

fn bound_faces(report: &Value) -> Vec<FaceId> {
    match report["sources"].as_array() {
        Some(faces) => faces.iter().filter_map(face).collect(),
        None => face(report)
            .or_else(|| face(&report["source"]))
            .into_iter()
            .collect(),
    }
}

fn local_corners(report: &Value) -> Option<Corners> {
    let mut corners = Corners::default();
    for (corner, value) in corners.iter_mut().zip(report["local_corners"].as_array()?) {
        *corner = [value[0].as_f64()?, value[1].as_f64()?];
    }
    Some(corners)
}

fn corner_text(value: f64) -> slint::SharedString {
    format_number((value * 100.0).round() / 100.0).into()
}

fn show_corners(tool: &OverlayTool, state: &State, corners: Corners) {
    state.shown.set(corners);
    tool.set_corners(ModelRc::new(VecModel::from(
        corners
            .map(|[u, v]| OverlayCorner {
                u: corner_text(u),
                v: corner_text(v),
            })
            .to_vec(),
    )));
}

/// The fields show rounded values. Only those that were changed count.
fn entered_corners(tool: &OverlayTool, state: &State) -> Result<Corners, String> {
    let mut corners = state.shown.get();
    for (corner, row) in corners.iter_mut().zip(tool.get_corners().iter()) {
        for (value, text) in corner.iter_mut().zip([row.u, row.v]) {
            if text != corner_text(*value) {
                *value = number(&text, "corner")?;
            }
        }
    }
    Ok(corners)
}

fn fit_options(tool: &OverlayTool) -> Result<Options, String> {
    let range = |from: &str, to: &str, name: &str| {
        Ok::<_, String>([number(from, name)? as f32, number(to, name)? as f32])
    };
    let options = Options {
        material: tool.get_material().trim().into(),
        u: range(&tool.get_u_start(), &tool.get_u_end(), "texture range")?,
        v: range(&tool.get_v_start(), &tool.get_v_end(), "texture range")?,
        ..Options::default()
    };
    if tool.get_water() {
        return Ok(options);
    }
    let [fade_min, fade_max] = range(&tool.get_fade_from(), &tool.get_fade_to(), "fade distance")?;
    let name = tool.get_name();
    Ok(Options {
        targetname: (!name.trim().is_empty()).then(|| name.trim().into()),
        render_order: tool.get_render_order().clamp(0, 3) as _,
        fade_min,
        fade_max,
        ..options
    })
}

fn show_options(tool: &OverlayTool, options: &Value) {
    let text = |value: &Value| format_number(value.as_f64().unwrap_or_default()).into();
    tool.set_material(options["material"].as_str().unwrap_or_default().into());
    tool.set_name(options["targetname"].as_str().unwrap_or_default().into());
    tool.set_render_order(options["render_order"].as_i64().unwrap_or_default() as i32);
    tool.set_u_start(text(&options["u"][0]));
    tool.set_u_end(text(&options["u"][1]));
    tool.set_v_start(text(&options["v"][0]));
    tool.set_v_end(text(&options["v"][1]));
    tool.set_fade_from(text(&options["fade_min"]));
    tool.set_fade_to(text(&options["fade_max"]));
}

fn overlay_name(entry: &Value) -> String {
    entry["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let kind = if entry["water_transition"] == true {
                "Water transition"
            } else {
                "Overlay"
            };
            format!("{kind} {}", entry["id"])
        })
}

fn overlay_row(entry: &Value, chosen: Option<ObjectId>) -> OverlayRow {
    let usable = entry["eligible"] == true;
    let material = entry["material"].as_str().unwrap_or_default();
    let faces = entry["source_count"].as_u64().unwrap_or(1) as usize;
    OverlayRow {
        id: entry["id"].to_string().into(),
        name: overlay_name(entry).into(),
        detail: if usable {
            format!("{material} · {}", count(faces, "face", "faces"))
        } else {
            entry["error"]
                .as_str()
                .unwrap_or("This overlay cannot be edited here")
                .to_owned()
        }
        .into(),
        usable,
        chosen: chosen
            .is_some_and(|chosen| matches!(chosen, ObjectId::Entity(id) if entry["id"] == id)),
    }
}

fn show_overlays(tool: &OverlayTool, session: &Session, state: &State) {
    let key = ListKey {
        generation: session.document_generation(),
        revision: session.document().revision(),
        search: tool.get_search().into(),
    };
    if state
        .list
        .borrow()
        .as_ref()
        .is_none_or(|(known, _)| *known != key)
    {
        match session.browse_overlay_targets(&key.search, 0, LISTED_OVERLAYS) {
            Ok(mut report) => {
                let total = report["total"].as_u64().unwrap_or_default() as usize;
                tool.set_overlay_count(total as i32);
                tool.set_overlays_note(
                    if total > LISTED_OVERLAYS {
                        format!("Shows {LISTED_OVERLAYS} of {total}. Search to find the others.")
                    } else {
                        String::new()
                    }
                    .into(),
                );
                let entries = match report["entries"].take() {
                    Value::Array(entries) => entries,
                    _ => Vec::new(),
                };
                state.list.replace(Some((key, entries)));
            }
            Err(error) => tool.set_message(error.into()),
        }
    }
    let selected = session.selected_ids();
    let chosen = match selected.as_slice() {
        [id] => Some(*id),
        _ => None,
    };
    let rows = state
        .list
        .borrow()
        .iter()
        .flat_map(|(_, entries)| entries)
        .map(|entry| overlay_row(entry, chosen))
        .collect::<Vec<_>>();
    tool.set_overlays(ModelRc::new(VecModel::from(rows)));
}

fn hold_draft(tool: &OverlayTool, session: &Session, state: &State, report: &Value) {
    let draft = &report["draft"];
    state.token.set(draft["token"].as_u64());
    state.seen.replace(session.overlay_stamp());
    tool.set_agent_preview(false);
    tool.set_message("".into());
}

fn preview_fit(tool: &OverlayTool, session: &mut Session, state: &State) -> Result<(), String> {
    let faces = state.faces.borrow().clone();
    let Some((source, others)) = faces.split_first() else {
        return Ok(());
    };
    let snapshot = session.overlay_stamp();
    let report = match state.target.get() {
        Some(target) => {
            check_same_map(session, state.target_map.get())?;
            session.preview_overlay_rebind_faces(Actor::User, target, *source, others, &snapshot)?
        }
        None => {
            if tool.get_material().trim().is_empty() {
                return Err("Choose a material first.".into());
            }
            session.preview_overlay_faces(
                Actor::User,
                Request {
                    source: *source,
                    options: fit_options(tool)?,
                    water_transition: tool.get_water(),
                    placement: None,
                },
                others,
                &snapshot,
            )?
        }
    };
    hold_draft(tool, session, state, &report);
    tool.set_ready(true);
    tool.set_summary(format!("Covers {}", count(faces.len(), "face", "faces")).into());
    Ok(())
}

fn preview_corners(
    tool: &OverlayTool,
    session: &mut Session,
    state: &State,
    corners: Corners,
) -> Result<(), String> {
    let Some(target) = state.target.get() else {
        return Ok(());
    };
    let snapshot = session.overlay_stamp();
    let report = session.preview_overlay_corners(Actor::User, target, corners, &snapshot)?;
    hold_draft(tool, session, state, &report);
    tool.set_refitting(false);
    tool.set_ready(state.original.get() != Some(corners));
    tool.set_summary("".into());
    Ok(())
}

fn load_fit(tool: &OverlayTool, session: &mut Session, state: &State) {
    drop_preview(tool, session, state);
    let report = session.get_overlay_state();
    let faces = bound_faces(&report["selected_source"]);
    tool.set_faces(faces.len() as i32);
    tool.set_summary("".into());
    tool.set_message(
        report["selection_error"]
            .as_str()
            .filter(|_| !session.selected_faces().is_empty())
            .unwrap_or_default()
            .into(),
    );
    let can_preview = !faces.is_empty()
        && session.foreign_overlay(Actor::User).is_none()
        && (state.target.get().is_some() || !tool.get_material().trim().is_empty());
    state.faces.replace(faces);
    tool.set_preview_due(can_preview);
}

fn load_edit(tool: &OverlayTool, session: &mut Session, state: &State) {
    drop_preview(tool, session, state);
    show_overlays(tool, session, state);
    let report = session.get_overlay_state();
    let selected = &report["selected_corners"];
    let target = report["selected_overlay"]["id"]
        .as_u64()
        .or_else(|| selected["id"].as_u64())
        .and_then(|id| id.try_into().ok());
    let corners = local_corners(selected);
    state.target.set(target);
    state.target_map.set(session.document_generation());
    state.original.set(corners);
    state.edited.replace(selected_entity(session));
    tool.set_preview_due(false);
    tool.set_refitting(false);
    tool.set_editing(target.is_some());
    tool.set_summary("".into());
    let single_overlay = session.selected_ids().len() == 1
        && tool.get_overlays().iter().any(|overlay| overlay.chosen);
    tool.set_message(
        report["corners_error"]
            .as_str()
            .filter(|_| single_overlay)
            .unwrap_or_default()
            .into(),
    );
    let references = if report["selected_overlay"]["reference_required"] == true {
        report["selected_overlay"]["references"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(face)
            .collect()
    } else {
        Vec::new()
    };
    tool.set_references(ModelRc::new(VecModel::from(
        references
            .iter()
            .map(|face| format!("Brush {} · face {}", face.solid, face.side).into())
            .collect::<Vec<slint::SharedString>>(),
    )));
    tool.set_reference(if references.is_empty() { -1 } else { 0 });
    state.faces.replace(references);
    let Some(corners) = corners else {
        tool.set_corners(ModelRc::default());
        return;
    };
    show_corners(tool, state, corners);
    tool.set_preview_due(session.foreign_overlay(Actor::User).is_none());
}

fn selected_entity(session: &Session) -> Option<Entity> {
    match session.selected_ids().as_slice() {
        [ObjectId::Entity(id)] => session.document().entity(*id).cloned(),
        _ => None,
    }
}

fn keep_entered_corners(tool: &OverlayTool, session: &Session, state: &State) -> bool {
    let kept = tool.get_mode() == OverlayMode::Edit
        && tool.get_can_edit_corners()
        && state.target_map.get() == session.document_generation()
        && session.foreign_overlay(Actor::User).is_none()
        && *state.edited.borrow() == selected_entity(session);
    if kept {
        state.token.set(None);
        state.seen.replace(session.overlay_stamp());
        tool.set_ready(false);
        tool.set_preview_due(true);
    }
    kept
}

fn load(tool: &OverlayTool, session: &mut Session, state: &State) {
    match tool.get_mode() {
        OverlayMode::Place => {}
        OverlayMode::Fit => {
            let moving_here = match state.target.get() {
                Some(_) => check_same_map(session, state.target_map.get())
                    .inspect_err(|_| stop_moving(tool, state)),
                None => Ok(()),
            };
            load_fit(tool, session, state);
            if let Err(error) = moving_here {
                tool.set_message(error.into());
            }
        }
        OverlayMode::Edit => load_edit(tool, session, state),
    }
    tool.set_agent_preview(session.foreign_overlay(Actor::User).is_some());
    state.seen.replace(session.overlay_stamp());
}

fn enter_mode(tool: &OverlayTool, session: &mut Session, state: &State) {
    drop_preview(tool, session, state);
    forget_spot(tool, state);
    tool.set_summary("".into());
    tool.set_faces(0);
    match tool.get_mode() {
        OverlayMode::Fit => {
            state.tint.hide(session);
            if tool.get_moving().is_empty() {
                state.target.set(None);
            }
        }
        OverlayMode::Edit | OverlayMode::Place => {
            state.tint.restore(session);
            stop_moving(tool, state);
        }
    }
    begin_selection(tool, session, state);
    load(tool, session, state);
}

/// Overlays are chosen as objects, and the faces they cover as faces.
fn begin_selection(tool: &OverlayTool, session: &mut Session, state: &State) {
    let wants_faces = match tool.get_mode() {
        OverlayMode::Place => session.face_mode(),
        OverlayMode::Fit => true,
        OverlayMode::Edit => false,
    };
    if session.face_mode() == wants_faces {
        state.start.forget();
    } else if state.start.may_begin(session) {
        session.set_face_mode(wants_faces);
    }
    let waits = state.start.is_waiting();
    if waits || tool.get_message() == WAITS_TO_START {
        let message = if waits { WAITS_TO_START } else { "" };
        tool.set_message(message.into());
    }
}

fn stop_moving(tool: &OverlayTool, state: &State) {
    state.target.set(None);
    tool.set_moving("".into());
}

fn refit(tool: &OverlayTool, session: &mut Session, state: &State) -> Result<(), String> {
    let Some(target) = state.target.get() else {
        return Ok(());
    };
    let reference = state
        .faces
        .borrow()
        .get(tool.get_reference().max(0) as usize)
        .copied();
    let snapshot = session.overlay_stamp();
    let report =
        session.preview_overlay_refit_reference(Actor::User, target, reference, &snapshot)?;
    hold_draft(tool, session, state, &report);
    tool.set_preview_due(false);
    tool.set_refitting(true);
    tool.set_ready(true);
    Ok(())
}

fn take_over(tool: &OverlayTool, session: &mut Session, state: &State) -> Result<(), String> {
    let token = session
        .foreign_overlay(Actor::User)
        .ok_or("The agent has closed its preview.")?;
    let report = session.review_overlay(Actor::User, token)?;
    let draft = &report["draft"];
    let target = draft["entity"]
        .as_str()
        .and_then(|id| id.strip_prefix("entity:"))
        .and_then(|id| id.parse().ok());
    let faces = bound_faces(draft);
    let operation = draft["operation"].as_str().unwrap_or_default();
    let placement = session.overlay_placement();
    state.spot.take();
    tool.set_placed(false);
    tool.set_preview_due(false);
    state.target.set(target);
    state.target_map.set(session.document_generation());
    if let Some((face, placement, options)) = placement {
        tool.set_mode(OverlayMode::Place);
        tool.set_material(options.material.as_str().into());
        show_material(tool, session, state);
        let [width, height] = placement.size;
        tool.set_overlay_width(format_number(width).into());
        tool.set_overlay_height(format_number(height).into());
        tool.set_rotation(format_number(placement.rotation).into());
        state.sized.set(true);
        let point = placement.center;
        state.spot.replace(Some(OverlaySpot { face, point }));
        state.spot_map.set(session.document_generation());
        state.placed_options.replace(options);
        tool.set_placed(true);
    } else if matches!(operation, "corners" | "refit") {
        tool.set_mode(OverlayMode::Edit);
        tool.set_editing(true);
        tool.set_refitting(operation == "refit");
        state.original.set(None);
        if let Some(corners) = local_corners(draft) {
            show_corners(tool, state, corners);
        }
        show_overlays(tool, session, state);
    } else {
        tool.set_mode(OverlayMode::Fit);
        tool.set_water(draft["water_transition"] == true);
        tool.set_faces(faces.len() as i32);
        show_options(tool, &draft["options"]);
        show_material(tool, session, state);
        tool.set_moving(
            target
                .map_or_else(String::new, |id| format!("Overlay {id}"))
                .into(),
        );
        state.faces.replace(faces);
    }
    hold_draft(tool, session, state, &report);
    tool.set_ready(true);
    tool.set_summary("The agent's preview".into());
    Ok(())
}

fn hide_handles(session: &mut Session, state: &State) {
    if session.overlay_corner_handles_owned(Actor::User)
        && let Some(token) = state.token.get()
        && let Ok(report) = session.cancel_overlay_corner_handles(Actor::User, token)
    {
        state.token.set(report["draft"]["token"].as_u64());
    }
}

fn arm_handles(session: &mut Session, state: &State, camera: render::Camera, size: (u32, u32)) {
    if session.overlay_corner_handles_interactive(Actor::User, camera, size) {
        return;
    }
    hide_handles(session, state);
    let Some(token) = state.token.get() else {
        return;
    };
    let stamp = session.overlay_corner_handle_stamp();
    if let Ok(report) =
        session.begin_overlay_corner_handles(Actor::User, token, camera, size, &stamp)
    {
        state.token.set(report["draft"]["token"].as_u64());
        state.seen.replace(session.overlay_stamp());
    }
}

fn follow_drag(tool: &OverlayTool, session: &Session, state: &State, report: &Value) {
    let draft = &report["draft"];
    state.token.set(draft["token"].as_u64());
    state.seen.replace(session.overlay_stamp());
    if let Some(corners) = local_corners(draft) {
        show_corners(tool, state, corners);
        tool.set_ready(state.original.get() != Some(corners));
    }
}

fn apply(tool: &OverlayTool, session: &mut Session, state: &State) {
    if tool.get_preview_due() {
        tool.set_preview_due(false);
        show_preview(tool, session, state);
    }
    hide_handles(session, state);
    let Some(token) = state.token.get().filter(|_| tool.get_ready()) else {
        return;
    };
    let mode = tool.get_mode();
    let summary = match mode {
        OverlayMode::Place => "Overlay added. Click a surface to place another.",
        OverlayMode::Fit if state.target.get().is_some() => "Overlay moved",
        OverlayMode::Fit => "Overlay added. Click a face to cover another.",
        OverlayMode::Edit => "Overlay changed",
    };
    match session.apply_overlay(Actor::User, token) {
        Ok(_) => {
            forget_spot(tool, state);
            if mode == OverlayMode::Fit {
                stop_moving(tool, state);
                begin_selection(tool, session, state);
            }
            load(tool, session, state);
            tool.set_summary(summary.into());
        }
        Err(error) => tool.set_message(error.into()),
    }
}

fn preview(tool: &OverlayTool, session: &mut Session, state: &State) -> Result<(), String> {
    match tool.get_mode() {
        OverlayMode::Place => preview_place(tool, session, state),
        OverlayMode::Fit => preview_fit(tool, session, state),
        OverlayMode::Edit if !tool.get_can_edit_corners() => Ok(()),
        OverlayMode::Edit => {
            let corners = entered_corners(tool, state)?;
            preview_corners(tool, session, state, corners)
        }
    }
}

fn preview_place(tool: &OverlayTool, session: &mut Session, state: &State) -> Result<(), String> {
    let Some(spot) = *state.spot.borrow() else {
        return Ok(());
    };
    if let Err(error) = check_same_map(session, state.spot_map.get()) {
        drop_preview(tool, session, state);
        forget_spot(tool, state);
        return Err(error);
    }
    if tool.get_material().trim().is_empty() {
        return Err("Choose a material first.".into());
    }
    let snapshot = session.overlay_stamp();
    let report = session.preview_overlay(
        Actor::User,
        Request {
            source: spot.face,
            options: Options {
                material: tool.get_material().trim().into(),
                ..state.placed_options.borrow().clone()
            },
            water_transition: false,
            placement: Some(Placement {
                center: spot.point,
                size: [
                    number(&tool.get_overlay_width(), "width")?,
                    number(&tool.get_overlay_height(), "height")?,
                ],
                rotation: number(&tool.get_rotation(), "rotation")?,
            }),
        },
        &snapshot,
    )?;
    hold_draft(tool, session, state, &report);
    tool.set_ready(true);
    let faces = report["draft"]["sources"].as_array().map_or(1, Vec::len);
    tool.set_summary(format!("On {}", count(faces, "face", "faces")).into());
    Ok(())
}

fn is_outdated(session: &Session, state: &State) -> bool {
    !session.owns_overlay(Actor::User, state.token.get())
        && *state.seen.borrow() != session.overlay_stamp()
}

fn show_preview(tool: &OverlayTool, session: &mut Session, state: &State) {
    if tool.get_mode() != OverlayMode::Place
        && is_outdated(session, state)
        && !keep_entered_corners(tool, session, state)
    {
        load(tool, session, state);
        if tool.get_message().is_empty() {
            tool.set_message(
                "The selection or the map changed. Check the values, then try again.".into(),
            );
        }
        tool.set_ready(false);
        return;
    }
    match preview(tool, session, state) {
        Ok(()) => tool.set_message("".into()),
        Err(error) => {
            drop_preview(tool, session, state);
            state.seen.replace(session.overlay_stamp());
            tool.set_summary("".into());
            tool.set_message(error.into());
        }
    }
}

fn forget_spot(tool: &OverlayTool, state: &State) {
    state.token.set(None);
    state.spot.take();
    state.placed_options.take();
    tool.set_placed(false);
    tool.set_ready(false);
    tool.set_message("".into());
}

fn use_material(tool: &OverlayTool, session: &Session, state: &State, material: &str) {
    tool.set_material(material.into());
    show_material(tool, session, state);
    follow_material_size(tool, state);
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let state = Rc::new(State {
            token: Cell::new(None),
            spot: RefCell::new(None),
            placed_options: RefCell::default(),
            spot_map: Cell::new(0),
            texture: Cell::new(FALLBACK_SIZE),
            sized: Cell::new(false),
            seen: RefCell::default(),
            faces: RefCell::default(),
            target: Cell::new(None),
            target_map: Cell::new(0),
            original: Cell::new(None),
            shown: Cell::default(),
            edited: RefCell::default(),
            list: RefCell::default(),
            dragging: Cell::new(false),
            view: Cell::new(None),
            start: SelectionStart::default(),
            tint: HiddenTint::default(),
        });
        let tool = app.global::<OverlayTool>();
        tool.on_material_changed({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    show_material(&tool, session, &state);
                    follow_material_size(&tool, &state);
                });
            }
        });
        tool.on_size_changed({
            let (app, state) = (app.as_weak(), state.clone());
            move |width_changed| {
                let Some(app) = app.upgrade() else {
                    return;
                };
                let tool = app.global::<OverlayTool>();
                state.sized.set(true);
                if !tool.get_keep_proportions() {
                    return;
                }
                let [width, height] = state.texture.get();
                if width_changed {
                    if let Ok(value) = number(&tool.get_overlay_width(), "width") {
                        tool.set_overlay_height(format_number(value * height / width).into());
                    }
                } else if let Ok(value) = number(&tool.get_overlay_height(), "height") {
                    tool.set_overlay_width(format_number(value * width / height).into());
                }
            }
        });
        tool.on_texture_size({
            let (app, state) = (app.as_weak(), state.clone());
            move || {
                if let Some(app) = app.upgrade() {
                    state.sized.set(false);
                    show_texture_size(&app.global::<OverlayTool>(), &state);
                }
            }
        });
        tool.on_turn({
            let app = app.as_weak();
            move || {
                if let Some(app) = app.upgrade() {
                    let tool = app.global::<OverlayTool>();
                    let rotation = number(&tool.get_rotation(), "rotation").unwrap_or_default();
                    tool.set_rotation(format_number((rotation + 90.0).rem_euclid(360.0)).into());
                }
            }
        });
        tool.on_preview({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    show_preview(&app.global::<OverlayTool>(), session, &state);
                });
            }
        });
        tool.on_mode_chosen({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    enter_mode(&app.global::<OverlayTool>(), session, &state);
                });
            }
        });
        tool.on_search_changed({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    show_overlays(&app.global::<OverlayTool>(), session, &state);
                });
            }
        });
        tool.on_choose({
            let (link, state) = (link.clone(), state.clone());
            move |id| {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    let Ok(id) = id.parse() else {
                        return;
                    };
                    match session.select(&[ObjectId::Entity(id)], SelectMode::Replace) {
                        Ok(()) => load(&tool, session, &state),
                        Err(error) => tool.set_message(error.into()),
                    }
                });
            }
        });
        tool.on_refit({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    if tool.get_refitting() {
                        load(&tool, session, &state);
                    } else if let Err(error) = refit(&tool, session, &state) {
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_move_to_faces({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    let name = tool
                        .get_overlays()
                        .iter()
                        .find(|overlay| overlay.chosen)
                        .map(|overlay| overlay.name)
                        .unwrap_or_else(|| "Overlay".into());
                    tool.set_moving(name);
                    tool.set_mode(OverlayMode::Fit);
                    enter_mode(&tool, session, &state);
                });
            }
        });
        tool.on_stop_moving({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    stop_moving(&tool, &state);
                    load(&tool, session, &state);
                });
            }
        });
        tool.on_take_over({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    if let Err(error) = take_over(&tool, session, &state) {
                        tool.set_agent_preview(false);
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_apply({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| apply(&app.global::<OverlayTool>(), session, &state));
            }
        });
        tool.on_cancel({
            let state = state.clone();
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    drop_preview(&tool, session, &state);
                    forget_spot(&tool, &state);
                    stop_moving(&tool, &state);
                    state.dragging.set(false);
                    state.list.take();
                    tool.set_preview_due(false);
                    tool.set_editing(false);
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

    pub fn open(&self, session: &mut Session, mode: OverlayMode) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<OverlayTool>();
        tool.set_mode(mode);
        tool.set_search("".into());
        stop_moving(&tool, &self.state);
        show_material(&tool, session, &self.state);
        enter_mode(&tool, session, &self.state);
    }

    pub fn choose_material(&self, session: &Session, material: &str) {
        if let Some(app) = self.app.upgrade() {
            let tool = app.global::<OverlayTool>();
            use_material(&tool, session, &self.state, material);
            tool.set_preview_due(true);
        }
    }

    pub fn place(
        &self,
        session: &mut Session,
        camera: render::Camera,
        pointer: Pointer,
    ) -> Result<(), String> {
        let Some(app) = self.app.upgrade() else {
            return Ok(());
        };
        let tool = app.global::<OverlayTool>();
        let spot = session.overlay_spot(camera, pointer)?;
        self.state.spot.replace(Some(spot));
        self.state.spot_map.set(session.document_generation());
        self.state.placed_options.take();
        tool.set_placed(true);
        tool.set_preview_due(false);
        show_preview(&tool, session, &self.state);
        Ok(())
    }

    pub fn refresh(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<OverlayTool>();
        if self.state.start.ends_waiting(session) {
            begin_selection(&tool, session, &self.state);
        }
        let agent_preview = session.foreign_overlay(Actor::User).is_some();
        let own = session.owns_overlay(Actor::User, self.state.token.get());
        tool.set_agent_preview(agent_preview);
        if tool.get_mode() == OverlayMode::Place {
            if self.state.spot.borrow().is_some() && tool.get_ready() && !own {
                tool.set_ready(false);
                tool.set_preview_due(!agent_preview);
            }
            return;
        }
        let lost = !own && self.state.token.get().is_some();
        if (lost || is_outdated(session, &self.state))
            && !keep_entered_corners(&tool, session, &self.state)
        {
            load(&tool, session, &self.state);
        }
    }

    pub fn dragging(&self) -> bool {
        self.state.dragging.get()
    }

    pub fn follow_view(&self, session: &mut Session, camera: render::Camera, size: (u32, u32)) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<OverlayTool>();
        let moved = self.state.view.replace(Some((camera, size))) != Some((camera, size));
        let editable = tool.get_mode() == OverlayMode::Edit
            && tool.get_can_edit_corners()
            && !tool.get_preview_due();
        if moved || !editable || self.state.dragging.get() {
            return;
        }
        session.publish_camera(camera);
        arm_handles(session, &self.state, camera, size);
    }

    pub fn press(&self, session: &mut Session, camera: render::Camera, pointer: Pointer) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        session.publish_camera(camera);
        if !session.overlay_corner_handles_interactive(Actor::User, camera, pointer.size) {
            return false;
        }
        let picked = self.state.token.get().and_then(|token| {
            session
                .pick_overlay_corner_handle(Actor::User, token, pointer)
                .ok()
        });
        let Some(report) = picked else {
            return false;
        };
        self.state.dragging.set(true);
        follow_drag(&app.global::<OverlayTool>(), session, &self.state, &report);
        true
    }

    pub fn moved(&self, session: &mut Session, pointer: Pointer) {
        let (Some(app), Some(token)) = (self.app.upgrade(), self.state.token.get()) else {
            return;
        };
        let tool = app.global::<OverlayTool>();
        match session.move_overlay_corner_handle(Actor::User, token, pointer) {
            Ok(report) => {
                follow_drag(&tool, session, &self.state, &report);
                tool.set_message("".into());
            }
            Err(error) => tool.set_message(error.into()),
        }
    }

    pub fn release(&self, session: &mut Session) {
        self.end_drag(session, Session::finish_overlay_corner_handles);
    }

    pub fn abort(&self, session: &mut Session) {
        self.end_drag(session, Session::cancel_overlay_corner_handles);
    }

    fn end_drag(
        &self,
        session: &mut Session,
        end: fn(&mut Session, Actor, u64) -> Result<Value, String>,
    ) {
        self.state.dragging.set(false);
        let (Some(app), Some(token)) = (self.app.upgrade(), self.state.token.get()) else {
            return;
        };
        let tool = app.global::<OverlayTool>();
        match end(session, Actor::User, token) {
            Ok(report) => follow_drag(&tool, session, &self.state, &report),
            Err(error) => tool.set_message(error.into()),
        }
    }
}
