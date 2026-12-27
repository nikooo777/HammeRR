use super::inspection_text;
use crate::count::count;
use crate::present::Present;
use std::cell::RefCell;
use std::rc::Rc;

use editor_core::session::baked_prop_vertices::{Channel, Query};
use serde_json::Value;
use slint::ComponentHandle;

use super::{CompileWindow, DocumentAccess, Session, lock};
use crate::BakedPropVerticesWindow;

pub(super) struct Form {
    window: BakedPropVerticesWindow,
    state: Rc<RefCell<State>>,
}

#[derive(Default)]
struct State {
    observation: Option<Value>,
    report: Option<Value>,
    query: Query,
}

#[derive(Clone, Copy)]
enum Action {
    Refresh,
    Channel,
    Prop(i32),
    Section(i32),
    Page(&'static str, i32),
}

fn rows(page: &Value) -> &[Value] {
    page["rows"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn strings(values: impl Iterator<Item = String>) -> slint::ModelRc<slint::SharedString> {
    Rc::new(slint::VecModel::from(
        values.map(Into::into).collect::<Vec<_>>(),
    ))
    .into()
}

fn page_text(page: &Value) -> String {
    let number = |key: &str| page[key].as_u64().map(|value| value as usize);
    inspection_text::page_range(
        number("offset").unwrap_or_default(),
        number("returned").unwrap_or_default(),
        number("total"),
    )
}

fn clear(window: &BakedPropVerticesWindow, state: &RefCell<State>) {
    *state.borrow_mut() = State::default();
    window.set_prop_rows(slint::ModelRc::default());
    window.set_section_rows(slint::ModelRc::default());
    window.set_vertex_rows(slint::ModelRc::default());
    window.set_prop_page("".into());
    window.set_section_page("".into());
    window.set_vertex_page("".into());
    window.set_selected("".into());
    window.set_lightmap("".into());
    window.set_statistics("".into());
    window.set_channels("".into());
    window.set_can_frame(false);
    window.set_can_select_source(false);
    window.set_can_show_leaf_bounds(false);
    window.set_previous_props(false);
    window.set_next_props(false);
    window.set_previous_sections(false);
    window.set_next_sections(false);
    window.set_previous_vertices(false);
    window.set_next_vertices(false);
}

fn source_text(association: &Value, historical: bool, compact: bool) -> String {
    if association["status"] == "available" {
        let label = association[if compact { "label" } else { "description" }]
            .as_str()
            .unwrap_or("Unavailable");
        if compact {
            label.into()
        } else {
            format!(
                "{} {label}",
                if historical {
                    "At build time, placed by"
                } else {
                    "Placed by"
                }
            )
        }
    } else if compact {
        "Source unavailable".into()
    } else {
        format!(
            "Its source object is unknown: {}",
            association["reason"]
                .as_str()
                .unwrap_or("No captured metadata")
        )
    }
}

fn source_model(prop: &Value) -> &str {
    prop["ppl"]["source_model"]
        .as_str()
        .or_else(|| prop["model"].as_str())
        .unwrap_or("unknown model")
}

fn lightmap_text(report: &Value) -> String {
    let lightmap = &report["selected_prop"]["ppl"];
    if lightmap.is_null() {
        return String::new();
    }
    let (Some(width), Some(height), Some(levels), Some(path), Some(bytes), Some(hash), Some(note)) = (
        lightmap["width"].as_u64(),
        lightmap["height"].as_u64(),
        lightmap["mip_count"].as_u64(),
        lightmap["path"].as_str(),
        lightmap["bytes"].as_u64(),
        lightmap["sha256"].as_str(),
        report["preview_note"].as_str(),
    ) else {
        return "Prop lightmap details are incomplete. Refresh the build.".into();
    };
    let pair = match (
        lightmap["channel"].as_str(),
        lightmap["paired_ordinal"].as_u64(),
    ) {
        (Some(channel), Some(other)) => format!(
            " {} · paired with prop {other}",
            channel.to_ascii_uppercase()
        ),
        _ => String::new(),
    };
    format!(
        "PPL{pair} · {width}×{height} · {} · {path} · {} · SHA256 {hash}\n{note}",
        count(levels as usize, "mip level", "mip levels"),
        count(bytes as usize, "byte", "bytes")
    )
}

fn present(window: &BakedPropVerticesWindow, report: &Value) {
    window.set_can_frame(
        report["build"]["current"] == true
            && report["build"]["status"] == "current"
            && report["selected_prop"]["ordinal"].is_u64(),
    );
    window.set_can_select_source(
        report["build"]["current"] == true
            && report["build"]["status"] == "current"
            && report["selected_prop"]["ordinal"].is_u64()
            && report["selected_prop"]["source_association"]["status"] == "available",
    );
    window.set_can_show_leaf_bounds(window.get_can_frame());
    window.set_source_selection_label(
        if report["selected_prop"]["source_association"]["origin"]["kind"] == "instance" {
            "Select containing reference"
        } else {
            "Select source"
        }
        .into(),
    );
    window.set_build_state(inspection_text::build_note(&report["build"]).into());
    window.set_channels(
        report["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|channel| {
                format!(
                    "{} {}",
                    inspection_text::channel_name(&channel["channel"]),
                    if channel["available"] == true {
                        "baked"
                    } else {
                        "not baked"
                    }
                )
            })
            .collect::<Vec<_>>()
            .join(" · ")
            .into(),
    );
    window.set_prop_rows(strings(rows(&report["props"]).iter().map(|prop| {
        let model = source_model(prop);
        let label = match prop["status"].as_str() {
            Some("baked") => {
                let lighting = if prop["ppl"]["channel"] == "ldr" {
                    "VHV + LDR PPL"
                } else if prop["ppl"]["channel"] == "hdr" {
                    "VHV + HDR PPL"
                } else if prop["ppl"].is_object() {
                    "VHV + PPL"
                } else {
                    "VHV only"
                };
                match prop["vertex_count"].as_u64() {
                    Some(vertices) => format!(
                        "{lighting} · {model} · {}",
                        count(vertices as usize, "vertex", "vertices")
                    ),
                    None => format!("{lighting} · {model} · Vertex count unavailable"),
                }
            }
            Some("disabled_by_prop") => format!("Disabled · {model}"),
            _ => format!("No baked colors · {model}"),
        };
        format!(
            "{label} · at {} · {}",
            inspection_text::position(&prop["origin"]),
            source_text(
                &prop["source_association"],
                report["historical"] == true,
                true
            )
        )
    })));
    window.set_section_rows(strings(rows(&report["sections"]).iter().map(|section| {
        format!(
            "Part {} · detail level {} · {} vertices",
            section["index"], section["lod"], section["vertex_count"]
        )
    })));
    window.set_vertex_rows(strings(rows(&report["vertices"]).iter().map(|vertex| {
        let color = &vertex["rgba8"];
        format!(
            "{}    {}    {}    {}    {}    {}",
            vertex["index"], vertex["hardware_index"], color[0], color[1], color[2], color[3]
        )
    })));
    window.set_prop_page(page_text(&report["props"]).into());
    window.set_section_page(page_text(&report["sections"]).into());
    window.set_vertex_page(page_text(&report["vertices"]).into());
    window.set_previous_props(report["props"]["offset"].as_u64().is_some_and(|n| n > 0));
    window.set_next_props(report["props"]["next_offset"].is_u64());
    window.set_previous_sections(report["sections"]["offset"].as_u64().is_some_and(|n| n > 0));
    window.set_next_sections(report["sections"]["next_offset"].is_u64());
    window.set_previous_vertices(report["vertices"]["offset"].as_u64().is_some_and(|n| n > 0));
    window.set_next_vertices(report["vertices"]["next_offset"].is_u64());
    let selected = &report["selected"];
    let source = source_text(
        &report["selected_prop"]["source_association"],
        report["historical"] == true,
        false,
    );
    window.set_selected(if selected.is_object() {
        format!("{source}\nProp {} · {} · checksum {} · {} · section {} · LOD {}\n{} · {} bytes · SHA256 {}\nSource closure: {}",
            selected["ordinal"], source_model(&report["selected_prop"]), selected["checksum"], report["channel"].as_str().unwrap_or("?"), report["vertices"]["section"],
            report["vertices"]["lod"], selected["path"].as_str().unwrap_or("?"), selected["bytes"],
            selected["sha256"].as_str().unwrap_or("?"), report["bake"]["source_closure"].as_str().unwrap_or("unverifiable"))
    } else if report["selected_prop"].is_object(){source}else { String::new() }.into());
    window.set_lightmap(lightmap_text(report).into());
    let statistics = &report["statistics"];
    window.set_statistics(
        if statistics.is_object() {
            format!(
                "These {} vertices: darkest {} · average {} · brightest {}",
                statistics["count"],
                statistics["encoded_rgb8"]["minimum"],
                statistics["encoded_rgb8"]["mean"],
                statistics["encoded_rgb8"]["maximum"]
            )
        } else {
            String::new()
        }
        .into(),
    );
    window.set_diagnostics(
        [
            &report["diagnostics"],
            &report["build"]["diagnostics"],
            &report["bake"]["diagnostics"],
            &report["source_associations"]["diagnostics"],
            &report["build"]["render_context"]["diagnostics"],
        ]
        .into_iter()
        .flat_map(|value| value.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
        .into(),
    );
}

fn current(window: &BakedPropVerticesWindow, session: &Session, state: &RefCell<State>) -> bool {
    let observation = session.baked_prop_vertex_build_state();
    if state.borrow().report.is_some() && state.borrow().observation.as_ref() == Some(&observation)
    {
        return true;
    }
    clear(window, state);
    window.set_build_state(inspection_text::build_note(&observation).into());
    state.borrow_mut().observation = Some(observation);
    window.set_diagnostics("The map or build changed. Click Refresh, then choose a row.".into());
    false
}

fn present_leaf_bounds(window: &BakedPropVerticesWindow, session: &Session) {
    let guide = session.compiled_prop_leaf_bounds();
    window.set_can_clear_leaf_bounds(guide["requested"] == true);
    let text = if guide["requested"] != true {
        String::new()
    } else if guide["displayed"] == true {
        format!(
            "The purple boxes show the {1} visibility areas of prop {0}.",
            guide["prop"], guide["leaf_count"]
        )
    } else {
        format!(
            "The areas of prop {} are hidden because the map changed after the build.",
            guide["prop"]
        )
    };
    window.set_leaf_bounds_state(text.into());
}

fn inspect(
    window: &BakedPropVerticesWindow,
    session: &Session,
    state: &RefCell<State>,
    action: Action,
) {
    present_leaf_bounds(window, session);
    let mut query = if matches!(action, Action::Refresh) {
        Query::default()
    } else {
        if !current(window, session, state) {
            return;
        }
        state.borrow().query.clone()
    };
    query.prop_limit = usize::try_from(window.get_prop_limit()).unwrap_or(0);
    query.channel = if window.get_channel() == "HDR" {
        Channel::Hdr
    } else {
        Channel::Ldr
    };
    match action {
        Action::Refresh => {}
        Action::Channel => {
            query.vertex_offset = 0;
        }
        Action::Prop(index) | Action::Section(index) => {
            let key = if matches!(action, Action::Prop(_)) {
                "props"
            } else {
                "sections"
            };
            let index = usize::try_from(index).ok();
            let value = state
                .borrow()
                .report
                .as_ref()
                .and_then(|report| index.and_then(|i| rows(&report[key]).get(i)))
                .and_then(|row| row[if key == "props" { "ordinal" } else { "index" }].as_u64());
            let Some(value) = value else {
                window.set_diagnostics("Choose a current inspection row.".into());
                return;
            };
            if key == "props" {
                query.prop = u32::try_from(value).ok();
                query.section = None;
                query.section_offset = 0;
            } else {
                query.section = usize::try_from(value).ok();
            }
            query.vertex_offset = 0;
        }
        Action::Page(key, direction) => {
            let next = state
                .borrow()
                .report
                .as_ref()
                .and_then(|report| {
                    let page = &report[key];
                    if direction > 0 {
                        page["next_offset"].as_u64()
                    } else {
                        page["offset"]
                            .as_u64()
                            .filter(|n| *n > 0)
                            .map(|n| n.saturating_sub(page["limit"].as_u64().unwrap_or(0)))
                    }
                })
                .and_then(|n| usize::try_from(n).ok());
            let Some(offset) = next else {
                return;
            };
            match key {
                "props" => query.prop_offset = offset,
                "sections" => query.section_offset = offset,
                "vertices" => query.vertex_offset = offset,
                _ => return,
            }
        }
    }
    match session.inspect_baked_prop_vertices(&query) {
        Ok(inspection) => {
            query.build_token = inspection.report["build"]["token"]
                .as_str()
                .map(str::to_owned);
            if query.prop.is_none() {
                query.prop = inspection.report["selected"]["ordinal"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok());
            }
            if query.section.is_none() {
                query.section = inspection.report["vertices"]["section"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok());
            }
            present(window, &inspection.report);
            *state.borrow_mut() = State {
                observation: Some(session.baked_prop_vertex_build_state()),
                report: Some(inspection.report),
                query,
            };
        }
        Err(error) => {
            clear(window, state);
            let observation = session.baked_prop_vertex_build_state();
            window.set_build_state(inspection_text::build_note(&observation).into());
            state.borrow_mut().observation = Some(observation);
            window.set_diagnostics(error.into());
        }
    }
}

fn current_prop(
    window: &BakedPropVerticesWindow,
    session: &Session,
    state: &RefCell<State>,
) -> Result<(String, u32), String> {
    if !current(window, session, state) {
        return Err("Refresh the current prop inspection before acting".into());
    }
    let selection = {
        let state = state.borrow();
        let report = state
            .report
            .as_ref()
            .ok_or("Inspect compiled props first")?;
        let token = report["build"]["token"]
            .as_str()
            .ok_or("Refresh the retained build token")?
            .to_owned();
        let ordinal = report["selected_prop"]["ordinal"]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .ok_or("Choose a native prop row")?;
        (token, ordinal)
    };
    Ok(selection)
}

fn select_source(
    window: &BakedPropVerticesWindow,
    session: &mut Session,
    state: &RefCell<State>,
) -> Result<(), String> {
    let (token, ordinal) = current_prop(window, session, state)?;
    let selected =
        session.select_compiled_prop_source(crate::session::Actor::User, token, ordinal)?;
    window.set_diagnostics(
        format!(
            "Selected {} in Objects mode. Camera is unchanged.",
            selected["target"].as_str().unwrap_or("source")
        )
        .into(),
    );
    Ok(())
}

fn frame_prop(
    window: &BakedPropVerticesWindow,
    session: &mut Session,
    state: &RefCell<State>,
) -> Result<(), String> {
    let (token, ordinal) = current_prop(window, session, state)?;
    session.frame_compiled_prop_origin(
        crate::session::Actor::User,
        token,
        ordinal,
        window.get_aspect(),
    )?;
    window.set_diagnostics(format!("Framed native prop {ordinal} origin with a 16-unit half-extent. Selection is unchanged.").into());
    Ok(())
}

fn show_leaf_bounds(
    window: &BakedPropVerticesWindow,
    session: &mut Session,
    state: &RefCell<State>,
) -> Result<(), String> {
    let (token, ordinal) = current_prop(window, session, state)?;
    session.set_compiled_prop_leaf_bounds(
        crate::session::Actor::User,
        Some(token),
        Some(ordinal),
    )?;
    present_leaf_bounds(window, session);
    Ok(())
}

fn handler(
    window: &BakedPropVerticesWindow,
    access: &DocumentAccess,
    state: &Rc<RefCell<State>>,
    action: impl Fn(i32) -> Action + 'static,
) -> impl Fn(i32) + 'static {
    let (window, target, state) = (window.as_weak(), access.downgrade(), state.clone());
    move |index| {
        let Some(window) = window.upgrade() else {
            return;
        };
        let result = target.upgrade().and_then(|target| {
            target.with_shared(|shared| {
                inspect(&window, &lock(shared), &state, action(index));
                Ok(())
            })
        });
        if let Err(error) = result {
            clear(&window, &state);
            window.set_build_state("Build unavailable".into());
            window.set_diagnostics(error.into());
        }
    }
}

pub(super) fn bind(
    parent: &CompileWindow,
    access: &DocumentAccess,
) -> Result<Form, slint::PlatformError> {
    let window = BakedPropVerticesWindow::new()?;
    let state = Rc::new(RefCell::new(State::default()));
    parent.on_inspect_baked_prop_vertices({
        let (window, target, state, parent) = (
            window.as_weak(),
            access.downgrade(),
            state.clone(),
            parent.as_weak(),
        );
        move || {
            super::admitted(&parent, &target, |_, shared| {
                let Some(window) = window.upgrade() else {
                    return;
                };
                inspect(&window, &lock(shared), &state, Action::Refresh);
                let _ = window.show_in_front();
            });
        }
    });
    let refresh = handler(&window, access, &state, |_| Action::Refresh);
    window.on_refresh_inspection(move || refresh(0));
    let channel = handler(&window, access, &state, |_| Action::Channel);
    window.on_change_channel(move || channel(0));
    window.on_inspect_prop(handler(&window, access, &state, Action::Prop));
    window.on_inspect_section(handler(&window, access, &state, Action::Section));
    window.on_page_props(handler(&window, access, &state, |n| {
        Action::Page("props", n)
    }));
    window.on_page_sections(handler(&window, access, &state, |n| {
        Action::Page("sections", n)
    }));
    window.on_page_vertices(handler(&window, access, &state, |n| {
        Action::Page("vertices", n)
    }));
    window.on_frame_prop_origin({
        let (window, target, state) = (window.as_weak(), access.downgrade(), state.clone());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let result = target.upgrade().and_then(|target| {
                target.with_session(|session| frame_prop(&window, session, &state))
            });
            if let Err(error) = result {
                window.set_diagnostics(error.into());
            }
        }
    });
    window.on_select_source({
        let (window, target, state) = (window.as_weak(), access.downgrade(), state.clone());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let result = target.upgrade().and_then(|target| {
                target.with_session(|session| select_source(&window, session, &state))
            });
            if let Err(error) = result {
                window.set_can_select_source(false);
                window.set_diagnostics(error.into());
            }
        }
    });
    window.on_show_leaf_bounds({
        let (window, target, state) = (window.as_weak(), access.downgrade(), state.clone());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let result = target.upgrade().and_then(|target| {
                target.with_session(|session| show_leaf_bounds(&window, session, &state))
            });
            if let Err(error) = result {
                window.set_diagnostics(error.into());
            }
        }
    });
    window.on_clear_leaf_bounds({
        let (window, target) = (window.as_weak(), access.downgrade());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let result = target.upgrade().and_then(|target| {
                target.with_session(|session| {
                    session.set_compiled_prop_leaf_bounds(
                        crate::session::Actor::User,
                        None,
                        None,
                    )?;
                    present_leaf_bounds(&window, session);
                    Ok(())
                })
            });
            if let Err(error) = result {
                window.set_diagnostics(error.into());
            }
        }
    });
    window.on_close_dialog({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                let _ = window.hide();
            }
        }
    });
    Ok(Form { window, state })
}

impl Form {
    pub(super) fn set_aspect(&self, aspect: f32) {
        self.window.set_aspect(aspect);
    }

    pub(super) fn hide_window(&self, errors: &mut Vec<String>) {
        crate::ui::hide_window("Baked prop vertices", self.window.window(), errors);
    }

    pub(super) fn is_visible(&self) -> bool {
        self.window.window().is_visible()
    }

    pub(super) fn refresh(&self, session: &Session) {
        if !self.is_visible() {
            return;
        }
        present_leaf_bounds(&self.window, session);
        let changed = self.state.borrow().observation.as_ref()
            != Some(&session.baked_prop_vertex_build_state());
        if changed {
            current(&self.window, session, &self.state);
        }
    }
}
