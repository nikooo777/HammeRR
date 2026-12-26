use super::draft_windows::Follower;
use super::*;
use crate::present::Present;
use crate::runtime::{BackgroundSession, DocumentAccess, DocumentContinuation};
use std::cell::Cell;

use crate::InstanceReferenceWindow;
use compiler::instances::REPLACEMENT_KEYS;
use session::instance_collapse::Scope;
use session::instance_reference::Changes;

fn vector_fields(value: &str, parameterized: bool) -> [&str; 3] {
    let mut parts = value.split_whitespace();
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(x), Some(y), Some(z), None) => [x, y, z],
        _ if parameterized => [value, "", ""],
        _ => ["", "", ""],
    }
}

fn vector_text(x: SharedString, y: SharedString, z: SharedString) -> String {
    format!("{x} {y} {z}").trim_end().to_owned()
}

fn selected_collapse_scope(scope: &serde_json::Value) -> bool {
    matches!(
        scope.as_str(),
        Some("selected_references" | "selected_leading_references")
    )
}

fn collapse_scope_label(scope: &serde_json::Value) -> &'static str {
    if selected_collapse_scope(scope) {
        "Selected references"
    } else {
        "All visible references"
    }
}

fn collapse_summary(report: &serde_json::Value) -> String {
    let requested = collapse_scope_label(&report["scope"]);
    let heading =
        if report["preview_scope"].is_string() && report["preview_scope"] != report["scope"] {
            format!(
                "Previous preview: {} · Requested: {requested}",
                collapse_scope_label(&report["preview_scope"])
            )
        } else {
            requested.to_owned()
        };
    let stats = &report["stats"];
    if !stats.is_object() {
        return format!("{heading}\nPrepared content counts will appear here.");
    }
    let counts = [
        ("world_brushes", "World brushes"),
        ("detail_brushes", "Detail brushes"),
        ("terrain_patches", "Terrain patches"),
        ("brush_models", "Brush models"),
        ("region_excluded", "Excluded by child regions"),
        ("static_props", "Static props"),
        ("runtime_props", "Runtime props"),
        ("point_lights", "Point lights"),
        ("spot_lights", "Spot lights"),
        ("environment_lights", "Sun lights"),
        ("fog_controllers", "Fog controllers"),
    ]
    .into_iter()
    .chain(
        editor_core::session::instance_contents::HELPER_PREVIEWS
            .into_iter()
            .map(|(key, label, _, _)| (key, label)),
    )
    .filter_map(|(field, label)| {
        let count = stats[field].as_u64().unwrap_or_default();
        (count != 0).then(|| format!("{label}: {count}"))
    })
    .collect::<Vec<_>>();
    let counts = counts
        .chunks(3)
        .map(|row| row.join(" · "))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{heading} · {} helper occurrences · {} files · nesting depth {}\n{}\nChild source files stay unchanged.",
        stats["instances"].as_u64().unwrap_or_default(),
        stats["files"].as_u64().unwrap_or_default(),
        stats["max_expansion_depth"].as_u64().unwrap_or_default(),
        if counts.is_empty() {
            format!(
                "Editable objects: {}",
                report["objects"].as_array().map_or(0, Vec::len)
            )
        } else {
            counts
        },
    )
}

pub(super) struct Controller {
    window: InstanceReferenceWindow,
    target: DocumentContinuation,
    token: Cell<Option<u64>>,
    generation: Cell<u64>,
    edits: Cell<u64>,
    picker: Cell<u64>,
    editing: Cell<bool>,
    values: RefCell<[String; 3]>,
    timer: slint::Timer,
}

impl Controller {
    pub(super) fn stop_timer(&self) {
        self.timer.stop();
    }

    pub(super) fn hide_window(&self, errors: &mut Vec<String>) {
        super::hide_window("Instance reference", self.window.window(), errors);
    }

    fn with_shared<R>(
        &self,
        report_error: bool,
        body: impl FnOnce(&SharedSession) -> R,
    ) -> Option<R> {
        match self
            .target
            .upgrade()
            .and_then(|access| access.with_shared(|shared| Ok(body(shared))))
        {
            Ok(result) => Some(result),
            Err(error) => {
                if report_error {
                    self.window.set_message(error.into());
                }
                None
            }
        }
    }

    pub(super) fn follower(self: &Rc<Self>) -> Follower {
        let controller = Rc::downgrade(self);
        let refresh = Rc::new(move || {
            if let Some(controller) = controller.upgrade() {
                controller.tick();
            }
        });
        Follower::new(
            &self.window,
            &["instance_reference", "instance_collapse"],
            refresh,
        )
    }

    fn tick(&self) {
        if self.window.window().is_visible() {
            self.with_shared(false, |shared| self.refresh_admitted(shared));
        }
    }

    fn present(&self, report: &serde_json::Value) {
        self.window.set_collapse_active(false);
        let previous_token = self.token.replace(report["token"].as_u64());
        let replacements = REPLACEMENT_KEYS.map(|key| {
            SharedString::from(report["replacements"][key].as_str().unwrap_or_default())
        });
        let used = replacements
            .iter()
            .filter(|value| !value.trim().is_empty())
            .count();
        self.window
            .set_parameter_summary(crate::count::count(used, "slot in use", "slots in use").into());
        if previous_token != self.token.get() {
            self.window.set_parameters_open(used > 0);
        }
        let rows = self.window.get_replacements();
        if rows.row_count() != replacements.len() {
            self.window
                .set_replacements(ModelRc::new(VecModel::from(Vec::from(replacements))));
        } else {
            for (index, value) in replacements.into_iter().enumerate() {
                if rows.row_data(index).as_ref() != Some(&value) {
                    rows.set_row_data(index, value);
                }
            }
        }
        let owned = report["owner"].as_str() == Some(Actor::User.label());
        self.window.set_owned(owned);
        self.window
            .set_shared_form(self.token.get().is_some() && !owned);
        self.window.set_edit_mode(report["mode"] == "edit");
        self.window.set_ready(report["valid"] == true);
        let file_parameterized = report["file_parameterized"] == true;
        let origin_parameterized = report["origin_parameterized"] == true;
        let angles_parameterized = report["angles_parameterized"] == true;
        self.window.set_can_collapse(
            owned
                && report["mode"] == "edit"
                && report["valid"] == true
                && !file_parameterized
                && !origin_parameterized
                && !angles_parameterized
                && report["modified"] != true,
        );
        self.window.set_source(
            format!(
                "Parent: {}\nRelative to: {}{}",
                report["source"]
                    .as_str()
                    .unwrap_or("Unsaved parent — save it first"),
                report["directory"].as_str().unwrap_or("Unavailable"),
                report["entity"]
                    .as_str()
                    .map(|entity| format!("\nEditing reference: {entity}"))
                    .unwrap_or_default(),
            )
            .into(),
        );
        let next: [String; 3] = std::array::from_fn(|index| {
            report[["file", "origin", "angles"][index]]
                .as_str()
                .unwrap_or("")
                .into()
        });
        let previous = self.values.borrow();
        if next[0] != previous[0] || self.window.get_file().as_str() != next[0] {
            self.window.set_file(next[0].clone().into());
        }
        if next[1] != previous[1] && !self.editing.get() {
            let [x, y, z] = vector_fields(&next[1], origin_parameterized);
            self.window.set_origin_x(x.into());
            self.window.set_origin_y(y.into());
            self.window.set_origin_z(z.into());
        }
        if next[2] != previous[2] && !self.editing.get() {
            let [pitch, yaw, roll] = vector_fields(&next[2], angles_parameterized);
            self.window.set_pitch(pitch.into());
            self.window.set_yaw(yaw.into());
            self.window.set_roll(roll.into());
        }
        drop(previous);
        self.values.replace(next);
        self.window.set_raw_origin(
            if !origin_parameterized && report["origin_components"].is_null() {
                report["origin"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .unwrap_or("(blank)")
                    .into()
            } else {
                "".into()
            },
        );
        self.window.set_raw_angles(
            if !angles_parameterized && report["angle_components"].is_null() {
                report["angles"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .unwrap_or("(blank)")
                    .into()
            } else {
                "".into()
            },
        );
        let status = report["error"]
            .as_str()
            .or_else(|| report["presence_error"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let mut status = if file_parameterized {
                    "The containing map checks the file after resolving its parameters.".to_owned()
                } else if report["presence_checked"] == true {
                    format!(
                        "File present · {} bytes · Contents unchecked",
                        report["bytes"]
                    )
                } else {
                    "Create or Apply will check that the file exists.".into()
                };
                if origin_parameterized || angles_parameterized {
                    status.push_str(" The containing map resolves the position and rotation.");
                }
                status
            });
        self.window.set_status(
            if owned {
                status
            } else {
                format!(
                    "Shared form owned by {} · {status}",
                    report["owner"].as_str().unwrap_or("another client")
                )
            }
            .into(),
        );
    }

    fn refresh_admitted(&self, shared: &SharedSession) {
        let mut session = lock(shared);
        let collapse = session.get_instance_collapse();
        if collapse["token"].is_number() {
            self.token.set(collapse["token"].as_u64());
            self.window.set_collapse_active(true);
            let owned = collapse["owner"].as_str() == Some(Actor::User.label());
            self.window.set_owned(owned);
            self.window.set_shared_form(!owned);
            self.window.set_ready(collapse["ready"] == true);
            self.window
                .set_collapse_scope(if selected_collapse_scope(&collapse["scope"]) {
                    1
                } else {
                    0
                });
            self.window.set_source(
                format!(
                    "Parent: {}",
                    collapse["source"].as_str().unwrap_or("Unavailable")
                )
                .into(),
            );
            self.window.set_status(
                collapse["error"]
                    .as_str()
                    .unwrap_or(collapse["status"].as_str().unwrap_or("Unavailable"))
                    .into(),
            );
            let mut details = collapse_summary(&collapse);
            if let Some(roots) = collapse["removed"].as_array() {
                let roots = roots
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                details.push_str(&format!("\nReviewed roots: {roots}"));
            }
            for (field, label) in [("face_provenance", "Face"), ("entity_provenance", "Entity")] {
                if let Some(rows) = collapse[field].as_array() {
                    for row in rows {
                        let id = if field == "face_provenance" {
                            row["side"].to_string()
                        } else {
                            row["entity"].as_str().unwrap_or_default().to_owned()
                        };
                        if let Some(route) = row["occurrence_label"].as_str() {
                            details.push_str(&format!("\n{label} {id}: {route}"));
                        }
                    }
                }
            }
            if let Some(error) = collapse["provenance_error"].as_str() {
                details.push_str(&format!("\n{error}"));
            }
            self.window.set_contents(details.into());
            return;
        }
        if self.window.get_collapse_active() {
            self.window.set_collapse_active(false);
            self.token.set(None);
            let _ = self.window.hide();
        }
        let report = session.get_instance_reference();
        self.present(&report);
        let summary = session
            .inspect_instance_contents(0, 1)
            .ok()
            .and_then(|report| report["summary"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "Instance contents unavailable".into());
        let order = collapse["visible_root_order"]
            .as_array()
            .map(|roots| {
                roots
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        self.window.set_contents(
            format!(
                "{summary}\nVisible root references: {order}{}",
                if collapse["visible_root_order_truncated"] == true {
                    " … (reference limit exceeded)"
                } else {
                    ""
                }
            )
            .into(),
        );
    }

    fn result(&self, result: Result<serde_json::Value, String>) {
        match result {
            Ok(report) => {
                self.window.set_message("".into());
                self.present(&report);
            }
            Err(error) => self.window.set_message(error.into()),
        }
    }

    fn open_admitted(&self, shared: &SharedSession, entity: Option<u32>) {
        if lock(shared).get_instance_collapse()["token"].is_number() {
            self.refresh_admitted(shared);
            let _ = self.window.show_in_front();
            return;
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        self.edits.set(self.edits.get().wrapping_add(1));
        self.reset_fields();
        let result = lock(shared).begin_instance_reference(Actor::User, entity);
        self.result(result);
        self.refresh_admitted(shared);
        let _ = self.window.show_in_front();
    }

    fn reset_fields(&self) {
        self.values.replace(std::array::from_fn(|_| String::new()));
        self.window.set_origin_x("".into());
        self.window.set_origin_y("".into());
        self.window.set_origin_z("".into());
        self.window.set_pitch("".into());
        self.window.set_yaw("".into());
        self.window.set_roll("".into());
    }

    fn edited(&self, field: i32) {
        let mut changes = Changes::default();
        match field {
            0 => changes.file = Some(self.window.get_file().into()),
            1 => {
                changes.origin = Some(vector_text(
                    self.window.get_origin_x(),
                    self.window.get_origin_y(),
                    self.window.get_origin_z(),
                ))
            }
            2 => {
                changes.angles = Some(vector_text(
                    self.window.get_pitch(),
                    self.window.get_yaw(),
                    self.window.get_roll(),
                ))
            }
            _ => return,
        }
        self.update(changes);
    }

    fn update(&self, changes: Changes) {
        self.with_shared(true, |shared| {
            self.edits.set(self.edits.get().wrapping_add(1));
            let Some(token) = self.token.get() else {
                return;
            };
            let result = lock(shared).update_instance_reference(Actor::User, token, changes);
            match result {
                Ok(report) => {
                    self.editing.set(true);
                    self.result(Ok(report));
                    self.editing.set(false);
                }
                Err(error) => {
                    self.reset_fields();
                    let report = lock(shared).get_instance_reference();
                    self.present(&report);
                    self.window.set_message(
                        format!("{error}; rejected inputs were restored to the shared form").into(),
                    );
                }
            }
        });
    }

    fn complete_file(&self, token: u64, generation: u64, edits: u64, picker: u64, path: &Path) {
        if self.token.get() != Some(token)
            || self.generation.get() != generation
            || self.edits.get() != edits
            || self.picker.get() != picker
            || !self.window.window().is_visible()
        {
            self.window
                .set_message("File selection expired; Browse again to use a new selection".into());
            return;
        }
        self.with_shared(true, |shared| {
            let result = lock(shared).instance_reference_file(Actor::User, token, path);
            self.edits.set(self.edits.get().wrapping_add(1));
            self.result(result);
        });
    }

    fn browse(self: &Rc<Self>) {
        self.with_shared(true, |shared| {
            let Some(token) = self.token.get() else {
                return;
            };
            let generation = self.generation.get();
            let edits = self.edits.get();
            self.picker.set(self.picker.get().wrapping_add(1));
            let picker = self.picker.get();
            let directory = lock(shared)
                .path()
                .and_then(|path| path.parent())
                .map(Path::to_owned);
            let mut dialog = rfd::AsyncFileDialog::new()
                .set_title("Choose instance VMF")
                .add_filter("Valve Map File", &["vmf"]);
            if let Some(directory) = directory {
                dialog = dialog.set_directory(directory);
            }
            let weak = Rc::downgrade(self);
            slint::spawn_local(async move {
                let Some(file) = dialog.pick_file().await else {
                    return;
                };
                if let Some(controller) = weak.upgrade() {
                    controller.complete_file(token, generation, edits, picker, file.path());
                }
            })
            .expect("event loop is running");
        });
    }

    fn refresh_contents(&self) {
        self.with_shared(true, |shared| {
            let request = lock(shared).begin_instance_contents_refresh(Actor::User);
            match request {
                Ok(request) => {
                    let token = request.token();
                    let worker_session = shared.clone();
                    let spawned = std::thread::Builder::new()
                        .name("instance-contents".into())
                        .spawn(move || {
                            let result = request.run();
                            let _ = BackgroundSession::lock(&worker_session)
                                .finish_instance_contents_refresh(Actor::User, result);
                        });
                    if let Err(error) = spawned {
                        let _ = lock(shared).fail_instance_contents_refresh(
                            Actor::User,
                            token,
                            format!("Could not start instance refresh: {error}"),
                        );
                    }
                    self.window.set_message(
                        "Refreshing committed references; form edits remain unapplied".into(),
                    );
                }
                Err(error) => self.window.set_message(error.into()),
            }
            self.refresh_admitted(shared);
        });
    }

    fn collapse(&self, applying: bool) {
        self.with_shared(true, |shared| {
            let request = {
                let mut session = lock(shared);
                let scope = match self.window.get_collapse_scope() {
                    0 => Ok(Scope::AllVisibleReferences),
                    1 => Ok(Scope::SelectedReferences),
                    _ => Err("Select a valid collapse scope".to_string()),
                };
                if applying {
                    scope.and_then(|scope| {
                        let expected = if scope == Scope::SelectedReferences {
                            "selected_references"
                        } else {
                            "all_visible_references"
                        };
                        if session.get_instance_collapse()["scope"] != expected {
                            return Err("Collapse scope changed; cancel and prepare again".into());
                        }
                        self.token
                            .get()
                            .ok_or_else(|| "Instance collapse token is missing".to_string())
                            .and_then(|token| session.apply_instance_collapse(Actor::User, token))
                    })
                } else {
                    let snapshot = session.instance_collapse_stamp();
                    scope.and_then(|scope| {
                        session.begin_instance_collapse_scoped(Actor::User, &snapshot, scope)
                    })
                }
            };
            match request {
                Ok(request) => {
                    let token = request.token();
                    self.generation.set(self.generation.get().wrapping_add(1));
                    self.edits.set(self.edits.get().wrapping_add(1));
                    self.picker.set(self.picker.get().wrapping_add(1));
                    let worker_session = shared.clone();
                    let spawned = std::thread::Builder::new()
                        .name("instance-collapse".into())
                        .spawn(move || {
                            let completed = request.run();
                            let _ = BackgroundSession::lock(&worker_session)
                                .finish_instance_collapse(Actor::User, completed);
                        });
                    if let Err(error) = spawned {
                        let _ = lock(shared).cancel_instance_collapse(Actor::User, token);
                        self.window.set_message(
                            format!("Could not start collapse worker: {error}").into(),
                        );
                    } else {
                        self.window.set_message("".into());
                    }
                }
                Err(error) => self.window.set_message(error.into()),
            }
            self.refresh_admitted(shared);
        });
    }

    fn cancel(&self) {
        let accepted = self.with_shared(true, |shared| {
            if self.window.get_collapse_active() {
                if self.window.get_owned()
                    && let Some(token) = self.token.get()
                    && let Err(error) = lock(shared).cancel_instance_collapse(Actor::User, token)
                {
                    self.window.set_message(error.into());
                    return false;
                }
                return true;
            }
            if self.window.get_owned()
                && let Some(token) = self.token.get()
                && let Err(error) = lock(shared).cancel_instance_reference(Actor::User, token)
            {
                self.window.set_message(error.into());
                return false;
            }
            true
        });
        if accepted == Some(false) {
            return;
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        self.token.set(None);
        let _ = self.window.hide();
    }

    fn new_with_access(access: &DocumentAccess) -> Result<Rc<Self>, slint::PlatformError> {
        let controller = Rc::new(Self {
            window: InstanceReferenceWindow::new()?,
            target: access.downgrade(),
            token: Cell::new(None),
            generation: Cell::new(0),
            edits: Cell::new(0),
            picker: Cell::new(0),
            editing: Cell::new(false),
            values: RefCell::new(std::array::from_fn(|_| String::new())),
            timer: slint::Timer::default(),
        });
        controller.window.on_edited({
            let weak = Rc::downgrade(&controller);
            move |field| {
                if let Some(controller) = weak.upgrade() {
                    controller.edited(field);
                }
            }
        });
        controller.window.on_replacement_edited({
            let weak = Rc::downgrade(&controller);
            move |index, value| {
                if let Some(controller) = weak.upgrade()
                    && let Some(&key) = REPLACEMENT_KEYS.get(index as usize)
                {
                    controller.update(Changes {
                        replacements: BTreeMap::from([(key.to_owned(), value.into())]),
                        ..Changes::default()
                    });
                }
            }
        });
        controller.window.on_browse({
            let weak = Rc::downgrade(&controller);
            move || {
                if let Some(controller) = weak.upgrade() {
                    controller.browse();
                }
            }
        });
        controller.window.on_check_file({
            let weak = Rc::downgrade(&controller);
            move || {
                if let Some(controller) = weak.upgrade() {
                    controller.with_shared(true, |shared| {
                        if let Some(token) = controller.token.get() {
                            let result = lock(shared).check_instance_reference(Actor::User, token);
                            controller.result(result);
                        }
                    });
                }
            }
        });
        controller.window.on_review({
            let weak = Rc::downgrade(&controller);
            move || {
                if let Some(controller) = weak.upgrade() {
                    controller.with_shared(true, |shared| {
                        if let Some(token) = controller.token.get() {
                            if controller.window.get_collapse_active() {
                                if let Err(error) =
                                    lock(shared).review_instance_collapse(Actor::User, token)
                                {
                                    controller.window.set_message(error.into());
                                }
                                controller.refresh_admitted(shared);
                                return;
                            }
                            let result = lock(shared).review_instance_reference(Actor::User, token);
                            controller
                                .generation
                                .set(controller.generation.get().wrapping_add(1));
                            controller.result(result);
                        }
                    });
                }
            }
        });
        controller.window.on_refresh_contents({
            let weak = Rc::downgrade(&controller);
            move || {
                if let Some(controller) = weak.upgrade() {
                    controller.refresh_contents();
                }
            }
        });
        controller.window.on_apply({
            let weak = Rc::downgrade(&controller);
            move || {
                if let Some(controller) = weak.upgrade() {
                    if controller.window.get_collapse_active() {
                        controller.collapse(true);
                        return;
                    }
                    controller.with_shared(true, |shared| {
                        if let Some(token) = controller.token.get() {
                            let result = lock(shared).apply_instance_reference(Actor::User, token);
                            match result {
                                Ok(_) => {
                                    controller
                                        .generation
                                        .set(controller.generation.get().wrapping_add(1));
                                    controller.token.set(None);
                                    let _ = controller.window.hide();
                                }
                                Err(error) => controller.window.set_message(error.into()),
                            }
                        }
                    });
                }
            }
        });
        controller.window.on_preview_collapse({
            let weak = Rc::downgrade(&controller);
            move || {
                if let Some(controller) = weak.upgrade() {
                    controller.collapse(false);
                }
            }
        });
        controller.window.on_cancel({
            let weak = Rc::downgrade(&controller);
            move || {
                if let Some(controller) = weak.upgrade() {
                    controller.cancel();
                }
            }
        });
        controller.window.window().on_close_requested({
            let weak = Rc::downgrade(&controller);
            move || {
                if let Some(controller) = weak.upgrade() {
                    controller.window.invoke_cancel();
                }
                slint::CloseRequestResponse::HideWindow
            }
        });
        controller
            .timer
            .start(slint::TimerMode::Repeated, Duration::from_millis(250), {
                let weak = Rc::downgrade(&controller);
                move || {
                    if let Some(controller) = weak.upgrade() {
                        controller.tick();
                    }
                }
            });
        Ok(controller)
    }
}

pub(super) fn bind_with_access(app: &AppWindow, access: &DocumentAccess) -> Option<Rc<Controller>> {
    let controller = match Controller::new_with_access(access) {
        Ok(controller) => controller,
        Err(error) => {
            app.set_message(format!("Instance reference controls unavailable: {error}").into());
            return None;
        }
    };
    bind_controller(app, controller.clone());
    Some(controller)
}

fn bind_controller(app: &AppWindow, controller: Rc<Controller>) {
    app.on_create_instance_reference({
        let (app, controller) = (app.as_weak(), Rc::downgrade(&controller));
        move || {
            let (Some(app), Some(controller)) = (app.upgrade(), controller.upgrade()) else {
                return;
            };
            if controller
                .with_shared(true, |shared| controller.open_admitted(shared, None))
                .is_none()
            {
                app.set_message(controller.window.get_message());
            }
        }
    });
    app.on_edit_instance_reference({
        let app = app.as_weak();
        let controller = Rc::downgrade(&controller);
        move || {
            let (Some(app), Some(controller)) = (app.upgrade(), controller.upgrade()) else {
                return;
            };
            if controller
                .with_shared(true, |shared| {
                    let target = lock(shared).editable_instance_reference();
                    match target {
                        Ok(id) => controller.open_admitted(shared, Some(id)),
                        Err(error) => app.set_message(error.into()),
                    }
                })
                .is_none()
            {
                app.set_message(controller.window.get_message());
            }
        }
    });
}
