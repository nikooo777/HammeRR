use crate::present::Present;
use slint::ComponentHandle;

use crate::{
    AppWindow, PreferencesWindow, grid_defaults_ui, navigation_defaults_ui, pivot_defaults_ui,
    preview_defaults_ui, runtime::DocumentAccess, selection_defaults_ui, session::Session,
    shortcuts_ui, workspace_defaults_ui,
};

pub struct Preferences {
    pub window: PreferencesWindow,
    workspace: workspace_defaults_ui::Controller,
    preview: preview_defaults_ui::Controller,
    navigation: navigation_defaults_ui::Controller,
    grid: grid_defaults_ui::Controller,
    pivot: pivot_defaults_ui::Controller,
    selection: selection_defaults_ui::Controller,
    shortcuts: shortcuts_ui::Controller,
}

impl Preferences {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let window = PreferencesWindow::new()?;
        window.on_close_dialog({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    let _ = window.hide();
                }
            }
        });
        Ok(Self {
            workspace: workspace_defaults_ui::Controller::new(app, &window, access),
            preview: preview_defaults_ui::Controller::new(&window, access),
            navigation: navigation_defaults_ui::Controller::new(&window, access),
            grid: grid_defaults_ui::Controller::new(&window, access),
            pivot: pivot_defaults_ui::Controller::new(&window, access),
            selection: selection_defaults_ui::Controller::new(&window, access),
            shortcuts: shortcuts_ui::Controller::new(&window, access),
            window,
        })
    }

    pub fn refresh(&self, app: &AppWindow, session: &Session) {
        self.workspace.refresh(app, session);
        self.preview.refresh(session);
        self.navigation.refresh(session);
        self.grid.refresh(session);
        self.pivot.refresh(session);
        self.selection.refresh(session);
        self.shortcuts.refresh(session);
    }

    pub fn show(
        &self,
        app: &AppWindow,
        session: &Session,
        page: i32,
    ) -> Result<(), slint::PlatformError> {
        if self.window.window().is_visible() {
            self.refresh(app, session);
        } else {
            self.workspace.open(app, session);
            self.preview.open(session);
            self.navigation.open(session);
            self.grid.open(session);
            self.pivot.open(session);
            self.selection.open(session);
            self.shortcuts.open(session);
        }
        self.window.set_page(page);
        self.window.show_in_front()
    }
}
