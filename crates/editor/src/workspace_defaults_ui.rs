use std::{cell::RefCell, rc::Rc};

use editor_core::workspace_preferences::Layout;
use serde_json::Value;
use slint::{ComponentHandle, VecModel};

use crate::{
    AppWindow, DefaultRow, PreferencesWindow, WorkspacePrefs,
    runtime::DocumentAccess,
    session::{Actor, Session},
};

#[derive(Default)]
struct State {
    snapshot: String,
    layout_snapshot: String,
    loaded: Option<Layout>,
    preserve_fields: bool,
}

pub struct Controller {
    window: PreferencesWindow,
    state: Rc<RefCell<State>>,
}

pub fn adopt_layout(app: &AppWindow, layout: Layout) {
    app.set_workspace_dock_visible(layout.dock_visible);
    app.set_workspace_dock_width(i32::from(layout.dock_width));
    app.set_workspace_agent_visible(layout.agent_visible);
    app.set_workspace_agent_height(i32::from(layout.agent_height));
    app.set_workspace_tool_rail_visible(layout.tool_rail_visible);
    app.set_workspace_assets_visible(layout.assets_visible);
    app.set_workspace_assets_height(i32::from(layout.assets_height));
}

fn display_value(value: &Value) -> slint::SharedString {
    match value {
        Value::Bool(true) => "On".into(),
        Value::Bool(false) => "Off".into(),
        Value::Number(value) => format!("{value} px").into(),
        _ => "Unavailable".into(),
    }
}

fn refresh(
    window: &PreferencesWindow,
    app: &AppWindow,
    session: &Session,
    state: &RefCell<State>,
    reset_fields: bool,
) {
    let report = session.workspace_preferences_state();
    let layout_snapshot = report["layout_snapshot"].as_str().unwrap().to_owned();
    let pristine = state
        .borrow()
        .loaded
        .is_none_or(|loaded| layout(window).is_ok_and(|value| value == loaded));
    if reset_fields
        || (pristine
            && !window.global::<WorkspacePrefs>().get_editing_size()
            && !state.borrow().preserve_fields
            && state.borrow().layout_snapshot != layout_snapshot)
    {
        let layout = session.workspace_layout();
        window
            .global::<WorkspacePrefs>()
            .set_dock_visible(layout.dock_visible);
        window
            .global::<WorkspacePrefs>()
            .set_dock_width(i32::from(layout.dock_width));
        window
            .global::<WorkspacePrefs>()
            .set_agent_visible(layout.agent_visible);
        window
            .global::<WorkspacePrefs>()
            .set_agent_height(i32::from(layout.agent_height));
        window
            .global::<WorkspacePrefs>()
            .set_tool_rail_visible(layout.tool_rail_visible);
        window
            .global::<WorkspacePrefs>()
            .set_assets_visible(layout.assets_visible);
        window
            .global::<WorkspacePrefs>()
            .set_assets_height(i32::from(layout.assets_height));
        let mut state = state.borrow_mut();
        state.loaded = Some(layout);
        state.layout_snapshot = layout_snapshot.clone();
        state.preserve_fields = false;
    }
    {
        let mut state = state.borrow_mut();
        state.snapshot = report["snapshot"].as_str().unwrap().into();
    }
    let rows = [
        ("dock_visible", "Dock"),
        ("dock_width", "Preferred dock width"),
        ("agent_visible", "Agent feed"),
        ("agent_height", "Preferred Agent height"),
        ("assets_visible", "Asset panel"),
        ("assets_height", "Preferred asset height"),
        ("tool_rail_visible", "Tool rail"),
    ]
    .into_iter()
    .map(|(key, label)| DefaultRow {
        label: label.into(),
        current: display_value(&report["current"][key]),
        defaults: display_value(&report["defaults"][key]),
    })
    .collect::<Vec<_>>();
    window
        .global::<WorkspacePrefs>()
        .set_rows(Rc::new(VecModel::from(rows)).into());
    window.global::<WorkspacePrefs>().set_fit(
        format!(
            "The dock is {:.0} px wide and the Agent feed {:.0} px high now",
            app.get_workspace_dock_actual_width(),
            app.get_workspace_agent_actual_height(),
        )
        .into(),
    );
    window.global::<WorkspacePrefs>().set_defaults(
        if report["ready"] != true {
            "Saved defaults could not load. Live layout controls remain available."
        } else if report["stored"] == true {
            "Saved startup defaults"
        } else {
            "Factory defaults · no saved file"
        }
        .into(),
    );
    window.global::<WorkspacePrefs>().set_storage(
        format!(
            "Saved in {}",
            report["path"].as_str().unwrap_or("unavailable")
        )
        .into(),
    );
    let mut status = report["error"]
        .as_str()
        .or(report["storage_error"].as_str())
        .unwrap_or_default()
        .to_owned();
    if state.borrow().layout_snapshot != layout_snapshot {
        status.push_str(
            "The layout changed outside this page. Reload current layout to load it here.",
        );
    }
    window.global::<WorkspacePrefs>().set_status(status.into());
    window
        .global::<WorkspacePrefs>()
        .set_ready(report["ready"] == true);
}

fn layout(window: &PreferencesWindow) -> Result<Layout, String> {
    Ok(Layout {
        dock_visible: window.global::<WorkspacePrefs>().get_dock_visible(),
        dock_width: u16::try_from(window.global::<WorkspacePrefs>().get_dock_width())
            .map_err(|_| "Preferred dock width must be between 240 and 640 logical pixels")?,
        agent_visible: window.global::<WorkspacePrefs>().get_agent_visible(),
        agent_height: u16::try_from(window.global::<WorkspacePrefs>().get_agent_height())
            .map_err(|_| "Preferred Agent height must be between 96 and 480 logical pixels")?,
        tool_rail_visible: window.global::<WorkspacePrefs>().get_tool_rail_visible(),
        assets_visible: window.global::<WorkspacePrefs>().get_assets_visible(),
        assets_height: u16::try_from(window.global::<WorkspacePrefs>().get_assets_height())
            .map_err(|_| "Preferred asset height must be between 160 and 560 logical pixels")?,
    })
}

fn act(
    window: &PreferencesWindow,
    app: &AppWindow,
    session: &mut Session,
    state: &RefCell<State>,
    action: &str,
) {
    let result = if action == "layout" {
        layout(window).and_then(|layout| {
            session.set_workspace_layout(Actor::User, layout, &state.borrow().layout_snapshot)
        })
    } else {
        session.change_workspace_preferences(Actor::User, action, &state.borrow().snapshot)
    };
    let reset_fields = result.is_ok() && matches!(action, "layout" | "apply");
    match result {
        Ok(report) if report["write_committed"] == true && report["ready"] != true => {
            window.global::<WorkspacePrefs>().set_message("Workspace defaults were written but could not reload. Review the storage error before continuing.".into());
        }
        Ok(_) => window.global::<WorkspacePrefs>().set_message(
            match action {
                "layout" => "Layout applied. Saved defaults are unchanged.",
                "save" => "Applied layout saved for future document windows.",
                "apply" => "Saved workspace layout applied to this window.",
                "reset" => "Factory defaults saved. Apply saved defaults to use them now.",
                _ => "Workspace defaults reloaded. The current layout is unchanged.",
            }
            .into(),
        ),
        Err(error) => {
            state.borrow_mut().preserve_fields = true;
            window.global::<WorkspacePrefs>().set_message(error.into());
        }
    }
    refresh(window, app, session, state, reset_fields);
}

impl Controller {
    pub fn new(app: &AppWindow, window: &PreferencesWindow, access: &DocumentAccess) -> Self {
        let window = window.clone_strong();
        let state = Rc::new(RefCell::new(State::default()));
        let callback = |action: &'static str| {
            let (window, app, target, state) = (
                window.as_weak(),
                app.as_weak(),
                access.downgrade(),
                state.clone(),
            );
            move || {
                let (Some(window), Some(app)) = (window.upgrade(), app.upgrade()) else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        if action == "reload_layout" {
                            refresh(&window, &app, session, &state, true);
                            window
                                .global::<WorkspacePrefs>()
                                .set_message("Current layout loaded into the fields.".into());
                        } else {
                            act(&window, &app, session, &state, action);
                        }
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    window.global::<WorkspacePrefs>().set_message(error.into());
                }
            }
        };
        window
            .global::<WorkspacePrefs>()
            .on_apply_layout(callback("layout"));
        window
            .global::<WorkspacePrefs>()
            .on_reload_layout(callback("reload_layout"));
        window.global::<WorkspacePrefs>().on_save(callback("save"));
        window
            .global::<WorkspacePrefs>()
            .on_apply(callback("apply"));
        window
            .global::<WorkspacePrefs>()
            .on_reload(callback("reload"));
        window
            .global::<WorkspacePrefs>()
            .on_reset(callback("reset"));
        Self { window, state }
    }

    pub fn refresh(&self, app: &AppWindow, session: &Session) {
        refresh(&self.window, app, session, &self.state, false);
    }

    pub fn open(&self, app: &AppWindow, session: &Session) {
        self.window
            .global::<WorkspacePrefs>()
            .set_message("".into());
        refresh(&self.window, app, session, &self.state, true);
    }
}
