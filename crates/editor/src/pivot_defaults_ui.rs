use std::{cell::RefCell, rc::Rc};

use serde_json::Value;
use slint::{ComponentHandle, VecModel};

use crate::{
    AppWindow, DefaultRow, PivotPrefs, PreferencesWindow,
    runtime::DocumentAccess,
    session::{Actor, Session, transform_pivot::AttachmentInfo},
};

pub fn refresh_status(app: &AppWindow, session: &Session) {
    app.set_pivot_defaults_error(session.pivot_preferences_error().is_some());
}

pub struct Controller {
    window: PreferencesWindow,
    snapshot: Rc<RefCell<String>>,
}

fn pivot(value: &Value) -> String {
    match value["mode"].as_str() {
        Some("selection_center") => "Selection center".into(),
        Some("world_origin") => "World origin".into(),
        Some("custom") => format!("Custom world point: {}", value["point"]),
        _ => "Unavailable".into(),
    }
}

pub(crate) fn attachment_summary(attachment: &AttachmentInfo) -> String {
    match attachment.kind {
        "origin" => format!("{} · Authored origin", attachment.object),
        "local" => format!("{} · Rigid local point", attachment.object),
        "vertex" => {
            let Some(reference) = &attachment.source else {
                return format!("{} · Vertex source unavailable", attachment.object);
            };
            let source = reference.report();
            match source["kind"].as_str() {
                Some("brush_corner") => {
                    let sides = source["sides"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(Value::to_string)
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        "{} · Brush corner · brush {} · faces {sides}",
                        attachment.object, source["solid"]
                    )
                }
                Some("terrain_vertex") => format!(
                    "{} · Terrain vertex · brush {} · face {} · row {}, column {}",
                    attachment.object,
                    source["solid"],
                    source["side"],
                    source["row"],
                    source["column"]
                ),
                Some("model_vertex") => format!(
                    "{} · Model vertex · part {} · triangle {} · vertex {}\n{} · body {} · skin {}",
                    attachment.object,
                    source["part"],
                    source["triangle"],
                    source["vertex"],
                    source["model"]
                        .as_str()
                        .unwrap_or("Model source unavailable"),
                    source["body"],
                    source["skin"]
                ),
                _ => format!("{} · Vertex source unavailable", attachment.object),
            }
        }
        _ => format!("{} · Unavailable attachment", attachment.object),
    }
}

fn refresh(window: &PreferencesWindow, session: &Session, snapshot: &RefCell<String>) {
    let state = session.pivot_preferences_state();
    *snapshot.borrow_mut() = state["snapshot"].as_str().unwrap().into();
    let attachment = session.transform_pivot_attachment_state();
    let current: slint::SharedString = if let Some(binding) = &attachment.attachment {
        let mut current = attachment_summary(binding);
        if let Some(point) = attachment.effective_pivot {
            current.push_str(&format!(
                "\nResolved · X {:.3} · Y {:.3} · Z {:.3}",
                point[0], point[1], point[2]
            ));
        }
        if let Some(error) = state["current_error"]
            .as_str()
            .or(attachment.error.as_deref())
        {
            current.push_str(&format!("\nUnavailable: {error}"));
            if binding.kind == "vertex" {
                current
                    .push_str("\nUse Attach vertex… in the Inspector to choose the source again.");
            }
        }
        current.into()
    } else {
        pivot(&state["current"]).into()
    };
    window.global::<PivotPrefs>().set_rows(
        Rc::new(VecModel::from(vec![DefaultRow {
            label: "Transform pivot".into(),
            current,
            defaults: if state["ready"] == true {
                pivot(&state["defaults"]).into()
            } else {
                "Unavailable".into()
            },
        }]))
        .into(),
    );
    window.global::<PivotPrefs>().set_defaults(
        if state["ready"] != true {
            "Saved defaults could not load."
        } else if state["stored"] == true {
            "Saved startup defaults"
        } else {
            "Factory defaults · no saved file"
        }
        .into(),
    );
    window.global::<PivotPrefs>().set_storage(
        format!(
            "Saved in {}",
            state["path"].as_str().unwrap_or("unavailable")
        )
        .into(),
    );
    window.global::<PivotPrefs>().set_status(
        state["error"]
            .as_str()
            .or(state["storage_error"].as_str())
            .unwrap_or_default()
            .into(),
    );
    window
        .global::<PivotPrefs>()
        .set_ready(state["ready"] == true);
    window
        .global::<PivotPrefs>()
        .set_can_save(state["ready"] == true && state["save_error"].is_null());
    window
        .global::<PivotPrefs>()
        .set_save_status(state["save_error"].as_str().unwrap_or("").into());
    window
        .global::<PivotPrefs>()
        .set_can_apply(state["ready"] == true && state["apply_error"].is_null());
    window
        .global::<PivotPrefs>()
        .set_apply_status(state["apply_error"].as_str().unwrap_or("").into());
}

fn act(
    window: &PreferencesWindow,
    session: &mut Session,
    snapshot: &RefCell<String>,
    action: &str,
) {
    let result = session.change_pivot_preferences(Actor::User, action, &snapshot.borrow());
    match result {
        Ok(state) if state["write_committed"]==true && state["ready"]!=true=>window.global::<PivotPrefs>().set_message("Transform pivot defaults were written but could not reload. Review the storage error before continuing.".into()),
        Ok(_) => window.global::<PivotPrefs>().set_message(
            match action {
                "save" => "Current pivot saved for future document startups.",
                "apply" => "Saved pivot applied to this document.",
                "reset" => "Factory defaults saved. Apply saved defaults to use them now.",
                _ => "Transform pivot defaults reloaded. Current pivot is unchanged.",
            }
            .into(),
        ),
        Err(error) => window.global::<PivotPrefs>().set_message(error.into()),
    }
    refresh(window, session, snapshot);
}

impl Controller {
    pub fn new(window: &PreferencesWindow, access: &DocumentAccess) -> Self {
        let window = window.clone_strong();
        let snapshot = Rc::new(RefCell::new(String::new()));
        let callback = |action: &'static str| {
            let (window, target, snapshot) =
                (window.as_weak(), access.downgrade(), snapshot.clone());
            move || {
                let Some(window) = window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        act(&window, session, &snapshot, action);
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    window.global::<PivotPrefs>().set_message(error.into());
                }
            }
        };
        window.global::<PivotPrefs>().on_save(callback("save"));
        window.global::<PivotPrefs>().on_apply(callback("apply"));
        window.global::<PivotPrefs>().on_reload(callback("reload"));
        window.global::<PivotPrefs>().on_reset(callback("reset"));
        Self { window, snapshot }
    }

    pub fn refresh(&self, session: &Session) {
        refresh(&self.window, session, &self.snapshot);
    }

    pub fn open(&self, session: &Session) {
        self.window.global::<PivotPrefs>().set_message("".into());
        self.refresh(session);
    }
}
