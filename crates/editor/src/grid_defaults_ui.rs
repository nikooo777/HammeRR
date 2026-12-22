use std::{cell::RefCell, rc::Rc};

use serde_json::Value;
use slint::{ComponentHandle, VecModel};

use crate::{
    AppWindow, DefaultRow, GridPrefs, PreferencesWindow,
    runtime::DocumentAccess,
    session::{Actor, Session},
};

pub fn refresh_status(app: &AppWindow, session: &Session) {
    app.set_grid_defaults_error(!session.grid_preferences_state()["error"].is_null());
}

pub struct Controller {
    window: PreferencesWindow,
    snapshot: Rc<RefCell<String>>,
}

fn rows(current: &Value, defaults: &Value) -> slint::ModelRc<DefaultRow> {
    let size = |value: &Value| match value["grid_size"].as_f64() {
        Some(size) => format!("{size} units").into(),
        None => "Unavailable".into(),
    };
    let switch = |value: &Value| match value.as_bool() {
        Some(true) => "On".into(),
        Some(false) => "Off".into(),
        None => "Unavailable".into(),
    };
    let row = |label: &str, current, defaults| DefaultRow {
        label: label.into(),
        current,
        defaults,
    };
    Rc::new(VecModel::from(vec![
        row("Grid size", size(current), size(defaults)),
        row(
            "Snap to grid",
            switch(&current["snap"]),
            switch(&defaults["snap"]),
        ),
        row(
            "Show grid",
            switch(&current["grid_visible"]),
            switch(&defaults["grid_visible"]),
        ),
    ]))
    .into()
}

fn refresh(window: &PreferencesWindow, session: &Session, snapshot: &RefCell<String>) {
    let state = session.grid_preferences_state();
    *snapshot.borrow_mut() = state["snapshot"].as_str().unwrap().into();
    window
        .global::<GridPrefs>()
        .set_rows(rows(&state["current"], &state["defaults"]));
    window.global::<GridPrefs>().set_defaults(
        if state["ready"] != true {
            "Saved defaults could not load."
        } else if state["stored"] == true {
            "Saved startup defaults"
        } else {
            "Factory defaults · no saved file"
        }
        .into(),
    );
    window.global::<GridPrefs>().set_storage(
        format!(
            "Saved in {}",
            state["path"].as_str().unwrap_or("unavailable")
        )
        .into(),
    );
    window.global::<GridPrefs>().set_status(
        state["error"]
            .as_str()
            .or(state["storage_error"].as_str())
            .unwrap_or_default()
            .into(),
    );
    window
        .global::<GridPrefs>()
        .set_ready(state["ready"] == true);
}

fn act(
    window: &PreferencesWindow,
    session: &mut Session,
    snapshot: &RefCell<String>,
    action: &str,
) {
    let result = session.change_grid_preferences(Actor::User, action, &snapshot.borrow());
    match result {
        Ok(state) if state["write_committed"]==true && state["ready"]!=true=>window.global::<GridPrefs>().set_message("Grid defaults were written but could not reload. Review the storage error before continuing.".into()),
        Ok(_) => window.global::<GridPrefs>().set_message(
            match action {
                "save" => "Current grid saved for future startups.",
                "apply" => "Saved grid applied. Workplane and brush depth are unchanged.",
                "reset" => "Factory defaults saved. Apply saved defaults to use them now.",
                _ => "Grid defaults reloaded. Current grid is unchanged.",
            }
            .into(),
        ),
        Err(error) => window.global::<GridPrefs>().set_message(error.into()),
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
                    window.global::<GridPrefs>().set_message(error.into());
                }
            }
        };
        window.global::<GridPrefs>().on_save(callback("save"));
        window.global::<GridPrefs>().on_apply(callback("apply"));
        window.global::<GridPrefs>().on_reload(callback("reload"));
        window.global::<GridPrefs>().on_reset(callback("reset"));
        Self { window, snapshot }
    }

    pub fn refresh(&self, session: &Session) {
        refresh(&self.window, session, &self.snapshot);
    }

    pub fn open(&self, session: &Session) {
        self.window.global::<GridPrefs>().set_message("".into());
        self.refresh(session);
    }
}
