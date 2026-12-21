use super::*;
use crate::runtime::{DocumentAccess, DocumentContinuation};
use std::cell::Cell;

use crate::InstanceContentsWindow;
use crate::session::instance_contents::{ChildChange, Request};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Default)]
struct ChildPage {
    file: String,
    offset: usize,
    ids: Vec<ObjectId>,
    selected: BTreeSet<ObjectId>,
}

impl ChildPage {
    fn show_selection(&self, window: &InstanceContentsWindow) {
        window.set_child_chosen(ModelRc::new(VecModel::from(
            self.ids
                .iter()
                .map(|id| self.selected.contains(id))
                .collect::<Vec<_>>(),
        )));
        window.set_child_selection(if self.selected.is_empty() {
            SharedString::default()
        } else {
            format!(
                "{} selected",
                crate::count::count(self.selected.len(), "object", "objects")
            )
            .into()
        });
    }

    fn change(window: &InstanceContentsWindow) -> Result<ChildChange, String> {
        let input = window.get_operand();
        let vector = |input: &str| {
            source_formats::vmf::parse_vec3(input)
                .filter(|value| value.is_finite())
                .map(|value| value.to_array())
                .ok_or_else(|| "Enter three finite XYZ values separated by spaces".to_owned())
        };
        match window.get_operation() {
            0 => Ok(ChildChange::Move {
                delta: vector(&input)?,
            }),
            1 => Ok(ChildChange::Rotate {
                degrees: vector(&input)?,
                pivot: vector(&window.get_pivot())?,
            }),
            2 => Ok(ChildChange::Scale {
                factors: vector(&input)?,
                pivot: vector(&window.get_pivot())?,
            }),
            3 => Ok(ChildChange::Prefix {
                name: input.to_string(),
            }),
            4 => Ok(ChildChange::Postfix {
                name: input.to_string(),
            }),
            5 => Ok(ChildChange::NoFixup {}),
            _ => Err("Choose a child edit".into()),
        }
    }
}

fn child_label(row: &Value) -> SharedString {
    let mut parts = vec![row["id"].as_str().expect("source object ID")];
    for field in ["classname", "targetname", "file", "model"] {
        if let Some(value) = row[field].as_str().filter(|value| !value.is_empty()) {
            parts.push(value);
        }
    }
    if let Some(material) = row["materials"][0].as_str() {
        parts.push(material);
    }
    let mut label = parts.join("   ·   ");
    if let Some([lo, hi]) = row["bounds"].as_array().map(Vec::as_slice) {
        label.push_str(&format!(
            "   ·   ({}) to ({})",
            coordinates(lo),
            coordinates(hi)
        ));
    }
    label.into()
}

fn child_summary(preview: &Value) -> SharedString {
    if preview.is_null() {
        return SharedString::default();
    }
    let ids = preview["ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Child preview by {}   ·   {}\n{ids}\n{}",
        preview["owner"].as_str().expect("preview owner"),
        preview["file"].as_str().expect("preview source"),
        preview["description"].as_str().expect("child change")
    )
    .into()
}

pub(super) struct Controller {
    window: InstanceContentsWindow,
    target: DocumentContinuation,
    offset: Cell<usize>,
    token: Cell<Option<u64>>,
    timer: slint::Timer,
    child: RefCell<ChildPage>,
}

fn coordinates(value: &serde_json::Value) -> String {
    value
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|value| {
                    value
                        .as_f64()
                        .map(|value| format!("{value:.2}"))
                        .unwrap_or_else(|| "?".into())
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_else(|| "unavailable".into())
}

impl Controller {
    pub(super) fn stop_timer(&self) {
        self.timer.stop();
    }

    pub(super) fn hide_window(&self, errors: &mut Vec<String>) {
        super::hide_window("Instance contents", self.window.window(), errors);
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

    fn refresh(&self) {
        self.with_shared(true, |shared| self.refresh_admitted(shared));
    }

    fn tick(&self) {
        if self.window.window().is_visible() {
            self.with_shared(false, |shared| self.refresh_admitted(shared));
        }
    }

    fn page(&self, next: bool) {
        self.with_shared(true, |shared| {
            self.offset.set(if next {
                self.offset.get().saturating_add(64)
            } else {
                self.offset.get().saturating_sub(64)
            });
            self.refresh_admitted(shared);
        });
    }

    fn refresh_admitted(&self, shared: &SharedSession) {
        let mut session = lock(shared);
        let state = match session.inspect_instance_contents(self.offset.get(), 64) {
            Ok(state) => state,
            Err(error) => {
                self.window.set_message(error.into());
                return;
            }
        };
        let next_token = state["token"].as_u64();
        let files = state["stats"]["dependencies"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if self.token.replace(next_token) != next_token
            || self.window.get_child_files().row_count() != files.len()
        {
            self.window.set_editing(false);
            self.window.set_child_files(ModelRc::new(VecModel::from(
                files
                    .iter()
                    .filter_map(|file| file["path"].as_str().map(SharedString::from))
                    .collect::<Vec<_>>(),
            )));
            self.window.set_child_index(0);
            self.reset_child();
        }
        let preview = &state["child_preview"];
        let current = state["child_preview_current"] == true;
        self.window.set_child_preview(child_summary(preview));
        self.window.set_can_save(current);
        let status = if !preview.is_null() && !current {
            "This preview is out of date. Discard it, then refresh the references."
        } else if !preview.is_null() && state["requested"] != true {
            "Enable Instance contents in Overlays to see the preview."
        } else if !preview.is_null() && state["displayed"] != true {
            "The preview is hidden or unavailable. Check the messages below."
        } else if files.is_empty() && state["state"] == "not_loaded" {
            "Refresh to show references and edit their source objects."
        } else {
            ""
        };
        self.window.set_preview_status(status.into());
        let mut summary = state["summary"]
            .as_str()
            .unwrap_or("Instance contents have not been refreshed")
            .to_owned();
        if let Some(patches) = state["stats"]["terrain_patches"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nInstance terrain patches: {patches} · Authored grid vertices: {}",
                state["stats"]["terrain_vertices"]
                    .as_u64()
                    .unwrap_or_default()
            ));
        }
        let points = state["stats"]["point_lights"].as_u64().unwrap_or_default();
        let spots = state["stats"]["spot_lights"].as_u64().unwrap_or_default();
        if points > 0 || spots > 0 {
            summary.push_str(&format!(
                "\nExpanded static lights: {points} point · {spots} spot · before compile-region filtering"
            ));
        }
        if let Some(lights) = state["stats"]["environment_lights"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nSun and sky lights: {lights} · expanded before compile-region filtering"
            ));
        }
        if let Some(reason) = state["static_light_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(models) = state["stats"]["brush_models"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nExpanded brush models: {models} · before compile-region filtering"
            ));
        }
        if let Some(reason) = state["brush_model_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(props) = state["stats"]["static_props"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nExpanded static props: {props} · before compile-region filtering"
            ));
        }
        if let Some(reason) = state["static_prop_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(origins) = state["stats"]["lighting_origins"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nExpanded lighting origins: {origins} · before compile-region filtering"
            ));
        }
        if let Some(reason) = state["lighting_origin_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(targets) = state["stats"]["spotlight_targets"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nExpanded spotlight targets: {targets} · before compile-region filtering"
            ));
        }
        if let Some(reason) = state["spotlight_target_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(spawns) = state["stats"]["player_spawns"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nExpanded player spawns: {spawns} · before compile-region filtering"
            ));
        }
        if let Some(reason) = state["player_spawn_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(helpers) = state["stats"]["visclusters"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nVisibility helpers: {helpers} · expanded before compile-region filtering"
            ));
        }
        if let Some(reason) = state["viscluster_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(helpers) = state["stats"]["occluders"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nOccluder helpers: {helpers} · expanded before compile-region filtering"
            ));
        }
        if let Some(reason) = state["occluder_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(helpers) = state["stats"]["overlays"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nOverlay helpers: {helpers} · expanded before compile-region filtering"
            ));
        }
        if let Some(reason) = state["overlay_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        if let Some(samples) = state["stats"]["cubemaps"]
            .as_u64()
            .filter(|&count| count > 0)
        {
            summary.push_str(&format!(
                "\nCubemap samples: {samples} · expanded before compile-region filtering"
            ));
        }
        if let Some(reason) = state["cubemap_preview"]["reason"].as_str() {
            summary.push('\n');
            summary.push_str(reason);
        }
        self.window.set_summary(summary.into());
        self.window
            .set_loading(state["loading"].as_bool().unwrap_or(false));
        self.window
            .set_cancellable(state["cancellable"].as_bool().unwrap_or(false));
        self.window
            .set_can_clear(self.token.get().is_some() && state["loading"] != true);
        self.window.set_can_frame(
            state["available"] == true
                && state["suppression_reason"].is_null()
                && state["total"].as_u64().unwrap_or(0) > 0,
        );
        self.window.set_has_previous(self.offset.get() > 0);
        self.window.set_has_next(state["has_more"] == true);
        self.window.set_page_summary(
            format!(
                "Owners {}–{} of {}",
                self.offset
                    .get()
                    .saturating_add(1)
                    .min(state["total"].as_u64().unwrap_or(0) as usize),
                (self.offset.get() + 64).min(state["total"].as_u64().unwrap_or(0) as usize),
                state["total"].as_u64().unwrap_or(0)
            )
            .into(),
        );
        let source = &state["source"];
        self.window.set_source(
            format!(
                "Parent: {}\nSource revision: {} · preview {}",
                source["path"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| session.path().map(|path| path.display().to_string()))
                    .unwrap_or_else(|| "Unsaved parent".into()),
                source["revision"],
                state["token"]
            )
            .into(),
        );
        let mut owners = String::new();
        if let Some(rows) = state["owners"].as_array() {
            for row in rows {
                owners.push_str(&format!(
                    "{} · {}\nOrigin ({}) · Angles ({})\nWorld brushes: {} · Detail brushes: {} · Model brushes: {}\n",
                    row["owner"].as_str().unwrap_or("Instance"),
                    row["file"].as_str().unwrap_or("unavailable"),
                    coordinates(&row["origin"]),
                    coordinates(&row["angles"]),
                    row["world_brushes"],
                    row["detail_brushes"],
                    row["model_brushes"]
                ));
                if let Some(bounds) = row["bounds"].as_array()
                    && bounds.len() == 2
                {
                    owners.push_str(&format!(
                        "Content bounds ({}) to ({})\n",
                        coordinates(&bounds[0]),
                        coordinates(&bounds[1])
                    ));
                }
                owners.push('\n');
            }
        }
        if let Some(rows) = state["face_provenance"].as_array() {
            for row in rows.iter().filter(|row| row["terrain"] == true) {
                owners.push_str(&format!(
                    "Terrain: {} · {} · brush {} · side {}\nPower {} · {} grid vertices · {} triangles\n",
                    row["owner"].as_str().unwrap_or("Instance"),
                    row["file"].as_str().unwrap_or("unavailable"),
                    row["child_brush"],
                    row["child_side"],
                    row["power"],
                    row["vertices"],
                    row["triangles"]
                ));
            }
        }
        self.window.set_owners(if owners.is_empty() {
            "No resolved instance owners".into()
        } else {
            owners.into()
        });
        let mut diagnostics = String::new();
        if let Some(error) = state["error"].as_str() {
            diagnostics.push_str(error);
            diagnostics.push('\n');
        }
        if let Some(reason) = state["suppression_reason"].as_str() {
            diagnostics.push_str(reason);
            diagnostics.push('\n');
        }
        if let Some(rows) = state["diagnostics"].as_array() {
            for row in rows {
                if let Some(message) = row.as_str().or_else(|| row["message"].as_str()) {
                    diagnostics.push_str(message);
                    diagnostics.push('\n');
                }
            }
        }
        if let Some(rows) = state["stats"]["dependencies"].as_array() {
            for row in rows {
                diagnostics.push_str(&format!(
                    "{} · {} bytes\nSHA-256 {}\n",
                    row["path"].as_str().unwrap_or("Dependency"),
                    row["bytes"],
                    row["sha256"].as_str().unwrap_or("unavailable")
                ));
            }
        }
        self.window.set_diagnostics(diagnostics.into());
    }

    fn reset_child(&self) {
        let mut child = self.child.borrow_mut();
        *child = ChildPage::default();
        self.window.set_child_rows(ModelRc::default());
        self.window.set_child_next(false);
        self.window.set_child_previous(false);
        child.show_selection(&self.window);
    }

    fn load_child(&self, direction: i32) {
        self.with_shared(true, |shared| {
            if direction == 0 {
                self.reset_child();
            }
            self.window.set_message("".into());
            if let Err(error) = self.load_child_page(&lock(shared), direction) {
                self.reset_child();
                self.window.set_message(error.into());
            }
        });
    }

    fn load_child_page(&self, session: &Session, direction: i32) -> Result<(), String> {
        let token = self.token.get().ok_or("Refresh instance contents")?;
        let file = self
            .window
            .get_child_files()
            .row_data(self.window.get_child_index() as usize)
            .ok_or("Choose a child VMF")?
            .to_string();
        let mut child = self.child.borrow_mut();
        let offset = match direction {
            -1 => child.offset.saturating_sub(64),
            1 => child.offset + child.ids.len(),
            _ => 0,
        };
        let result = session.instance_source_objects(token, &file, offset)?;
        let rows = result["objects"]
            .as_array()
            .ok_or("Missing child objects")?;
        child.ids = rows
            .iter()
            .map(|row| identity::parse_id(row["id"].as_str().ok_or("Missing child ID")?))
            .collect::<Result<_, String>>()?;
        child.file = file;
        child.offset = offset;
        self.window.set_child_rows(ModelRc::new(VecModel::from(
            rows.iter().map(child_label).collect::<Vec<_>>(),
        )));
        self.window.set_child_next(result["has_more"] == true);
        self.window.set_child_previous(offset > 0);
        child.show_selection(&self.window);
        Ok(())
    }

    fn preview_child(&self, session: &mut Session) -> Result<Request, String> {
        let child = self.child.borrow();
        session.begin_instance_source_preview(
            Actor::User,
            self.token.get().ok_or("Refresh instance contents")?,
            child.file.clone(),
            child.selected.iter().copied().collect(),
            ChildPage::change(&self.window)?,
        )
    }

    fn action(&self, action: &str) {
        self.with_shared(true, |shared| {
            self.window.set_message("".into());
            let Some(token) = self.token.get() else {
                self.window
                    .set_message("Inspect the current instance contents first".into());
                return;
            };
            let mut session = lock(shared);
            let result = match action {
                "cancel" => session.cancel_instance_contents_refresh(Actor::User, token),
                "clear" => session.clear_instance_contents(Actor::User, token),
                "discard" => session.discard_instance_source(Actor::User, token),
                "save" => session.save_instance_source(Actor::User, token),
                "frame" => {
                    let ids = session.selected_ids();
                    session.frame_instance_contents(
                        Actor::User,
                        token,
                        &ids,
                        self.window.get_aspect(),
                    )
                }
                _ => unreachable!(),
            };
            match result {
                Err(error) => self.window.set_message(error.into()),
                Ok(value) if action == "save" => {
                    let mut message = format!(
                        "Saved {}. Refresh to see the saved placements.",
                        value["saved"]
                    );
                    for warning in value["warnings"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        message.push('\n');
                        message.push_str(warning);
                    }
                    self.window.set_message(message.into());
                }
                Ok(_) => {}
            }
            drop(session);
            self.refresh_admitted(shared);
        });
    }

    fn start(&self, edit: bool) {
        self.with_shared(true, |shared| {
            self.window.set_message("".into());
            let started = if edit {
                self.preview_child(&mut lock(shared))
            } else {
                lock(shared).begin_instance_contents_refresh(Actor::User)
            };
            let request = match started {
                Ok(request) => request,
                Err(error) => {
                    self.window.set_message(error.into());
                    self.refresh_admitted(shared);
                    return;
                }
            };
            let token = request.token();
            let worker_session = shared.clone();
            let spawned = std::thread::Builder::new()
                .name("instance-contents".into())
                .spawn(move || {
                    let result = request.run();
                    let _ =
                        lock(&worker_session).finish_instance_contents_refresh(Actor::User, result);
                });
            if let Err(error) = spawned {
                let _ = lock(shared).fail_instance_contents_refresh(
                    Actor::User,
                    token,
                    format!("Could not start instance refresh: {error}"),
                );
            }
            self.refresh_admitted(shared);
        });
    }

    fn handler(self: &Rc<Self>, action: impl Fn(&Self) + 'static) -> impl Fn() + 'static {
        let weak = Rc::downgrade(self);
        move || {
            if let Some(controller) = weak.upgrade() {
                action(&controller);
            }
        }
    }

    fn new_with_access(access: &DocumentAccess) -> Result<Rc<Self>, slint::PlatformError> {
        let controller = Rc::new(Self {
            window: InstanceContentsWindow::new()?,
            target: access.downgrade(),
            offset: Cell::new(0),
            token: Cell::new(None),
            timer: slint::Timer::default(),
            child: RefCell::default(),
        });
        controller.window.on_load_child({
            let weak = Rc::downgrade(&controller);
            move |direction| {
                if let Some(controller) = weak.upgrade() {
                    controller.load_child(direction);
                }
            }
        });
        controller.window.on_toggle_child({
            let weak = Rc::downgrade(&controller);
            move |index| {
                if let Some(controller) = weak.upgrade() {
                    let mut child = controller.child.borrow_mut();
                    if let Some(&id) = child.ids.get(index as usize) {
                        if !child.selected.remove(&id) {
                            child.selected.insert(id);
                        }
                        child.show_selection(&controller.window);
                    }
                }
            }
        });
        let window = &controller.window;
        window.on_preview_child(controller.handler(|c| c.start(true)));
        window.on_save_child(controller.handler(|c| c.action("save")));
        window.on_discard_child(controller.handler(|c| c.action("discard")));
        window.on_refresh_contents(controller.handler(|c| c.start(false)));
        window.on_cancel_refresh(controller.handler(|c| c.action("cancel")));
        window.on_clear_contents(controller.handler(|c| c.action("clear")));
        window.on_frame_contents(controller.handler(|c| c.action("frame")));
        window.on_previous(controller.handler(|c| c.page(false)));
        window.on_next(controller.handler(|c| c.page(true)));
        window.on_close_dialog(controller.handler(|c| {
            let _ = c.window.hide();
        }));
        controller.timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(250),
            {
                let weak = Rc::downgrade(&controller);
                move || {
                    if let Some(controller) = weak.upgrade() {
                        controller.tick();
                    }
                }
            },
        );
        controller.refresh();
        Ok(controller)
    }
}

pub(super) fn bind_with_access(app: &AppWindow, access: &DocumentAccess) -> Option<Rc<Controller>> {
    let controller = match Controller::new_with_access(access) {
        Ok(controller) => controller,
        Err(error) => {
            app.set_message(format!("Instance controls unavailable: {error}").into());
            return None;
        }
    };
    bind_controller(app, controller.clone());
    Some(controller)
}

fn bind_controller(app: &AppWindow, controller: Rc<Controller>) {
    app.on_inspect_instance_contents({
        let app = app.as_weak();
        let controller = Rc::downgrade(&controller);
        move || {
            let (Some(app), Some(controller)) = (app.upgrade(), controller.upgrade()) else {
                return;
            };
            if controller
                .with_shared(true, |shared| {
                    controller
                        .window
                        .set_aspect(app.get_viewport_width() / app.get_viewport_height().max(1.0));
                    controller.refresh_admitted(shared);
                    let _ = controller.window.show();
                })
                .is_none()
            {
                app.set_message(controller.window.get_message());
            }
        }
    });
}
