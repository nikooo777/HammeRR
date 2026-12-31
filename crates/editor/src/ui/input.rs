use super::*;

const MENU_DELAY: std::time::Duration = std::time::Duration::from_millis(50);

#[derive(Clone, Copy)]
pub(super) struct PaneCapture {
    pane: usize,
    buttons: u8,
    is_loose: bool,
}

impl PaneCapture {
    /// Slint stops sending the pointer to the view with the first released button.
    pub(super) fn is_loose(self) -> bool {
        self.is_loose
    }
}

#[derive(Clone, Copy)]
pub(super) struct PaneImage {
    pub camera: render::Camera,
    pub scene: render::SceneKey,
    pub size: (u32, u32),
    pub far_z: Option<f32>,
}

pub(super) fn release_pane_input(app: &AppWindow, ui: &mut Ui) {
    ui.viewport.release_all();
    ui.pane_capture = None;
    ui.brush_drag = None;
    ui.clip_drag = None;
    ui.object_cycle.cancel();
    ui.interaction = interaction::Interaction::default();
    ui.pick_release = false;
    app.set_viewport_capture_pane(-1);
    app.set_flying(false);
    pointer_lock::sync(app, false);
    pointer_lock::reset_keyboard(app);
}

pub(super) fn sync_view_panes(
    app: &AppWindow,
    ui: &mut Ui,
    session: &Session,
) -> Result<(), String> {
    let layout = session.view_layout();
    let active = session.active_view_pane();
    let resized = layout != ui.view_layout;
    let changed = layout != ui.view_layout || active != ui.active_view_pane;
    let camera_changed = changed || session.camera_serial() != ui.seen_camera;
    if camera_changed {
        release_pane_input(app, ui);
        ui.viewport.set_active_pane(active)?;
        ui.viewport.camera = session.camera();
        ui.seen_camera = session.camera_serial();
    }
    if changed {
        ui.viewport.redraw();
    }
    if resized {
        clear_view_frames(app, ui, "");
    }
    ui.view_layout = layout;
    ui.active_view_pane = active;
    ui.seen_view_layout = session.view_layout_serial();
    app.set_view_layout_index(match layout {
        session::view_layout::Layout::Single => 0,
        session::view_layout::Layout::TwoColumns => 1,
        session::view_layout::Layout::TwoRows => 2,
        session::view_layout::Layout::Quad => 3,
    });
    app.set_active_pane_index(active as i32);
    app.set_linked_orthographic(session.linked_orthographic_views());
    for index in 0..session::view_layout::MAX_PANES {
        let mut row = ui.view_panes.row_data(index).unwrap_or_default();
        let projection = session.view_pane_camera(index)?.projection.index() as i32;
        if changed && index >= layout.pane_count() {
            row.frame = slint::Image::default();
            row.error = SharedString::default();
            row.projection = projection;
            ui.view_panes.set_row_data(index, row);
        } else if row.projection != projection {
            row.projection = projection;
            ui.view_panes.set_row_data(index, row);
        }
    }
    if changed {
        let frame = ui.view_panes.row_data(active).unwrap_or_default().frame;
        app.set_frame(frame);
    }
    if camera_changed {
        refresh_spatial(app, session);
        refresh_spatial_fields(app, ui, session);
    }
    Ok(())
}

fn activate_view_pane(app: &AppWindow, ui: &SharedUi, pane: i32) -> Result<usize, String> {
    let pane = usize::try_from(pane).map_err(|_| "Unknown viewport pane")?;
    let mut ui = ui.borrow_mut();
    let shared = ui.session.clone();
    let mut session = lock(&shared);
    sync_view_panes(app, &mut ui, &session)?;
    if pane != session.active_view_pane() {
        if ui.pane_capture.is_some() {
            return Err("Finish the captured viewport gesture before changing panes".into());
        }
        session.publish_camera(ui.viewport.camera);
        session.activate_view_pane(Actor::User, pane, None)?;
        sync_view_panes(app, &mut ui, &session)?;
    }
    session.publish_camera(ui.viewport.camera);
    if session.camera_serial() != ui.seen_camera {
        sync_view_panes(app, &mut ui, &session)?;
    }
    Ok(pane)
}

fn pane_button_down(app: &AppWindow, ui: &SharedUi, pane: i32, button: i32) -> bool {
    let draft = ui.borrow().seen_spatial.filter(|source| {
        button == 0
            && (app.get_drawing_block() || app.get_docked_tool() == DockedTool::Polygon)
            && source.edited(app)
    });
    let result = activate_view_pane(app, ui, pane);
    let pane = match result {
        Ok(pane) => pane,
        Err(error) => {
            app.set_message(error.into());
            return false;
        }
    };
    if draft.is_some() && draft != ui.borrow().seen_spatial {
        return false;
    }
    if button == 0 && lock(&ui.borrow().session).model_animation_playing() {
        app.set_message("Pause the model animation before picking".into());
        return false;
    }
    if button == 0 && !pane_image_current(app, ui, pane) {
        app.set_message("Wait for this view to refresh before picking".into());
        return false;
    }
    let Some(bit) = u32::try_from(button)
        .ok()
        .filter(|button| *button < u8::BITS)
        .and_then(|button| 1_u8.checked_shl(button))
    else {
        return false;
    };
    let mut ui = ui.borrow_mut();
    let capture = ui.pane_capture.get_or_insert(PaneCapture {
        pane,
        buttons: 0,
        is_loose: false,
    });
    if capture.pane != pane {
        return false;
    }
    capture.buttons |= bit;
    capture.is_loose = false;
    app.set_viewport_capture_pane(pane as i32);
    true
}

fn may_grab_handle(app: &AppWindow, ui: &SharedUi, (x, y): (f32, f32)) -> bool {
    let unseen_selection = press_check::selection_is_new(ui);
    if !unseen_selection && ui.borrow().typed_property.is_none() {
        return true;
    }
    let pointer = Pointer {
        position: DVec2::new(f64::from(x), f64::from(y)),
        size: (
            app.get_viewport_width().round().max(1.0) as u32,
            app.get_viewport_height().round().max(1.0) as u32,
        ),
    };
    let handle = || {
        let ui = ui.borrow();
        let session = lock(&ui.session);
        session
            .pick_clip_handle(pointer)
            .or_else(|| session.pick_component_handle(pointer))
            .or_else(|| session.pick_transform_handle(pointer))
    };
    let grabbed = handle();
    if grabbed.is_none() {
        return true;
    }
    if unseen_selection {
        return !press_check::refuses_action(app, ui);
    }
    if !super::typed_property::settle(app, ui) {
        return false;
    }
    let stayed = handle() == grabbed;
    if !stayed {
        app.set_message("Your typed value moved the handle. Drag it from its new place.".into());
    }
    stayed
}

fn pane_image_current(app: &AppWindow, ui: &SharedUi, pane: usize) -> bool {
    let ui = ui.borrow();
    let Some(image) = ui.pane_images[pane] else {
        return false;
    };
    let session = lock(&ui.session);
    let Ok(far_z) = session.view_far_z(&image.camera) else {
        return false;
    };
    let scene = session.render_scene_key(session.view());
    app.get_viewport_pane_sizes().iter().any(|size| {
        usize::try_from(size.id).ok() == Some(pane)
            && image.camera == ui.viewport.camera
            && image.scene == scene
            && image.far_z == far_z
            && image.size
                == (
                    size.pixel_width.max(0) as u32,
                    size.pixel_height.max(0) as u32,
                )
    })
}

fn pane_pointer_current(app: &AppWindow, ui: &SharedUi, pane: i32) -> bool {
    let Ok(pane) = usize::try_from(pane) else {
        return false;
    };
    let mut ui = ui.borrow_mut();
    let shared = ui.session.clone();
    let session = lock(&shared);
    if let Err(error) = sync_view_panes(app, &mut ui, &session) {
        app.set_message(error.into());
        return false;
    }
    pane == ui.active_view_pane && ui.pane_capture.is_none_or(|capture| capture.pane == pane)
}

fn pane_button_up(app: &AppWindow, ui: &SharedUi, pane: i32, button: i32) -> bool {
    if !pane_pointer_current(app, ui, pane) {
        return false;
    }
    let Some(bit) = u32::try_from(button)
        .ok()
        .filter(|button| *button < u8::BITS)
        .and_then(|button| 1_u8.checked_shl(button))
    else {
        return false;
    };
    let mut ui = ui.borrow_mut();
    let Some(capture) = &mut ui.pane_capture else {
        return false;
    };
    if capture.buttons & bit == 0 {
        return false;
    }
    capture.buttons &= !bit;
    capture.is_loose = true;
    if capture.buttons == 0 {
        ui.pane_capture = None;
        app.set_viewport_capture_pane(-1);
    }
    true
}

fn pane_wheel(app: &AppWindow, ui: &SharedUi, pane: i32) -> bool {
    match activate_view_pane(app, ui, pane) {
        Ok(_) => true,
        Err(error) => {
            app.set_message(error.into());
            false
        }
    }
}

pub(super) fn clear_view_frames(app: &AppWindow, ui: &mut Ui, error: &str) {
    ui.pane_images.fill(None);
    for index in 0..session::view_layout::MAX_PANES {
        let mut row = ui.view_panes.row_data(index).unwrap_or_default();
        row.frame = slint::Image::default();
        row.error = error.into();
        ui.view_panes.set_row_data(index, row);
    }
    app.set_frame(slint::Image::default());
}

fn pane_aspects(app: &AppWindow, visible: usize) -> Result<[f32; 4], String> {
    let mut aspects = [1.0; session::view_layout::MAX_PANES];
    for size in app.get_viewport_pane_sizes().iter() {
        let index = usize::try_from(size.id).map_err(|_| "Unknown viewport pane")?;
        if index >= aspects.len() {
            return Err("Unknown viewport pane".into());
        }
        if index < visible {
            if size.pixel_width <= 0 || size.pixel_height <= 0 {
                return Err("Visible viewport has no size".into());
            }
            aspects[index] = size.pixel_width as f32 / size.pixel_height as f32;
        }
    }
    Ok(aspects)
}

pub(super) fn pane_projection(index: i32) -> Result<Projection, String> {
    match index {
        0 => Ok(Projection::Perspective),
        1 => Ok(Projection::Top),
        2 => Ok(Projection::Front),
        3 => Ok(Projection::Side),
        _ => Err("Unknown viewport projection".into()),
    }
}

pub(super) fn change_view_panes(
    app: &AppWindow,
    ui: &SharedUi,
    change: impl FnOnce(&mut Session) -> Result<serde_json::Value, String>,
) {
    let result = (|| {
        let mut ui = ui.borrow_mut();
        let shared = ui.session.clone();
        let mut session = lock(&shared);
        sync_view_panes(app, &mut ui, &session)?;
        if ui.pane_capture.is_some() {
            return Err("Finish the captured viewport gesture before changing views".into());
        }
        session.publish_camera(ui.viewport.camera);
        change(&mut session)?;
        sync_view_panes(app, &mut ui, &session)?;
        Ok::<(), String>(())
    })();
    if let Err(error) = result {
        app.set_message(error.into());
    }
}

pub(super) fn show_viewport_menu(app: &AppWindow, (x, y): (f32, f32)) {
    after_selection(app, move |app| app.invoke_show_viewport_menu(x, y));
}

pub(super) fn after_selection(app: &AppWindow, show: impl FnOnce(&AppWindow) + 'static) {
    let app = app.as_weak();
    slint::Timer::single_shot(MENU_DELAY, move || {
        if let Some(app) = app.upgrade() {
            show(&app);
        }
    });
}

pub(super) fn bind_view_panes(app: &AppWindow, ui: &SharedUi) {
    app.set_viewport_panes(ui.borrow().view_panes.clone().into());
    app.set_viewport_scale_factor(app.window().scale_factor());
    {
        let mut ui = ui.borrow_mut();
        let shared = ui.session.clone();
        if let Err(error) = sync_view_panes(app, &mut ui, &lock(&shared)) {
            app.set_message(error.into());
        }
    }
    app.on_view_layout_changed({
        let scope = admission::Callback::new(app, ui, &file_access(ui));
        move |index| {
            scope.input((), |app, ui| {
                change_view_panes(&app, &ui, |session| {
                    let layout = match index {
                        0 => session::view_layout::Layout::Single,
                        1 => session::view_layout::Layout::TwoColumns,
                        2 => session::view_layout::Layout::TwoRows,
                        3 => session::view_layout::Layout::Quad,
                        _ => return Err("Unknown viewport layout".into()),
                    };
                    session.update_view_layout(Actor::User, Some(layout), None, None)
                });
            });
        }
    });
    app.on_view_link_changed({
        let scope = admission::Callback::new(app, ui, &file_access(ui));
        move |linked| {
            scope.input((), |app, ui| {
                change_view_panes(&app, &ui, |session| {
                    session.update_view_layout(Actor::User, None, Some(linked), None)
                });
            });
        }
    });
    app.on_frame_all_views({
        let scope = admission::Callback::new(app, ui, &file_access(ui));
        move || {
            scope.input((), |app, ui| {
                change_view_panes(&app, &ui, |session| {
                    session.frame_all_views(
                        Actor::User,
                        pane_aspects(&app, session.view_layout().pane_count())?,
                        None,
                    )
                });
            });
        }
    });
    app.on_pane_projection_changed({
        let scope = admission::Callback::new(app, ui, &file_access(ui));
        move |pane, projection| {
            scope.input((), |app, ui| {
                if !pane_wheel(&app, &ui, pane) {
                    return;
                }
                change_view_panes(&app, &ui, |session| {
                    let pane = usize::try_from(pane).map_err(|_| "Unknown viewport pane")?;
                    session.set_view_pane_projection(
                        Actor::User,
                        pane,
                        pane_projection(projection)?,
                        None,
                    )
                });
            });
        }
    });
    app.on_pane_mouse_button({
        let scope = admission::Callback::new(app, ui, &file_access(ui));
        move |pane, button, down, x, y, control, alt| {
            scope.input((), |app, ui| {
                let accepted = if down {
                    pane_button_down(&app, &ui, pane, button)
                } else {
                    pane_button_up(&app, &ui, pane, button)
                };
                if accepted && down && button == 0 && !may_grab_handle(&app, &ui, (x, y)) {
                    pane_button_up(&app, &ui, pane, button);
                } else if accepted {
                    app.invoke_mouse_button(button, down, x, y, control, alt);
                } else if !down {
                    let misplaced = ui
                        .borrow()
                        .pane_capture
                        .is_some_and(|capture| usize::try_from(pane).ok() != Some(capture.pane));
                    if misplaced {
                        app.invoke_viewport_focus_lost();
                    }
                }
            });
        }
    });
    app.on_asset_dropped({
        let scope = admission::Callback::new(app, ui, &file_access(ui));
        move |pane, x, y| {
            scope.input((), |app, ui| {
                drop_asset(&app, &ui, pane, (x, y));
            });
        }
    });
    app.on_pane_mouse_moved({
        let scope = admission::Callback::new(app, ui, &file_access(ui));
        move |pane, x, y| {
            scope.input((), |app, ui| {
                if pane_pointer_current(&app, &ui, pane) {
                    app.invoke_mouse_moved(x, y);
                }
            });
        }
    });
    app.on_pane_wheel({
        let scope = admission::Callback::new(app, ui, &file_access(ui));
        move |pane, delta, x, y| {
            scope.input((), |app, ui| {
                if pane_wheel(&app, &ui, pane) {
                    app.invoke_wheel(delta, x, y);
                }
            });
        }
    });
    app.on_pane_focus_lost({
        let weak_app = app.as_weak();
        let weak_ui = Rc::downgrade(ui);
        move |pane| {
            let (Some(app), Some(ui)) = (weak_app.upgrade(), weak_ui.upgrade()) else {
                return;
            };
            if !pane_pointer_current(&app, &ui, pane) {
                return;
            }
            let captured = ui.borrow().pane_capture.is_some();
            if captured {
                app.invoke_viewport_focus_lost();
            } else {
                release_pane_input(&app, &mut ui.borrow_mut());
            }
        }
    });
}

fn drop_asset(app: &AppWindow, ui: &SharedUi, pane: i32, position: (f32, f32)) {
    let pane = match activate_view_pane(app, ui, pane) {
        Ok(pane) => pane,
        Err(error) => {
            app.set_message(error.into());
            return;
        }
    };
    if press_check::map_is_new(ui) || !pane_image_current(app, ui, pane) {
        let message = "This view changed just now. Check it, then drop it again.";
        app.global::<AssetShelf>().set_message(message.into());
        return;
    }
    let camera = ui.borrow().viewport.camera;
    let size = (app.get_viewport_width(), app.get_viewport_height());
    let pointer = viewport_pointer(position, size);
    let shared = session_of(ui);
    let dropped = asset_panel_ui::drop_into_view(app, &mut lock(&shared), camera, pointer);
    match dropped {
        Ok(false) => app.global::<AssetShelf>().set_message("".into()),
        Ok(true) => {
            open_paste_tool(app, ui);
            asset_panel_ui::drop_prefab(app, &mut lock(&shared), camera, pointer);
        }
        Err(error) => app.global::<AssetShelf>().set_message(error.into()),
    }
}

/// Edits the selection as the user and shows any error in the status bar.
pub(super) fn edit_selection(
    app: &AppWindow,
    ui: &SharedUi,
    label: impl Fn(usize) -> String,
    f: impl FnOnce(&mut map_core::Transaction, &[ObjectId]) -> Result<(), map_core::EditError>,
) {
    let shared = session_of(ui);
    let mut session = lock(&shared);
    let ids = session.selected_ids();
    if ids.is_empty() {
        app.set_message("Nothing selected".into());
        return;
    }
    if let Err(message) = session.edit(Actor::User, &label(ids.len()), |tx| f(tx, &ids)) {
        app.set_message(message.into());
    }
}

pub(super) fn cancel_surface_pick(app: &AppWindow, ui: &SharedUi) -> bool {
    let shared = session_of(ui);
    let camera = ui.borrow().viewport.camera;
    if lock(&shared).transform_pivot_pick_interactive(
        Actor::User,
        camera,
        (
            app.get_viewport_width().round().max(1.0) as u32,
            app.get_viewport_height().round().max(1.0) as u32,
        ),
    ) {
        return cancel_pivot_pick(app, &mut lock(&shared));
    }
    let mut session = lock(&shared);
    let path = session.linked_path();
    if !path["preview"]["handles"].is_null() {
        let result = if let Some(controller) = &ui.borrow().linked_path {
            controller.cancel_handles(&mut session)
        } else {
            Err("An agent is moving path points. Open Edit linked path… and click Review preview to take over.".into())
        };
        match result {
            Ok(()) => app.set_linked_path_handling(false),
            Err(error) => app.set_message(error.into()),
        }
        return true;
    }
    if !path["preview"]["picking"].is_null() {
        if path["preview"]["owner"] != Actor::User.label() {
            app.set_message(
                "Review the shared linked path before cancelling position picking.".into(),
            );
            return true;
        }
        let result = if let Some(controller) = &ui.borrow().linked_path {
            controller.cancel_pick(&mut session)
        } else {
            session
                .cancel_linked_path_pick(Actor::User, path["preview"]["token"].as_u64().unwrap())
                .map(|_| ())
        };
        match result {
            Ok(()) => app.set_surface_picking(false),
            Err(error) => app.set_message(error.into()),
        }
        return true;
    }
    let measurement_report = session.measurement_state();
    if !measurement_report["draft"]["picking"].is_null() {
        if measurement_report["draft"]["owner"] != Actor::User.label() {
            app.set_message(
                "An agent is picking a ruler point. Open Rulers and reference plane… to take over."
                    .into(),
            );
            return true;
        }
        let result = if let Some(controller) = &ui.borrow().measurements {
            controller.cancel_pick(&mut session)
        } else {
            session
                .cancel_measurement_pick(
                    Actor::User,
                    measurement_report["draft"]["token"].as_u64().unwrap(),
                )
                .map(|_| ())
        };
        match result {
            Ok(()) => app.set_surface_picking(false),
            Err(error) => app.set_message(error.into()),
        }
        return true;
    }
    let rope_report = session.get_rope_placement();
    if !rope_report["draft"]["picking_endpoint"].is_null() {
        if rope_report["draft"]["owner"] != Actor::User.label() {
            app.set_message("An agent is placing this rope. Open Place rope to take over.".into());
            return true;
        }
        let result = session
            .cancel_rope_placement_pick(
                Actor::User,
                rope_report["draft"]["token"].as_u64().unwrap(),
            )
            .map(|_| ());
        match result {
            Ok(()) => app.set_surface_picking(false),
            Err(error) => app.set_message(error.into()),
        }
        return true;
    }
    let entity_report = session.get_entity_placement();
    if entity_report["draft"]["picking"] == true {
        if entity_report["draft"]["owner"] != Actor::User.label() {
            app.set_message(
                "An agent is placing this entity. Open Place entity to take over.".into(),
            );
            return true;
        }
        let token = entity_report["draft"]["token"].as_u64().unwrap();
        let _ = session.cancel_entity_placement(Actor::User, token);
        app.set_surface_picking(false);
        return true;
    }
    let report = session.surface_placement();
    if report["picking"] != true {
        return false;
    }
    if let Some(controller) = &ui.borrow().placement {
        controller.cancel_pick(&mut session);
    } else {
        let _ = session.cancel_surface_placement(report["token"].as_u64().unwrap());
    }
    if let Some(token) = session.surface_placement()["token"].as_u64() {
        let _ = session.cancel_surface_placement(token);
    }
    app.set_surface_picking(false);
    true
}

pub(super) fn copy_clipboard_selection(app: &AppWindow, ui: &SharedUi, cut: bool) {
    let shared = session_of(ui);
    let Some(mut session) = inspector_session(app, &shared) else {
        return;
    };
    if session.face_mode()
        || session.component_picking().is_some()
        || !session.component_selection().is_empty()
    {
        app.set_message(
            "Switch to Objects and finish component editing before copying whole objects.".into(),
        );
        return;
    }
    let ids = session.selected_ids();
    let snapshot = session.clipboard_stamp();
    match session.capture_clipboard(Actor::User, &ids, &snapshot, cut, true) {
        Ok(_) => {}
        Err(error) => app.set_message(error.into()),
    }
}

pub(super) fn cancel_viewport_face_preview(app: &AppWindow, session: &mut Session) {
    let token = session.face_preview_token();
    if let Err(error) = session.cancel_owned_face_preview(Actor::User, token) {
        app.set_message(error.into());
    }
}

fn frontend_shortcut(
    app: &AppWindow,
    command: editor_core::shortcuts::Command,
) -> Result<(), String> {
    use editor_core::shortcuts::Command;
    match command {
        Command::NewMap => app.invoke_new_map(),
        Command::OpenMap => app.invoke_open_map(),
        Command::SaveMap => app.invoke_save_map(),
        Command::SaveMapAs => app.invoke_save_map_as(),
        Command::Copy => app.invoke_copy_objects(),
        Command::Cut => app.invoke_cut_objects(),
        Command::Paste => app.invoke_paste_objects(),
        _ => return Err("This shortcut has no native command adapter".into()),
    }
    Ok(())
}

fn run_shortcut(app: &AppWindow, ui: &SharedUi, command: editor_core::shortcuts::Command) {
    use editor_core::shortcuts::Command;
    if press_check::refuses_command(app, ui, command) {
        return;
    }
    let ready = if command == Command::DuplicateSelection {
        super::typed_property::settle_names(app, ui)
    } else {
        super::typed_property::settle(app, ui)
    };
    if !ready {
        return;
    }
    if command == Command::ClipMode {
        app.invoke_start_clip();
        return;
    }
    if command == Command::DrawBrush && !prepare_drawing(app, ui) {
        return;
    }
    if matches!(
        command,
        Command::DrawBrush
            | Command::SelectTool
            | Command::MoveTool
            | Command::RotateTool
            | Command::ScaleTool
    ) && !app.invoke_release_viewport_tool()
    {
        return;
    }
    let result = if command.is_frontend() {
        frontend_shortcut(app, command)
    } else {
        let aspect = app.get_viewport_width() / app.get_viewport_height().max(1.0);
        let shared = session_of(ui);
        let mut session = lock(&shared);
        let toggles_grid = matches!(command, Command::ShowGrid | Command::SnapToGrid);
        if toggles_grid && !apply_spatial(app, &mut ui.borrow_mut(), &mut session) {
            return;
        }
        let result = session.execute_editor_command(Actor::User, command, aspect);
        if toggles_grid || command == Command::DrawBrush {
            refresh_spatial_fields(app, &mut ui.borrow_mut(), &session);
            refresh_spatial(app, &session);
        }
        result.map(drop)
    };
    if let Err(error) = result {
        app.set_message(error.into());
    }
}

pub(super) fn synchronize_shortcut_input(app: &AppWindow, viewport: &mut Viewport) -> Option<bool> {
    let keyboard = pointer_lock::keyboard_frame(app);
    for identity in keyboard.released {
        viewport.release_camera(&identity);
    }
    viewport.shortcut_input.expire();
    if keyboard.cancel_prefix {
        viewport.shortcut_input.reset();
    }
    if keyboard.reset {
        viewport.clear_keyboard();
    }
    if !keyboard.focused || keyboard.composing || app.get_shortcut_input_blocked() {
        viewport.release_all();
        return None;
    }
    Some(keyboard.shift)
}

pub(super) fn route_shortcut_key(
    app: &AppWindow,
    ui: &SharedUi,
    key: shortcut_input::ViewportKey<'_>,
) -> bool {
    let native = pointer_lock::keyboard_event(app, key.down);
    let shared = session_of(ui);
    {
        let session = lock(&shared);
        if let Err(error) = sync_view_panes(app, &mut ui.borrow_mut(), &session) {
            app.set_message(error.into());
            return true;
        }
    }
    if synchronize_shortcut_input(app, &mut ui.borrow_mut().viewport).is_none() {
        let command = shortcut_input::command_while_typing(&lock(&shared), &key, native.as_ref());
        if let Some(command) = command.filter(|_| !app.get_palette_open()) {
            run_shortcut(app, ui, command);
            return true;
        }
        return false;
    }
    if !key.down {
        return false;
    }
    if key.text != key_text(Key::Escape) && press_check::follows_refused_click(ui, &key) {
        return true;
    }
    let session = lock(&shared);
    let routed = {
        let mut ui = ui.borrow_mut();
        ui.viewport.sync_shortcuts(session.shortcuts_stamp());
        shortcut_input::route_viewport_key(
            &mut ui.viewport.shortcut_input,
            &session,
            &key,
            native.as_ref(),
        )
    };
    match routed {
        Err(error) => {
            ui.borrow_mut().viewport.clear_keyboard();
            app.set_message(error.into());
            true
        }
        Ok(shortcut_input::Routed::Consumed) => true,
        Ok(shortcut_input::Routed::Camera { command, identity }) => {
            ui.borrow_mut().viewport.hold_camera(identity, command);
            true
        }
        Ok(shortcut_input::Routed::Command(command)) => {
            drop(session);
            run_shortcut(app, ui, command);
            true
        }
        Ok(shortcut_input::Routed::Unhandled) => {
            drop(session);
            !key.control
                && !key.alt
                && !key.meta
                && (!super::typed_property::settle(app, ui)
                    || command_key(app, ui, key.text, key.shift))
        }
    }
}

/// Keyboard commands; returns whether the key was handled.
pub(super) fn command_key(app: &AppWindow, ui: &SharedUi, text: &str, shift: bool) -> bool {
    let key = text.to_lowercase();
    let object_shortcut = [
        Key::UpArrow,
        Key::DownArrow,
        Key::LeftArrow,
        Key::RightArrow,
        Key::PageUp,
        Key::PageDown,
    ]
    .iter()
    .any(|value| key == key_text(*value));
    let components_active = {
        let shared = session_of(ui);
        let session = lock(&shared);
        session.component_picking().is_some() || !session.component_selection().is_empty()
    };
    let steps_back = key == key_text(Key::Backspace);
    if (object_shortcut || steps_back) && press_check::refuses_action(app, ui) {
        return true;
    }
    if object_shortcut && components_active {
        app.set_message("Use Reshape brushes or its move handles. Finish component editing before editing whole objects.".into());
        return true;
    }
    if steps_back && app.get_docked_tool() == DockedTool::Polygon {
        app.global::<crate::PolygonTool>().invoke_undo_corner();
        return true;
    }
    if steps_back && app.get_docked_tool() == DockedTool::Path {
        app.global::<crate::PathTool>().invoke_undo_point();
        return true;
    }
    if key == key_text(Key::Return) && app.invoke_apply_tool() {
        return true;
    }
    if key == key_text(Key::Escape) {
        if ui.borrow().object_cycle.active() {
            ui.borrow_mut().object_cycle.cancel();
            return true;
        }
        if cancel_surface_pick(app, ui) {
            return true;
        }
        if let Some(controller) = &ui.borrow().overlay_tool
            && controller.dragging()
        {
            controller.abort(&mut lock(&session_of(ui)));
            return true;
        }
        if let Some(controller) = &ui.borrow().terrain
            && controller.dragging()
        {
            controller.abort(&mut lock(&session_of(ui)));
            return true;
        }
        if app.get_docked_tool() != DockedTool::None && !ui.borrow().interaction.active() {
            app.invoke_cancel_tool();
            return true;
        }
        {
            let mut ui = ui.borrow_mut();
            let shared = ui.session.clone();
            let mut session = lock(&shared);
            if let Some(token) = session.clip_drag().map(|d| d.token) {
                let _ = session.cancel_clip_drag(token);
                ui.interaction.cancel(&mut session);
                refresh_clip(app, &session);
                return true;
            }
            if session.component_picking().is_some() || !session.component_selection().is_empty() {
                ui.interaction.cancel(&mut session);
                session.clear_component_edit();
                refresh_interaction(app, &session);
                return true;
            }
            if session.volume_preview().is_some() {
                session.clear_volume_selection();
                return true;
            }
            if ui.interaction.active()
                || session.transform_preview().is_some()
                || session.transform_drag().is_some()
                || session.area_preview().is_some()
                || session.paint_stroke().is_some()
            {
                ui.interaction.cancel(&mut session);
                session.cancel_transform_preview();
                session.cancel_area_selection();
                refresh_interaction(app, &session);
                return true;
            }
        }
        ui.borrow_mut().clip_drag = None;
        let cancelled = ui.borrow_mut().brush_drag.take().is_some();
        let shared = session_of(ui);
        let mut session = lock(&shared);
        if session.clip_tool() || session.clip_preview().is_some() {
            cancel_clip(app, &mut session);
            return true;
        }
        let gallery = session.get_entity_gallery();
        if let Some(token) = gallery["draft"]["token"].as_u64() {
            if gallery["draft"]["owner"] == Actor::User.label() {
                if let Err(error) = session.cancel_entity_gallery(Actor::User, token) {
                    app.set_message(error.into());
                }
            } else {
                app.set_message(
                    "Click Take over in Entity → Point-entity gallery… before cancelling these examples."
                        .into(),
                );
            }
            return true;
        }
        if session.primitive_preview().is_some() {
            session.clear_primitive_preview();
            return true;
        }
        if cancelled || session.block_preview().is_some() {
            session.cancel_block_preview();
            return true;
        }
        if session.spatial().draw_block {
            set_block_drawing(app, &mut session, false);
            return true;
        }
        if session.has_face_preview() {
            cancel_viewport_face_preview(app, &mut session);
        } else if session.face_mode() {
            drop(session.select_faces(&[], SelectMode::Replace));
        } else {
            drop(session.select(&[], SelectMode::Replace));
        }
        return true;
    }
    let camera = ui.borrow().viewport.camera;
    let (forward, right, normal) = if let Some((_, _, normal)) = camera.projection.axes() {
        let mut axis = DVec3::ZERO;
        axis[normal] = 1.0;
        (camera.up().as_dvec3(), camera.right().as_dvec3(), axis)
    } else {
        let (forward, right) = nudge_axes(camera.forward());
        (forward, right, DVec3::Z)
    };
    let direction = [
        (Key::UpArrow, forward),
        (Key::DownArrow, -forward),
        (Key::RightArrow, right),
        (Key::LeftArrow, -right),
        (Key::PageUp, normal),
        (Key::PageDown, -normal),
    ]
    .into_iter()
    .find(|(k, _)| key == key_text(*k))
    .map(|(_, d)| d);
    if let Some(direction) = direction {
        let grid = lock(&session_of(ui)).spatial().grid_size;
        let step = if shift { grid.min(1.0) } else { grid };
        edit_selection(
            app,
            ui,
            |n| format!("nudge {n} objects"),
            |tx, ids| edit::translate(tx, ids, direction * step, true),
        );
        return true;
    }
    false
}
