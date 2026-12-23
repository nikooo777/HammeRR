use crate::present::Present;
use glam::DVec3;
use map_core::compile_region::{Bounds, Definition, Edit, MAX_ACTIVE, Selection};
use serde_json::Value;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use source_formats::vmf::format_number;
use std::{cell::RefCell, rc::Rc};

use crate::{
    CompileRegionWindow,
    count::count,
    runtime::{DocumentAccess, DocumentContinuation},
    session::{Actor, Session},
};

#[derive(Default)]
struct Form {
    generation: Option<u64>,
    token: Option<u64>,
    seen: Option<String>,
    saved: Value,
    repair_legacy: bool,
    reviewed: Option<Edit>,
}

pub struct Controller {
    pub window: CompileRegionWindow,
    form: Rc<RefCell<Form>>,
}

fn fields(window: &CompileRegionWindow) -> Result<Definition, String> {
    let number = |text: slint::SharedString| {
        text.trim()
            .parse::<f64>()
            .map_err(|_| "Enter numeric region corners".to_string())
    };
    Ok(Definition {
        enabled: window.get_region_enabled(),
        bounds: Bounds {
            mins: DVec3::new(
                number(window.get_min_x())?,
                number(window.get_min_y())?,
                number(window.get_min_z())?,
            ),
            maxs: DVec3::new(
                number(window.get_max_x())?,
                number(window.get_max_y())?,
                number(window.get_max_z())?,
            ),
        }
        .validate()
        .map_err(|error| error.to_string())?,
    })
}

fn load(window: &CompileRegionWindow, region: &Value) {
    let values = |name: &str| {
        region[name].as_array().map(|values| {
            DVec3::new(
                values[0].as_f64().unwrap(),
                values[1].as_f64().unwrap(),
                values[2].as_f64().unwrap(),
            )
        })
    };
    if let (Some(mins), Some(maxs)) = (values("mins"), values("maxs")) {
        window.set_min_x(format_number(mins.x).into());
        window.set_min_y(format_number(mins.y).into());
        window.set_min_z(format_number(mins.z).into());
        window.set_max_x(format_number(maxs.x).into());
        window.set_max_y(format_number(maxs.y).into());
        window.set_max_z(format_number(maxs.z).into());
    }
    if let Some(enabled) = region["enabled"].as_bool() {
        window.set_region_enabled(enabled);
    }
}

fn reset_review(window: &CompileRegionWindow, form: &RefCell<Form>) {
    form.borrow_mut().reviewed = None;
    window.set_ready(false);
    window.set_removing(false);
    window.set_message("Preview changes before applying.".into());
}

fn saved_label(entry: &Value) -> String {
    let name = entry["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or("Unnamed region");
    format!("{} · {name}", entry["slot"])
}

fn update_count(window: &CompileRegionWindow) {
    let n = window
        .get_selected_boxes()
        .iter()
        .filter(|&marked| marked)
        .count();
    window.set_selection_count(
        format!("{} selected · limit {MAX_ACTIVE}", count(n, "box", "boxes")).into(),
    );
}

fn load_set(window: &CompileRegionWindow, marked: Vec<bool>, enabled: bool) {
    window.set_selected_boxes(ModelRc::new(VecModel::from(marked)));
    window.set_set_enabled(enabled);
    update_count(window);
}

fn load_choice(window: &CompileRegionWindow, state: &Value, index: usize) {
    window.set_region_index(index as i32);
    window.set_new_name("".into());
    if index > 0 {
        load(window, &state["saved"][index - 1]);
    } else {
        let suggested = &state["suggested_bounds"];
        if let Some(error) = suggested["error"].as_str() {
            window.set_min_x("".into());
            window.set_min_y("".into());
            window.set_min_z("".into());
            window.set_max_x("".into());
            window.set_max_y("".into());
            window.set_max_z("".into());
            window.set_message(error.into());
        } else {
            load(window, suggested);
        }
        window.set_region_enabled(true);
    }
}

fn load_choices(window: &CompileRegionWindow, state: &Value) {
    let entries = state["saved"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut names = vec![slint::SharedString::from("New region…")];
    for entry in entries {
        let mut label = saved_label(entry);
        if entry["enabled"] == true {
            label.push_str(" · in use");
        }
        names.push(label.into());
    }
    window.set_region_names(ModelRc::new(VecModel::from(names)));
    let marked: Vec<_> = entries
        .iter()
        .map(|entry| entry["selected"] == true)
        .collect();
    let selecting = marked.iter().filter(|&&yes| yes).count() > 1;
    window.set_selecting(selecting);
    load_set(window, marked, state["build_scope"]["enabled"] != false);
    let index = entries
        .iter()
        .position(|entry| entry["selected"] == true)
        .or_else(|| entries.iter().position(|entry| entry["enabled"] == true))
        .unwrap_or(0);
    load_choice(
        window,
        state,
        if entries.is_empty() { 0 } else { index + 1 },
    );
}

fn update(window: &CompileRegionWindow, state: &Value, form: &RefCell<Form>) {
    let mut form = form.borrow_mut();
    let repair_legacy = state["repair_legacy"] == true;
    let generation = state["document_generation"].as_u64();
    if form.generation != generation {
        if form.generation.is_some() {
            window.set_message("Map changed. Review the current regions before editing.".into());
        }
        form.generation = generation;
        form.token = None;
        form.seen = None;
    }
    if form.seen.is_none() || form.saved != state["saved"] || form.repair_legacy != repair_legacy {
        form.repair_legacy = repair_legacy;
        let changed = form.seen.is_some();
        form.saved = state["saved"].clone();
        form.reviewed = None;
        load_choices(window, state);
        if changed {
            window.set_message(
                "Saved regions changed. Check the selection and preview again.".into(),
            );
        }
    }
    form.seen = state["snapshot"].as_str().map(str::to_owned);
    window.set_scope_help(state["help"].as_str().unwrap_or_default().into());
    window.set_repair_legacy(repair_legacy);
    let saved_error = state["saved_error"].as_str().unwrap_or_default();
    window.set_saved_error(if repair_legacy { "" } else { saved_error }.into());
    let scope = &state["build_scope"];
    let active = state["saved"]
        .as_array()
        .and_then(|entries| entries.iter().find(|entry| entry["enabled"] == true));
    let label = if let Some(error) = scope["error"].as_str() {
        format!("Builds blocked: {error}")
    } else if repair_legacy {
        format!("Current builds use the full map. {saved_error}")
    } else if let Some(boxes) = scope["boxes"].as_array() {
        format!(
            "Current builds use {} together.",
            count(boxes.len(), "saved box", "saved boxes")
        )
    } else if scope["enabled"] == true {
        let region = active
            .map(saved_label)
            .unwrap_or_else(|| "sealed region".into());
        format!(
            "Current builds use {region} · ({}) to ({})",
            corner(&scope["mins"]),
            corner(&scope["maxs"])
        )
    } else {
        "Current builds use the full map.".into()
    };
    window.set_committed(label.into());
    let draft = &state["draft"];
    window.set_can_review(draft["valid"] == true);
    window.set_can_frame_removal(draft["valid"] == true && draft["can_frame"] == true);
    if form.token.is_some() && draft["token"].as_u64() != form.token {
        form.token = None;
        form.reviewed = None;
        window.set_message(
            "Another preview replaced yours. Click Preview to see your fields again.".into(),
        );
    } else if form.reviewed.is_some() && draft["valid"] != true {
        form.reviewed = None;
        window.set_message("The map changed. Preview the region again.".into());
    }
    let ready = form.token.is_some() && form.reviewed.is_some() && draft["valid"] == true;
    window.set_ready(ready);
    window.set_removing(ready && form.reviewed.as_ref().is_some_and(Edit::is_clear));
}

fn corner(value: &Value) -> String {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|value| format_number(value.as_f64().unwrap()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn edit_fields(window: &CompileRegionWindow, saved: &Value, remove: bool) -> Result<Edit, String> {
    if window.get_selecting() {
        if remove {
            return Err("Choose Edit a box to remove a region.".into());
        }
        let active_slots = window
            .get_selected_boxes()
            .iter()
            .enumerate()
            .filter_map(|(i, selected)| selected.then_some(i + 1))
            .collect();
        return Ok(Edit {
            definition: None,
            slot: None,
            new_name: None,
            selection: Some(Selection {
                active_slots,
                enabled: window.get_set_enabled(),
            }),
        });
    }
    let definition = if remove { None } else { Some(fields(window)?) };
    if saved.is_null() && (remove || window.get_repair_legacy()) {
        return Ok(Edit {
            definition,
            slot: None,
            new_name: None,
            selection: None,
        });
    }
    let entries = saved
        .as_array()
        .ok_or("Clear the invalid saved regions before editing.")?;
    let index = usize::try_from(window.get_region_index()).map_err(|_| "Choose a region.")?;
    let (slot, new_name) = if index == 0 {
        if remove {
            return Err("Choose a saved region to remove.".into());
        }
        let name = window.get_new_name().to_string();
        if name.is_empty() && !entries.is_empty() {
            return Err("Enter a name for the new region.".into());
        }
        (None, (!name.is_empty()).then_some(name))
    } else {
        let slot = entries
            .get(index - 1)
            .and_then(|entry| entry["slot"].as_u64())
            .ok_or("The saved region is no longer available.")?;
        (Some(slot as usize), None)
    };
    Ok(Edit {
        definition,
        slot,
        new_name,
        selection: None,
    })
}

fn review(window: &CompileRegionWindow, state: &Value, form: &RefCell<Form>) -> Result<(), String> {
    let draft = &state["draft"];
    if draft["valid"] != true {
        return Err("No current draft to review.".into());
    }
    let token = draft["token"]
        .as_u64()
        .ok_or("The draft has no preview token.")?;
    let active_slots = draft["active_slots"].as_array();
    window.set_selecting(active_slots.is_some());
    let clear = draft["clear"] == true;
    let clear_all = clear && draft["slot"].is_null();
    let message = if let Some(slots) = active_slots {
        let saved = state["saved"]
            .as_array()
            .ok_or("No saved boxes to review.")?;
        let marked = saved
            .iter()
            .map(|entry| slots.contains(&entry["slot"]))
            .collect();
        let enabled = draft["enabled_after_apply"] == true;
        load_set(window, marked, enabled);
        if enabled {
            format!(
                "Apply set will build {}. Review the orange bounds.",
                count(slots.len(), "box", "boxes")
            )
        } else {
            "Apply set will keep the selection and switch builds to the full map.".into()
        }
    } else if clear_all {
        window.set_region_index(0);
        "Apply region will remove ALL saved compile regions and their metadata. Cancel keeps them."
            .into()
    } else {
        let region = if let Some(slot) = draft["slot"].as_u64() {
            let index = state["saved"]
                .as_array()
                .and_then(|entries| entries.iter().position(|entry| entry["slot"] == slot))
                .ok_or("The draft's saved region is no longer available.")?;
            load_choice(window, state, index + 1);
            saved_label(&state["saved"][index])
        } else {
            let name = draft["new_name"].as_str();
            window.set_region_index(0);
            window.set_new_name(name.unwrap_or_default().into());
            name.unwrap_or("Unnamed region").to_owned()
        };
        if clear {
            let effect = if let Some(boxes) = draft["scope_after_apply"]["boxes"].as_array() {
                format!(
                    "Builds will use {}.",
                    count(boxes.len(), "remaining box", "remaining boxes")
                )
            } else if draft["enabled_after_apply"] == true {
                "One box will stay in use.".into()
            } else {
                "Builds will use the full map.".into()
            };
            format!("Apply region will remove “{region}”. {effect}")
        } else {
            load(window, &draft["region"]);
            if window.get_region_enabled() {
                format!(
                    "Apply region will use “{region}” alone for builds. Review the orange bounds."
                )
            } else {
                format!("Apply region will save “{region}” and switch builds to the full map.")
            }
        }
    };
    let edit = if clear_all {
        Edit {
            definition: None,
            slot: None,
            new_name: None,
            selection: None,
        }
    } else {
        edit_fields(window, &state["saved"], clear)?
    };
    let mut form = form.borrow_mut();
    form.token = Some(token);
    form.reviewed = Some(edit);
    window.set_message(message.into());
    Ok(())
}

fn stage(window: &CompileRegionWindow, session: &mut Session, form: &RefCell<Form>, remove: bool) {
    reset_review(window, form);
    let snapshot = form.borrow().seen.clone().unwrap_or_default();
    let edit = edit_fields(window, &form.borrow().saved, remove);
    let result = edit.and_then(|edit| session.preview_compile_region(Actor::User, edit, &snapshot));
    match result {
        Ok(state) => {
            if let Err(error) = review(window, &state, form) {
                window.set_message(error.into());
            }
            update(window, &state, form);
        }
        Err(error) => {
            update(window, &session.compile_region_state(), form);
            window.set_message(error.into());
        }
    }
}

fn cancel_owned(session: &mut Session, form: &RefCell<Form>) {
    let mut form = form.borrow_mut();
    if let Some(token) = form.token.take()
        && session.compile_region_state()["draft"]["token"].as_u64() == Some(token)
    {
        session
            .cancel_compile_region(token)
            .expect("matching compile-region draft token");
    }
    form.reviewed = None;
}

fn callback(
    window: &slint::Weak<CompileRegionWindow>,
    document: &DocumentContinuation,
    body: impl FnOnce(CompileRegionWindow, &mut Session),
) {
    let Some(window) = window.upgrade() else {
        return;
    };
    let result = document.upgrade().and_then(|access| {
        access.with_session(|session| {
            body(window.clone_strong(), session);
            Ok(())
        })
    });
    if let Err(error) = result {
        window.set_message(error.into());
    }
}

impl Controller {
    pub fn new_with_access(
        access: &DocumentAccess,
        aspect: impl Fn() -> Option<f32> + 'static,
    ) -> Result<Self, slint::PlatformError> {
        let window = CompileRegionWindow::new()?;
        let form = Rc::new(RefCell::new(Form::default()));
        window.on_edited({
            let (window, form) = (window.as_weak(), form.clone());
            move || {
                if let Some(window) = window.upgrade() {
                    reset_review(&window, &form);
                }
            }
        });
        window.on_toggle_box({
            let (window, form) = (window.as_weak(), form.clone());
            move |index| {
                let Some(window) = window.upgrade() else {
                    return;
                };
                let marked = window.get_selected_boxes();
                if let Some(checked) = marked.row_data(index as usize) {
                    reset_review(&window, &form);
                    marked.set_row_data(index as usize, !checked);
                    update_count(&window);
                }
            }
        });
        window.on_choose_region({
            let (window, document, form) = (window.as_weak(), access.downgrade(), form.clone());
            move |index| {
                callback(&window, &document, |window, session| {
                    reset_review(&window, &form);
                    let state = session.compile_region_state();
                    let current = form.borrow().seen.as_deref() == state["snapshot"].as_str();
                    update(&window, &state, &form);
                    if !current
                        || index < 0
                        || index as usize > state["saved"].as_array().map_or(0, Vec::len)
                    {
                        load_choices(&window, &state);
                        window.set_message("Regions changed. Choose a region again.".into());
                        return;
                    }
                    load_choice(&window, &state, index as usize);
                    window.set_region_enabled(true);
                });
            }
        });
        window.on_use_bounds({
            let (window, document, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                callback(&window, &document, |window, session| {
                    reset_review(&window, &form);
                    let state = session.compile_region_state();
                    update(&window, &state, &form);
                    if let Some(error) = state["suggested_bounds"]["error"].as_str() {
                        window.set_message(error.into());
                        return;
                    }
                    load(&window, &state["suggested_bounds"]);
                });
            }
        });
        window.on_preview({
            let (window, document, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                callback(&window, &document, |window, session| {
                    stage(&window, session, &form, false);
                });
            }
        });
        window.on_preview_clear({
            let (window, document, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                callback(&window, &document, |window, session| {
                    stage(&window, session, &form, true);
                });
            }
        });
        window.on_review({
            let (window, document, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                callback(&window, &document, |window, session| {
                    reset_review(&window, &form);
                    let state = session.compile_region_state();
                    update(&window, &state, &form);
                    if let Err(error) = review(&window, &state, &form) {
                        window.set_message(error.into());
                    }
                    update(&window, &state, &form);
                });
            }
        });
        window.on_frame({
            let (window, document) = (window.as_weak(), access.downgrade());
            move || {
                callback(&window, &document, |window, session| {
                    let Some(aspect) = aspect() else {
                        return;
                    };
                    if let Err(error) = session.frame_compile_region(Actor::User, aspect) {
                        window.set_message(error.into());
                    }
                });
            }
        });
        window.on_apply({
            let (window, document, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                callback(&window, &document, |window, session| {
                    let state = session.compile_region_state();
                    update(&window, &state, &form);
                    if !window.get_ready() {
                        return;
                    }
                    let token = {
                        let current = form.borrow();
                        let (Some(token), Some(edit)) = (current.token, &current.reviewed) else {
                            return;
                        };
                        let remove = edit.is_clear();
                        if (!remove || edit.slot.is_some())
                            && edit_fields(&window, &current.saved, remove).as_ref().ok()
                                != Some(edit)
                        {
                            drop(current);
                            reset_review(&window, &form);
                            window.set_message("Fields changed. Preview the region again.".into());
                            return;
                        }
                        token
                    };
                    match session.apply_compile_region(Actor::User, token) {
                        Ok(state) => {
                            *form.borrow_mut() = Form::default();
                            window.set_message("Compile region settings applied.".into());
                            update(&window, &state, &form);
                        }
                        Err(error) => {
                            reset_review(&window, &form);
                            update(&window, &session.compile_region_state(), &form);
                            window.set_message(error.into());
                        }
                    }
                });
            }
        });
        window.on_cancel({
            let (window, document, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                callback(&window, &document, |_window, session| {
                    cancel_owned(session, &form);
                });
                if let Some(window) = window.upgrade() {
                    let _ = window.hide();
                }
            }
        });
        window.window().on_close_requested({
            let (window, document, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                callback(&window, &document, |_window, session| {
                    cancel_owned(session, &form);
                });
                slint::CloseRequestResponse::HideWindow
            }
        });
        Ok(Self { window, form })
    }

    pub fn show(&self, session: &Session) -> Result<(), slint::PlatformError> {
        self.form.borrow_mut().seen = None;
        self.window
            .set_message("Click Preview to see the region in the view.".into());
        update(&self.window, &session.compile_region_state(), &self.form);
        self.window.show_in_front()
    }

    pub fn refresh(&self, session: &Session) {
        if self.form.borrow().seen.as_ref() == Some(&session.compile_region_stamp()) {
            return;
        }
        update(&self.window, &session.compile_region_state(), &self.form);
    }
}
