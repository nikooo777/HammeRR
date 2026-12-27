use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct UiRetired;

pub(super) struct DocumentWindow {
    pub(super) document: runtime::DocumentId,
    pub(super) app: Option<AppWindow>,
    ui: Option<SharedUi>,
    frame_timer: Option<Rc<slint::Timer>>,
    focus: RefCell<editor_ui::DocumentFocus>,
    contents: Option<Rc<instance_contents::Controller>>,
    reference: Option<Rc<instance_reference::Controller>>,
    extraction: Option<Rc<instance_extraction::Controller>>,
    pub(super) retired: Option<Result<UiRetired, String>>,
}

pub(crate) fn hide_window(label: &str, window: &slint::Window, errors: &mut Vec<String>) {
    if let Err(error) = window.hide() {
        errors.push(format!("{label}: {error}"));
    }
}

struct RetirementView<'a> {
    app: Option<&'a AppWindow>,
    ui: Option<&'a SharedUi>,
    frame_timer: Option<&'a slint::Timer>,
    contents: Option<&'a instance_contents::Controller>,
    reference: Option<&'a instance_reference::Controller>,
    extraction: Option<&'a instance_extraction::Controller>,
}

impl RetirementView<'_> {
    fn stop_and_hide(&self) -> Vec<String> {
        if let Some(timer) = &self.frame_timer {
            timer.stop();
        }
        if let Some(controller) = &self.contents {
            controller.stop_timer();
        }
        if let Some(controller) = &self.reference {
            controller.stop_timer();
        }
        if let Some(controller) = &self.extraction {
            controller.stop_timer();
        }
        let mut errors = Vec::new();
        if let Some(ui) = &self.ui {
            match ui.try_borrow_mut() {
                Ok(mut ui) => {
                    if let Some(app) = self.app.filter(|app| app.get_workspace_active()) {
                        release_pane_input(app, &mut ui);
                        clear_view_frames(app, &mut ui, "");
                    } else {
                        ui.viewport.release_all();
                        ui.pane_capture = None;
                    }
                    ui.brush_drag = None;
                    ui.clip_drag = None;
                    ui.interaction = interaction::Interaction::default();
                    ui.object_cycle = object_picking::Gesture::default();
                    ui.pick_release = false;
                    ui.hide_children(&mut errors);
                }
                Err(error) => {
                    errors.push(format!("UI ownership is still borrowed: {error}"));
                    if let Ok(ui) = ui.try_borrow() {
                        ui.hide_children(&mut errors);
                    }
                }
            }
        }
        if let Some(controller) = &self.contents {
            controller.hide_window(&mut errors);
        }
        if let Some(controller) = &self.reference {
            controller.hide_window(&mut errors);
        }
        if let Some(controller) = &self.extraction {
            controller.hide_window(&mut errors);
        }
        if let Some(app) = &self.app {
            app.set_flying(false);
            app.set_viewport_capture_pane(-1);
            app.set_frame(slint::Image::default());
        }
        errors
    }
}

impl DocumentWindow {
    fn set_preview_activity(&self, active: bool) -> Result<(), String> {
        let ui = self
            .ui
            .as_ref()
            .ok_or("The document view has retired")?
            .try_borrow()
            .map_err(|_| "The document view is busy; retry switching tabs")?;
        if !active {
            if let Some(controller) = &ui.model
                && controller.window.window().is_visible()
            {
                controller.window.invoke_cancel();
            }
            if let Some(controller) = &ui.model_animation {
                controller
                    .window
                    .hide()
                    .map_err(|error| error.to_string())?;
            }
            ui.document_access.with_session(|session| {
                session.pause_model_animation();
                session.pause_material_playback();
                Ok(())
            })?;
        }
        ui.document_access.set_rope_presentation_active(active)?;
        ui.document_access.set_fog_presentation_active(active)?;
        if let Some(controller) = &ui.ropes {
            controller.set_active(active);
        }
        if let Some(controller) = &ui.fog {
            controller.set_active(active);
        }
        Ok(())
    }

    pub(super) fn can_deactivate(&self) -> Result<(), String> {
        let ui = self
            .ui
            .as_ref()
            .ok_or("The document view has retired")?
            .try_borrow()
            .map_err(|_| "The document view is busy; retry switching tabs")?;
        if ui.pane_capture.is_some() || ui.viewport.looking() {
            return Err("Finish or cancel the viewport gesture before switching tabs".into());
        }
        Ok(())
    }

    pub(super) fn settle_typed_value(&self, may_open_windows: bool) -> Result<(), String> {
        let (Some(app), Some(ui)) = (&self.app, &self.ui) else {
            return Ok(());
        };
        let settled = if may_open_windows {
            typed_property::settle(app, ui)
        } else {
            typed_property::settle_silently(app, ui)
        };
        if settled {
            return Ok(());
        }
        let title = lock(&session_of(ui)).title();
        Err(typed_property::unsettled(title.trim_end_matches(" *")))
    }

    pub(super) fn set_active(&self, active: bool) -> Result<(), String> {
        let app = self.app.as_ref().ok_or("The document view has retired")?;
        if app.get_workspace_active() == active {
            return self.set_preview_activity(active);
        }
        if !active {
            self.can_deactivate()?;
            let focus = editor_ui::capture_document_focus(app)?;
            *self.focus.borrow_mut() = focus;
            let mut ui = self
                .ui
                .as_ref()
                .ok_or("The document view has retired")?
                .try_borrow_mut()
                .map_err(|_| "The document view is busy; retry switching tabs")?;
            release_pane_input(app, &mut ui);
            if let Some(timer) = &self.frame_timer {
                timer.stop();
            }
        } else {
            let focus = self.focus.borrow().clone();
            editor_ui::restore_document_focus(app, &focus)?;
            if let Some(timer) = &self.frame_timer {
                timer.restart();
            }
        }
        self.set_preview_activity(active)?;
        app.set_workspace_active(active);
        app.global::<crate::DuePreview>().set_hidden(!active);
        Ok(())
    }

    pub(super) fn new(
        document: runtime::DocumentId,
        app: AppWindow,
        ui: SharedUi,
        frame_timer: slint::Timer,
        contents: Option<Rc<instance_contents::Controller>>,
        reference: Option<Rc<instance_reference::Controller>>,
        extraction: Option<Rc<instance_extraction::Controller>>,
    ) -> Self {
        let frame_timer = Rc::new(frame_timer);
        frame_timer.stop();
        Self {
            document,
            app: Some(app),
            ui: Some(ui),
            frame_timer: Some(frame_timer),
            focus: RefCell::default(),
            contents,
            reference,
            extraction,
            retired: None,
        }
    }

    pub(super) fn app(&self) -> &AppWindow {
        self.app.as_ref().expect("DocumentWindow is retired")
    }

    pub(super) fn follow_drafts(&self) {
        if let Some(ui) = &self.ui {
            draft_windows::follow(ui);
        }
    }

    pub(super) fn weak_ui(&self) -> WeakUi {
        Rc::downgrade(self.ui.as_ref().expect("DocumentWindow is retired"))
    }

    pub(super) fn finish(
        &mut self,
        primary: Result<(), Box<dyn std::error::Error>>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        match (primary, self.retire()) {
            (Ok(()), Ok(_)) => Ok(()),
            (Err(error), Ok(_)) => Err(error),
            (Ok(()), Err(error)) => Err(format!("UI retirement failed: {error}").into()),
            (Err(primary), Err(error)) => {
                Err(format!("{primary}; UI retirement failed: {error}").into())
            }
        }
    }

    pub(super) fn retire(&mut self) -> Result<UiRetired, String> {
        if let Some(result) = &self.retired {
            return result.clone();
        }
        if let Some(app) = &self.app {
            editor_ui::prepare_document_retirement(app);
        }
        let errors = RetirementView {
            app: self.app.as_ref(),
            ui: self.ui.as_ref(),
            frame_timer: self.frame_timer.as_deref(),
            contents: self.contents.as_deref(),
            reference: self.reference.as_deref(),
            extraction: self.extraction.as_deref(),
        }
        .stop_and_hide();
        self.frame_timer.take();
        self.contents.take();
        self.reference.take();
        self.extraction.take();
        self.ui.take();
        self.app.take();
        let result = if errors.is_empty() {
            Ok(UiRetired)
        } else {
            Err(errors.join("; "))
        };
        self.retired = Some(result.clone());
        result
    }
}

impl Drop for DocumentWindow {
    fn drop(&mut self) {
        if self.retired.is_none()
            && let Err(error) = self.retire()
        {
            eprintln!("UI retirement failed: {error}");
        }
    }
}

impl Ui {
    fn hide_children(&self, errors: &mut Vec<String>) {
        if let Some(pickers) = &self.property_pickers {
            pickers.hide_windows(errors);
        }
        if let Some(source) = &self.material_source {
            match source.try_borrow() {
                Ok(source) => {
                    if let Some(source) = source.as_ref() {
                        hide_window("Material Source", source.window.window(), errors);
                    }
                }
                Err(error) => errors.push(format!("Material Source is still borrowed: {error}")),
            }
        }
        macro_rules! hide_raw {
            ($($field:ident),+ $(,)?) => {
                $(if let Some(window) = &self.$field {
                    hide_window(stringify!($field), window.window(), errors);
                })+
            };
        }
        macro_rules! hide_controller {
            ($($field:ident),+ $(,)?) => {
                $(if let Some(controller) = &self.$field {
                    hide_window(stringify!($field), controller.window.window(), errors);
                })+
            };
        }
        if let Some(window) = &self.native_view {
            window.invoke_release_render();
        }
        hide_raw!(
            game_log_window,
            native_view,
            entity_window,
            player_current_window,
            connection_window,
            connection_batch_window,
            properties_window,
            report_window,
            statistics_window,
            pointfile_window,
            recovery_window,
            recent_maps_window,
            checks_window,
            context_window,
            rename_window,
            color_window,
            material_window,
        );
        hide_controller!(
            bulk_entities,
            bulk_rename,
            linked_path,
            model,
            model_browser,
            model_animation,
            sounds,
            particles,
            arrangement,
            entity_gallery,
            object_groups,
            layers,
            compile_region,
            fog,
            color_correction,
            reference_images,
            sky3d,
            working_region,
            cubemap,
            atlas,
            material_replace,
            ropes,
            saved_views,
            history,
            measurements,
            content_profiles,
            content_refresh,
            portable_map,
        );
        if let Some(preferences) = &self.preferences {
            hide_window("Preferences", preferences.window.window(), errors);
        }
        if let Some(comparison) = &self.external_comparison {
            comparison.retire(errors);
        }
        if let Some(graph) = &self.entity_graph {
            graph.hide_windows(errors);
        }
        if let Some(compile) = &self.compile_status {
            compile.hide_windows(errors);
        }
        if let Some(prefabs) = &self.prefabs {
            prefabs.hide_windows(errors);
        }
    }
}
