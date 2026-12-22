use std::{cell::RefCell, rc::Rc};

use serde_json::Value;
use slint::{ComponentHandle, VecModel};

use crate::{
    DefaultRow, PreferencesWindow, PreviewPrefs,
    runtime::DocumentAccess,
    session::{Actor, Session},
};

pub struct Controller {
    window: PreferencesWindow,
    snapshot: Rc<RefCell<String>>,
}

fn enabled(value: &Value) -> slint::SharedString {
    match value.as_bool() {
        Some(true) => "On".into(),
        Some(false) => "Off".into(),
        None => "Unavailable".into(),
    }
}

fn surface(value: &Value) -> slint::SharedString {
    match value.as_str() {
        Some("textured") => "Textured",
        Some("flat") => "Flat shading",
        Some("wireframe") => "Wireframe",
        Some("lightmap_density") => "Lightmap density",
        Some("smoothing_groups") => "Smoothing groups",
        _ => "Unavailable",
    }
    .into()
}

fn refresh(window: &PreferencesWindow, session: &Session, snapshot: &RefCell<String>) {
    let state = session.preview_preferences_state();
    *snapshot.borrow_mut() = state["snapshot"].as_str().unwrap().into();
    let rows: Vec<_> = [
        ("surface", "Surface view"),
        ("tool_textures", "Tool textures"),
        ("surface_shading", "Directional surface shading"),
        ("selection_outlines", "Selection outlines"),
        ("selection_tint", "Selection tint"),
        ("entity_images", "Entity images"),
        ("authored_models", "Authored models"),
        ("sprite_resources", "Sprite resources"),
        ("entity_helpers", "Entity helpers"),
        ("selection_bounds", "Selection bounds"),
        ("entity_model_guides", "Entity model guides"),
        ("rope_preview", "Rope preview"),
        ("sky_preview", "2D sky preview"),
    ]
    .into_iter()
    .map(|(key, label)| DefaultRow {
        label: label.into(),
        current: if key == "surface" {
            surface(&state["current"][key])
        } else {
            enabled(&state["current"][key])
        },
        defaults: if key == "surface" {
            surface(&state["defaults"][key])
        } else {
            enabled(&state["defaults"][key])
        },
    })
    .collect();
    window
        .global::<PreviewPrefs>()
        .set_rows(Rc::new(VecModel::from(rows)).into());
    window.global::<PreviewPrefs>().set_defaults(
        if state["ready"] != true {
            "Saved defaults could not load."
        } else if state["stored"] == true {
            "Saved startup defaults"
        } else {
            "Factory defaults · no saved file"
        }
        .into(),
    );
    window.global::<PreviewPrefs>().set_storage(
        format!(
            "Saved in {}",
            state["path"].as_str().unwrap_or("unavailable")
        )
        .into(),
    );
    window.global::<PreviewPrefs>().set_status(
        state["error"]
            .as_str()
            .or(state["storage_error"].as_str())
            .unwrap_or_default()
            .into(),
    );
    window
        .global::<PreviewPrefs>()
        .set_ready(state["ready"] == true);
}

fn act(
    window: &PreferencesWindow,
    session: &mut Session,
    snapshot: &RefCell<String>,
    action: &str,
) {
    let result = session.change_preview_preferences(Actor::User, action, &snapshot.borrow());
    match result {
        Ok(state) if state["write_committed"] == true && state["ready"] != true => window.global::<PreviewPrefs>().set_message("Preview defaults were written but could not reload. Review the storage error before continuing.".into()),
        Ok(_) => window.global::<PreviewPrefs>().set_message(
            match action {
                "save" => "Current preview settings saved for future startups.",
                "apply" => "Saved preview settings applied to this session.",
                "reset" => "Factory defaults saved. Apply saved defaults to use them now.",
                _ => "Preview defaults reloaded. Current preview settings are unchanged.",
            }
            .into(),
        ),
        Err(error) => window.global::<PreviewPrefs>().set_message(error.into()),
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
                    window.global::<PreviewPrefs>().set_message(error.into());
                }
            }
        };
        window.global::<PreviewPrefs>().on_save(callback("save"));
        window.global::<PreviewPrefs>().on_apply(callback("apply"));
        window
            .global::<PreviewPrefs>()
            .on_reload(callback("reload"));
        window.global::<PreviewPrefs>().on_reset(callback("reset"));
        Self { window, snapshot }
    }

    pub fn refresh(&self, session: &Session) {
        refresh(&self.window, session, &self.snapshot);
    }

    pub fn open(&self, session: &Session) {
        self.window.global::<PreviewPrefs>().set_message("".into());
        self.refresh(session);
    }
}
