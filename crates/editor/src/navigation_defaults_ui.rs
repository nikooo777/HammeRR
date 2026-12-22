use std::{cell::RefCell, rc::Rc};

use slint::{ComponentHandle, VecModel};

use crate::{
    AppWindow, DefaultRow, NavigationPrefs, PreferencesWindow,
    runtime::DocumentAccess,
    session::{Actor, Session},
};

pub struct Controller {
    window: PreferencesWindow,
    snapshot: Rc<RefCell<String>>,
}

pub fn refresh_speed(app: &AppWindow, session: &Session) {
    app.set_fly_speed(session.fly_speed().to_string().into());
    app.set_navigation_defaults_error(session.navigation_preferences_error().is_some());
}

pub fn bind_speed_with_access(app: &AppWindow, access: &DocumentAccess) {
    if let Err(error) = access.with_session(|session| {
        refresh_speed(app, session);
        Ok(())
    }) {
        app.set_message(error.into());
    }
    app.on_fly_speed_changed({
        let (app, target) = (app.as_weak(), access.downgrade());
        move || {
            let Some(app) = app.upgrade() else {
                return;
            };
            let result = target.upgrade().and_then(|access| {
                access.with_session(|session| {
                    let result = app
                        .get_fly_speed()
                        .parse::<f32>()
                        .map_err(|_| "Enter a valid fly speed".to_string())
                        .and_then(|speed| session.set_fly_speed(speed));
                    if let Err(error) = result {
                        app.set_message(error.into());
                    }
                    refresh_speed(&app, session);
                    Ok(())
                })
            });
            if let Err(error) = result {
                app.set_message(error.into());
            }
        }
    });
}

pub fn wheel_speed(
    session: &mut Session,
    projection: render::Projection,
    looking: bool,
    delta: f32,
) -> Result<bool, String> {
    if projection != render::Projection::Perspective || !looking {
        return Ok(false);
    }
    session.adjust_fly_speed(delta)?;
    Ok(true)
}

fn refresh(window: &PreferencesWindow, session: &Session, snapshot: &RefCell<String>) {
    let state = session.navigation_preferences_state();
    *snapshot.borrow_mut() = state["snapshot"].as_str().unwrap().into();
    window.global::<NavigationPrefs>().set_rows(
        Rc::new(VecModel::from(vec![DefaultRow {
            label: "Fly speed".into(),
            current: format!("{} units/s", session.fly_speed()).into(),
            defaults: state["defaults"]["fly_speed"].as_f64().map_or_else(
                || "Unavailable".into(),
                |speed| format!("{speed} units/s").into(),
            ),
        }]))
        .into(),
    );
    window.global::<NavigationPrefs>().set_defaults(
        if state["ready"] != true {
            "Saved defaults could not load."
        } else if state["stored"] == true {
            "Saved startup defaults"
        } else {
            "Factory defaults · no saved file"
        }
        .into(),
    );
    window.global::<NavigationPrefs>().set_storage(
        format!(
            "Saved in {}",
            state["path"].as_str().unwrap_or("unavailable")
        )
        .into(),
    );
    window.global::<NavigationPrefs>().set_status(
        state["error"]
            .as_str()
            .or(state["storage_error"].as_str())
            .unwrap_or_default()
            .into(),
    );
    window
        .global::<NavigationPrefs>()
        .set_ready(state["ready"] == true);
}

fn act(
    window: &PreferencesWindow,
    session: &mut Session,
    snapshot: &RefCell<String>,
    action: &str,
) {
    let result = session.change_navigation_preferences(Actor::User, action, &snapshot.borrow());
    match result {
        Ok(state) if state["write_committed"] == true && state["ready"] != true => window.global::<NavigationPrefs>().set_message("Navigation defaults were written but could not reload. Review the storage error before continuing.".into()),
        Ok(_) => window.global::<NavigationPrefs>().set_message(
            match action {
                "save" => "Current navigation settings saved for future startups.",
                "apply" => "Saved navigation settings applied to this session.",
                "reset" => "Factory defaults saved. Apply saved defaults to use them now.",
                _ => "Navigation defaults reloaded. Current navigation settings are unchanged.",
            }
            .into(),
        ),
        Err(error) => window.global::<NavigationPrefs>().set_message(error.into()),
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
                    window.global::<NavigationPrefs>().set_message(error.into());
                }
            }
        };
        window.global::<NavigationPrefs>().on_save(callback("save"));
        window
            .global::<NavigationPrefs>()
            .on_apply(callback("apply"));
        window
            .global::<NavigationPrefs>()
            .on_reload(callback("reload"));
        window
            .global::<NavigationPrefs>()
            .on_reset(callback("reset"));
        Self { window, snapshot }
    }

    pub fn refresh(&self, session: &Session) {
        refresh(&self.window, session, &self.snapshot);
    }

    pub fn open(&self, session: &Session) {
        self.window
            .global::<NavigationPrefs>()
            .set_message("".into());
        self.refresh(session);
    }
}
