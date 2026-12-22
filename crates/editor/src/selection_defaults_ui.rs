use std::{cell::RefCell, rc::Rc};

use serde_json::Value;
use slint::{ComponentHandle, VecModel};

use crate::{
    DefaultRow, PreferencesWindow, SelectionPrefs, SelectionProfileRow,
    runtime::DocumentAccess,
    session::{Actor, Session, selection_preferences::ProfileAction},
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

fn mode_label(value: &Value) -> slint::SharedString {
    match value.as_str() {
        Some("groups") => "Groups".into(),
        Some("objects") => "Objects".into(),
        Some("solids") => "Solids".into(),
        _ => "Unavailable".into(),
    }
}

fn refresh(window: &PreferencesWindow, session: &Session, snapshot: &RefCell<String>) {
    let state = session.selection_profiles_state();
    *snapshot.borrow_mut() = state["snapshot"].as_str().unwrap().into();
    let mut rows = vec![DefaultRow {
        label: "Object selection".into(),
        current: mode_label(&state["current_mode"]),
        defaults: mode_label(&state["defaults_mode"]),
    }];
    rows.extend(
        [
            ("world_brushes", "World brushes"),
            ("brush_entities", "Brush entities"),
            ("point_entities", "Point entities & models"),
        ]
        .into_iter()
        .map(|(key, label)| DefaultRow {
            label: label.into(),
            current: enabled(&state["current"][key]),
            defaults: enabled(&state["defaults"][key]),
        }),
    );
    window
        .global::<SelectionPrefs>()
        .set_rows(Rc::new(VecModel::from(rows)).into());
    let profiles: Vec<_> = state["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|profile| SelectionProfileRow {
            id: profile["id"].as_str().unwrap().into(),
            name: profile["name"].as_str().unwrap().into(),
            filters: format!(
                "{} · World {} · brush entities {} · points {}",
                mode_label(&profile["mode"]),
                enabled(&profile["filters"]["world_brushes"]),
                enabled(&profile["filters"]["brush_entities"]),
                enabled(&profile["filters"]["point_entities"])
            )
            .into(),
        })
        .collect();
    if !profiles
        .iter()
        .any(|profile| profile.id == window.global::<SelectionPrefs>().get_selected_profile())
    {
        window
            .global::<SelectionPrefs>()
            .set_selected_profile("".into());
    }
    window
        .global::<SelectionPrefs>()
        .set_profiles(Rc::new(VecModel::from(profiles)).into());
    window.global::<SelectionPrefs>().set_defaults(
        if state["ready"] != true {
            "Saved defaults could not load."
        } else if state["stored"] == true {
            "Saved startup defaults"
        } else {
            "Factory defaults · no saved file"
        }
        .into(),
    );
    window.global::<SelectionPrefs>().set_storage(
        format!(
            "Saved in {}",
            state["path"].as_str().unwrap_or("unavailable")
        )
        .into(),
    );
    window.global::<SelectionPrefs>().set_status(
        state["error"]
            .as_str()
            .or(state["storage_error"].as_str())
            .unwrap_or_default()
            .into(),
    );
    window
        .global::<SelectionPrefs>()
        .set_ready(state["ready"] == true);
}

fn act(
    window: &PreferencesWindow,
    session: &mut Session,
    snapshot: &RefCell<String>,
    action: &str,
) {
    let result = session.change_selection_preferences(Actor::User, action, &snapshot.borrow());
    match result {
        Ok(state) if state["write_committed"] == true && state["ready"] != true => window.global::<SelectionPrefs>().set_message("Selection defaults were written but could not reload. Review the storage error before continuing.".into()),
        Ok(_) => window.global::<SelectionPrefs>().set_message(
            match action {
                "save" => "Current selection rules saved for future documents.",
                "apply" => "Saved selection rules applied to this document.",
                "reset" => "Factory defaults saved. Apply saved defaults to use them now.",
                _ => "Selection defaults reloaded. Current rules are unchanged.",
            }
            .into(),
        ),
        Err(error) => window.global::<SelectionPrefs>().set_message(error.into()),
    }
    refresh(window, session, snapshot);
}

fn profile_act(
    window: &PreferencesWindow,
    session: &mut Session,
    snapshot: &RefCell<String>,
    action: &str,
) {
    let id = window
        .global::<SelectionPrefs>()
        .get_selected_profile()
        .to_string();
    let name = window
        .global::<SelectionPrefs>()
        .get_profile_name()
        .to_string();
    let operation = match action {
        "save" => ProfileAction::Save { name },
        "replace" => ProfileAction::Replace { id },
        "apply" => ProfileAction::Apply { id },
        "rename" => ProfileAction::Rename { id, name },
        "delete" => ProfileAction::Delete { id },
        _ => unreachable!(),
    };
    match session.change_selection_profile(Actor::User, operation, &snapshot.borrow()) {
        Ok(state) => {
            if action != "delete" {
                window
                    .global::<SelectionPrefs>()
                    .set_selected_profile(state["profile_id"].as_str().unwrap().into());
            }
            window.global::<SelectionPrefs>().set_message(if state["write_committed"] == true && state["ready"] != true {
                "Selection profiles were written but could not reload. Review the storage error before continuing."
            } else if action == "apply" {
                "Selected profile applied to this document. Startup defaults are unchanged."
            } else {
                "Selection profiles saved. Current rules and startup defaults are unchanged."
            }.into());
        }
        Err(error) => window.global::<SelectionPrefs>().set_message(error.into()),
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
                    window.global::<SelectionPrefs>().set_message(error.into());
                }
            }
        };
        window.global::<SelectionPrefs>().on_save(callback("save"));
        window
            .global::<SelectionPrefs>()
            .on_apply(callback("apply"));
        window
            .global::<SelectionPrefs>()
            .on_reload(callback("reload"));
        window
            .global::<SelectionPrefs>()
            .on_reset(callback("reset"));
        let profile_callback = |action: &'static str| {
            let (window, target, snapshot) =
                (window.as_weak(), access.downgrade(), snapshot.clone());
            move || {
                let Some(window) = window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        profile_act(&window, session, &snapshot, action);
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    window.global::<SelectionPrefs>().set_message(error.into());
                }
            }
        };
        window
            .global::<SelectionPrefs>()
            .on_save_profile(profile_callback("save"));
        window
            .global::<SelectionPrefs>()
            .on_replace_profile(profile_callback("replace"));
        window
            .global::<SelectionPrefs>()
            .on_apply_profile(profile_callback("apply"));
        window
            .global::<SelectionPrefs>()
            .on_rename_profile(profile_callback("rename"));
        window
            .global::<SelectionPrefs>()
            .on_delete_profile(profile_callback("delete"));
        window.global::<SelectionPrefs>().on_choose_profile({
            let (window, target, snapshot) =
                (window.as_weak(), access.downgrade(), snapshot.clone());
            move |id| {
                let Some(window) = window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        let state = session.selection_profiles_state();
                        if state["ready"] != true {
                            return Err(
                                "Reload defaults before choosing a selection profile".into()
                            );
                        }
                        let profile = state["profiles"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|profile| profile["id"].as_str() == Some(id.as_str()))
                            .ok_or("Selection profile no longer exists; refresh the list")?;
                        window
                            .global::<SelectionPrefs>()
                            .set_selected_profile(id.clone());
                        window
                            .global::<SelectionPrefs>()
                            .set_profile_name(profile["name"].as_str().unwrap().into());
                        refresh(&window, session, &snapshot);
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    window.global::<SelectionPrefs>().set_message(error.into());
                }
            }
        });
        Self { window, snapshot }
    }

    pub fn refresh(&self, session: &Session) {
        refresh(&self.window, session, &self.snapshot);
    }

    pub fn open(&self, session: &Session) {
        self.window
            .global::<SelectionPrefs>()
            .set_message("".into());
        self.refresh(session);
    }
}
