use super::*;
use crate::entity_tool_ui::ranked_classes;
use crate::present::Present;
use crate::runtime::{BackgroundSession, DocumentAccess, DocumentContinuation};

pub(super) fn inspected_entity(app: &AppWindow, session: &mut Session) -> Option<u32> {
    if !inspector_current(app, session) {
        return None;
    }
    if !app.get_entity_selected() {
        app.set_message("Select one entity in the Inspector.".into());
        return None;
    }
    single_selected_entity(session)
}

pub(super) fn edit_inspected_entity(
    app: &AppWindow,
    shared: &SharedSession,
    edit: impl FnOnce(&mut Session, u32) -> Result<(), String>,
) {
    let mut session = lock(shared);
    let Some(entity) = inspected_entity(app, &mut session) else {
        return;
    };
    if let Err(message) = edit(&mut session, entity) {
        app.set_entity_properties(ModelRc::default());
        refresh_panel(app, &mut session);
        app.set_message(message.into());
    }
}

/// What the Inspector has in its fields while it shows one entity.
pub(super) fn inspected_values(session: &Session) -> Option<Vec<(SharedString, SharedString)>> {
    if session.face_mode() {
        return None;
    }
    let [ObjectId::Entity(entity)] = session.selected_ids()[..] else {
        return None;
    };
    let entity = session.document().entity(entity)?;
    let fields = inspected_fields(session, entity).map(property_row);
    Some(fields.map(|row| (row.key, row.value)).collect())
}

pub(super) fn selection_summary(session: &Session) -> (String, String, Option<Vec<KeyValue>>) {
    let doc = session.document();
    let ids = session.selected_ids();
    if session.face_mode() {
        let faces = session.selected_faces();
        let names = faces
            .iter()
            .filter_map(|face| map_core::surface::side(doc, *face))
            .map(|side| side.material.to_ascii_lowercase())
            .collect::<std::collections::BTreeSet<_>>();
        return (
            if faces.is_empty() {
                "Select a face in the viewport".into()
            } else {
                format!(
                    "{} selected face{}",
                    faces.len(),
                    if faces.len() == 1 { "" } else { "s" }
                )
            },
            names.into_iter().collect::<Vec<_>>().join(", "),
            None,
        );
    }
    let center_text = |bounds: Option<(DVec3, DVec3)>| {
        bounds.map_or_else(String::new, |(lo, hi)| {
            let center = (lo + hi) * 0.5;
            format!(
                "center {} {} {}",
                center.x.round(),
                center.y.round(),
                center.z.round()
            )
        })
    };
    match ids[..] {
        [] => ("Nothing selected".into(), String::new(), None),
        [ObjectId::Entity(n)] => {
            let Some(entity) = doc.entity(n) else {
                return ("Nothing selected".into(), String::new(), None);
            };
            let class = entity.classname().unwrap_or("entity");
            let name = entity.properties.get("targetname").unwrap_or_default();
            let title = if name.is_empty() {
                inspector::title(class)
            } else {
                name.to_owned()
            };
            let mut detail = format!("{class} · {}", id_string(ids[0]));
            if !entity.solids.is_empty() {
                detail += &format!(
                    " · {}\n{}",
                    crate::count::count(entity.solids.len(), "brush", "brushes"),
                    center_text(query::entity_bounds(entity))
                );
            }
            let rows = entity_property_rows(session, entity);
            (title, detail, Some(rows))
        }
        [ObjectId::Solid(n)] => {
            let materials: Vec<String> = map_core::surface::solid(doc, n)
                .map(|s| {
                    let mut m: Vec<String> = s
                        .sides
                        .iter()
                        .map(|f| f.material.to_ascii_lowercase())
                        .collect();
                    m.sort_unstable();
                    m.dedup();
                    m
                })
                .unwrap_or_default();
            let owner = match doc.owner_of_solid(n) {
                Some(ObjectId::Entity(entity)) => format!(" · entity:{entity}"),
                _ => String::new(),
            };
            let detail = format!(
                "{}{owner} · {}\n{}",
                id_string(ids[0]),
                center_text(query::bounds(doc, ids[0])),
                materials.join(", ")
            );
            ("Brush".into(), detail, None)
        }
        _ => (
            shared_title(doc, &ids),
            center_text(query::bounds_of(doc, &ids)),
            None,
        ),
    }
}

fn shared_title(doc: &map_core::Document, ids: &[ObjectId]) -> String {
    if ids.iter().all(|id| matches!(id, ObjectId::Solid(_))) {
        return crate::count::count(ids.len(), "brush", "brushes");
    }
    let mut classes = ids.iter().map(|id| match id {
        ObjectId::Entity(entity) => doc.entity(*entity)?.classname(),
        ObjectId::Solid(_) => None,
    });
    match classes.next().flatten() {
        Some(class) if classes.all(|other| other == Some(class)) => {
            format!("{} × {}", ids.len(), crate::inspector::title(class))
        }
        _ => crate::count::count(ids.len(), "object", "objects"),
    }
}

pub(crate) fn object_icon(classname: &str, brush: bool) -> &'static str {
    let class = classname.to_ascii_lowercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| class.starts_with(prefix));
    if starts(&["func_instance"]) {
        "instance"
    } else if starts(&["trigger_"]) {
        "trigger"
    } else if brush || class.is_empty() {
        "brush"
    } else if class == "light_environment" {
        "sun"
    } else if starts(&["light"]) {
        "light"
    } else if starts(&["prop_"]) {
        "prop"
    } else if starts(&["info_player", "hostage_entity"]) {
        "player"
    } else if starts(&["ambient_", "env_soundscape", "snd_"]) {
        "sound"
    } else if starts(&["infodecal", "info_overlay", "env_sprite"]) {
        "overlay"
    } else if starts(&["path_", "move_rope", "keyframe_rope"]) {
        "path"
    } else if class.contains("camera") || class == "point_viewcontrol" {
        "camera"
    } else if starts(&["env_", "info_particle_system", "water_lod"]) {
        "effect"
    } else if starts(&[
        "logic_",
        "math_",
        "game_",
        "point_",
        "filter_",
        "multi_manager",
    ]) {
        "logic"
    } else {
        "point"
    }
}

fn inspected_fields(
    session: &Session,
    entity: &source_formats::vmf::Entity,
) -> impl Iterator<Item = inspector::Field> {
    let class = entity
        .classname()
        .and_then(|name| session.definitions().class(name));
    inspector::inspect(entity, class).properties.into_iter()
}

pub(super) fn entity_property_rows(
    session: &Session,
    entity: &source_formats::vmf::Entity,
) -> Vec<KeyValue> {
    inspected_fields(session, entity)
        .map(|field| KeyValue {
            note: name_note(session, &field).into(),
            ..property_row(field)
        })
        .collect()
}

fn name_note(session: &Session, field: &inspector::Field) -> String {
    if !field.key.eq_ignore_ascii_case("targetname") {
        return String::new();
    }
    match session.entities_named(&field.value) {
        0 | 1 => String::new(),
        count => format!("{count} entities have this name"),
    }
}

pub(crate) fn property_row(field: inspector::Field) -> KeyValue {
    use inspector::Control;
    let choice_index = field
        .choices
        .iter()
        .position(|choice| choice.value == field.value)
        .unwrap_or_default() as i32;
    let color = field.color.unwrap_or([0; 3]);
    let range = field.range.unwrap_or([0.0, 100.0]);
    let control = match field.control {
        Control::Text => "text",
        Control::Number => "number",
        Control::Slider => "slider",
        Control::Choices => "choices",
        Control::Flags => "flags",
        Control::Boolean => "boolean",
        Control::Vector => "vector",
        Control::Color => "color",
        Control::Material => "material",
        Control::Model => "model",
        Control::Sound => "sound",
        Control::Particle => "particle",
    };
    KeyValue {
        key: field.key.into(),
        label: field.label.into(),
        description: field.description.into(),
        type_name: field.kind.into(),
        numeric: matches!(field.control, Control::Number | Control::Slider),
        read_only: field.read_only,
        choices: ModelRc::new(VecModel::from(
            field
                .choices
                .iter()
                .map(|choice| choice.label.clone().into())
                .collect::<Vec<_>>(),
        )),
        choice_values: ModelRc::new(VecModel::from(
            field
                .choices
                .into_iter()
                .map(|choice| choice.value.into())
                .collect::<Vec<_>>(),
        )),
        choice_index,
        flags: ModelRc::new(VecModel::from(
            field
                .flags
                .into_iter()
                .map(|flag| EntityFlag {
                    label: flag.label.into(),
                    value: flag.value.into(),
                    checked: flag.checked,
                })
                .collect::<Vec<_>>(),
        )),
        control: control.into(),
        advanced: field.advanced,
        components: ModelRc::new(VecModel::from(
            field
                .components
                .into_iter()
                .map(Into::into)
                .collect::<Vec<_>>(),
        )),
        component_labels: ModelRc::new(VecModel::from(
            field
                .component_labels
                .into_iter()
                .map(Into::into)
                .collect::<Vec<_>>(),
        )),
        swatch: slint::Color::from_rgb_u8(color[0], color[1], color[2]),
        has_intensity: field.intensity.is_some(),
        intensity_value: widget_number(field.intensity.unwrap_or_default()),
        intensity: field
            .intensity
            .map(|value| value.to_string())
            .unwrap_or_default()
            .into(),
        number_value: field.value.parse().map(widget_number).unwrap_or_default(),
        minimum: widget_number(range[0]),
        maximum: widget_number(range[1]),
        value: field.value.into(),
        note: Default::default(),
    }
}

fn keep_model<T: Clone + PartialEq + 'static>(shown: &ModelRc<T>, next: ModelRc<T>) -> ModelRc<T> {
    if shown.row_count() != next.row_count() {
        return next;
    }
    for (row, value) in next.iter().enumerate() {
        if shown.row_data(row).as_ref() != Some(&value) {
            shown.set_row_data(row, value);
        }
    }
    shown.clone()
}

fn same_control(shown: &KeyValue, next: &KeyValue) -> bool {
    shown.key == next.key && shown.control == next.control && shown.type_name == next.type_name
}

fn keep_field(shown: &KeyValue, next: KeyValue) -> KeyValue {
    KeyValue {
        choices: keep_model(&shown.choices, next.choices),
        choice_values: keep_model(&shown.choice_values, next.choice_values),
        flags: keep_model(&shown.flags, next.flags),
        components: keep_model(&shown.components, next.components),
        component_labels: keep_model(&shown.component_labels, next.component_labels),
        ..next
    }
}

pub(crate) fn keep_fields(shown: ModelRc<KeyValue>, next: Vec<KeyValue>) -> ModelRc<KeyValue> {
    if shown.row_count() != next.len()
        || !shown
            .iter()
            .zip(&next)
            .all(|(shown, next)| same_control(&shown, next))
    {
        return ModelRc::new(VecModel::from(next));
    }
    let kept = shown
        .iter()
        .zip(next)
        .map(|(shown, next)| keep_field(&shown, next))
        .collect::<Vec<_>>();
    keep_model(&shown, ModelRc::new(VecModel::from(kept)))
}

pub(crate) fn keep_managed_fields(
    shown: ModelRc<ManagedFieldRow>,
    next: Vec<ManagedFieldRow>,
) -> ModelRc<ManagedFieldRow> {
    if shown.row_count() != next.len()
        || !shown
            .iter()
            .zip(&next)
            .all(|(shown, next)| same_control(&shown.field, &next.field))
    {
        return ModelRc::new(VecModel::from(next));
    }
    let kept = shown
        .iter()
        .zip(next)
        .map(|(shown, next)| ManagedFieldRow {
            field: keep_field(&shown.field, next.field),
            ..next
        })
        .collect::<Vec<_>>();
    keep_model(&shown, ModelRc::new(VecModel::from(kept)))
}

pub(super) fn widget_number(value: f64) -> f32 {
    value.clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32
}

fn choose_best_match(window: &EntityWindow, session: &Session) {
    let filter = window.get_filter().trim().to_ascii_lowercase();
    if filter.is_empty() {
        return;
    }
    let best = ranked_classes(session, &filter, ClassKind::Solid)
        .first()
        .map_or_else(String::new, |(_, class)| class.name.clone());
    window.set_classname(best.into());
    window.set_message("".into());
}

pub(super) fn refresh_entity_window(window: &EntityWindow, session: &Session) {
    let report = session.entity_definitions_report();
    let outdated = report
        .versions
        .iter()
        .filter(|version| version.diagnostic.is_some())
        .count();
    window.set_catalog_status(
        match (&report.error, outdated) {
            (Some(error), _) => format!("FGD problem: {error}"),
            (None, 0) => format!("{} classes loaded", report.classes),
            (None, _) => format!(
                "{} classes loaded · {outdated} FGD version warnings",
                report.classes
            ),
        }
        .into(),
    );
    let filter = window.get_filter().trim().to_ascii_lowercase();
    let classes: Vec<EntityClassRow> = ranked_classes(session, &filter, ClassKind::Solid)
        .iter()
        .map(|(_, class)| EntityClassRow {
            classname: class.name.clone().into(),
            description: class
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .into(),
        })
        .collect();
    window.set_classes(ModelRc::new(VecModel::from(classes)));
    let class = session.definitions().class(&window.get_classname());
    window.set_definition(
        class
            .map_or(
                "Not in the loaded FGD. You can still use it and set its properties by hand.",
                |class| class.description.as_str(),
            )
            .into(),
    );
    let members = class.map(class_members).unwrap_or_default();
    window.set_definition_rows(ModelRc::new(VecModel::from(members)));
}

fn class_members(class: &source_formats::fgd::Class) -> Vec<ClassMemberRow> {
    let mut rows = Vec::new();
    for property in class
        .properties
        .iter()
        .filter(|property| !property.label.is_empty() || !property.name.is_empty())
    {
        let mut note = vec![property.name.clone()];
        if let Some(default) = property.default_value().filter(|value| !value.is_empty()) {
            let choice = property
                .choices
                .iter()
                .find(|choice| choice.value == default);
            note.push(format!(
                "default {}",
                choice.map_or(default.as_str(), |choice| choice.label.as_str())
            ));
        }
        let title = if property.label.is_empty() {
            note.remove(0)
        } else {
            property.label.clone()
        };
        rows.push(ClassMemberRow {
            section: section_label("PROPERTIES", rows.is_empty()),
            title: title.into(),
            note: note.join(" · ").into(),
            detail: property.description.clone().into(),
        });
    }
    for (label, members) in [("INPUTS", &class.inputs), ("OUTPUTS", &class.outputs)] {
        for (index, member) in members.iter().enumerate() {
            rows.push(ClassMemberRow {
                section: section_label(label, index == 0),
                title: member.name.clone().into(),
                note: if member.kind == "void" {
                    SharedString::default()
                } else {
                    member.kind.clone().into()
                },
                detail: member.description.clone().into(),
            });
        }
    }
    rows
}

fn section_label(label: &str, first: bool) -> SharedString {
    if first {
        label.into()
    } else {
        SharedString::default()
    }
}

fn start_fgd_load(app: &slint::Weak<AppWindow>, ui: &SharedUi, path: &Path) {
    let window = ui
        .borrow()
        .entity_window
        .as_ref()
        .map(ComponentHandle::as_weak);
    let result = file_access(ui).with_shared(|shared| {
        spawn_fgd_load(app, window, shared, path);
        Ok(())
    });
    if let Err(error) = result
        && let Some(app) = app.upgrade()
    {
        app.set_message(error.into());
    }
}

fn spawn_fgd_load(
    app: &slint::Weak<AppWindow>,
    window: Option<slint::Weak<EntityWindow>>,
    shared: &SharedSession,
    path: &Path,
) {
    let request = match lock(shared).begin_definitions_load(path) {
        Ok(request) => request,
        Err(error) => {
            if let Some(app) = app.upgrade() {
                app.set_message(error.into());
            }
            return;
        }
    };
    let token = request.token();
    let app_for_worker = app.clone();
    let worker_session = shared.clone();
    let spawned = std::thread::Builder::new()
        .name("fgd-load".into())
        .spawn(move || {
            let completed = request.run();
            let result = BackgroundSession::lock(&worker_session)
                .finish_definitions_load(Actor::User, completed);
            let message = match result {
                Ok(_) => "Entity definitions loaded".to_owned(),
                Err(error) => error,
            };
            if let Some(window) = window {
                let message = message.clone();
                let _ =
                    window.upgrade_in_event_loop(move |window| window.set_message(message.into()));
            }
            let _ =
                app_for_worker.upgrade_in_event_loop(move |app| app.set_message(message.into()));
        });
    if let Err(error) = spawned {
        let message = format!("Could not start FGD load worker: {error}");
        lock(shared).fail_definitions_load(Actor::User, token, message.clone());
        if let Some(app) = app.upgrade() {
            app.set_message(message.into());
        }
    }
}

pub(super) fn load_fgd(app: &AppWindow, ui: &SharedUi) {
    if let Err(error) = file_access(ui).with_session(|_| Ok(())) {
        app.set_message(error.into());
        return;
    }
    let (app, ui) = (app.as_weak(), Rc::downgrade(ui));
    slint::spawn_local(async move {
        let Some(file) = rfd::AsyncFileDialog::new()
            .add_filter("Entity definitions", &["fgd"])
            .pick_file()
            .await
        else {
            return;
        };
        if let Some(ui) = ui.upgrade()
            && app.upgrade().is_some()
        {
            start_fgd_load(&app, &ui, file.path());
        }
    })
    .expect("event loop is running");
}

fn with_entity<R>(
    window: &slint::Weak<EntityWindow>,
    access: &DocumentContinuation,
    alive: impl FnOnce() -> bool,
    body: impl FnOnce(&EntityWindow, &SharedSession) -> R,
) -> Option<R> {
    let window = window.upgrade()?;
    if !alive() {
        return None;
    }
    match access
        .upgrade()
        .and_then(|access| access.with_shared(|shared| Ok(body(&window, shared))))
    {
        Ok(result) => Some(result),
        Err(error) => {
            window.set_message(error.into());
            None
        }
    }
}

fn bind_entity_actions(
    window: &EntityWindow,
    app: &AppWindow,
    access: &DocumentAccess,
    alive: impl Fn() -> bool + 'static,
) {
    let access = access.downgrade();
    let alive = Rc::new(alive);
    window.on_cancel({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                let _ = window.hide();
            }
        }
    });
    window.on_filter_changed({
        let (window, access, alive) = (window.as_weak(), access.clone(), alive.clone());
        move || {
            with_entity(
                &window,
                &access,
                || alive(),
                |window, shared| {
                    let session = lock(shared);
                    choose_best_match(window, &session);
                    refresh_entity_window(window, &session);
                },
            );
        }
    });
    window.on_class_selected({
        let (window, access, alive) = (window.as_weak(), access.clone(), alive.clone());
        move || {
            with_entity(
                &window,
                &access,
                || alive(),
                |window, shared| {
                    refresh_entity_window(window, &lock(shared));
                },
            );
        }
    });
    window.on_create({
        let (window, app, access, alive) = (
            window.as_weak(),
            app.as_weak(),
            access.clone(),
            alive.clone(),
        );
        move || {
            with_entity(
                &window,
                &access,
                || alive() && app.upgrade().is_some(),
                |window, shared| {
                    let mut session = lock(shared);
                    let ids = session.selected_ids();
                    let result = session.tie_to_entity(
                        Actor::User,
                        &ids,
                        &window.get_classname(),
                        BTreeMap::new(),
                    );
                    match result {
                        Ok(_) => {
                            if let Err(error) = window.hide()
                                && let Some(app) = app.upgrade()
                            {
                                app.set_message(error.to_string().into());
                            }
                        }
                        Err(error) => {
                            window.set_message(error.clone().into());
                            if let Some(app) = app.upgrade() {
                                app.set_message(error.into());
                            }
                        }
                    }
                },
            );
        }
    });
}

pub(super) fn show_entity_window(app: &AppWindow, ui: &SharedUi) {
    if ui.borrow().entity_window.is_none() {
        let window = match EntityWindow::new() {
            Ok(window) => window,
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        };
        let access = file_access(ui);
        bind_entity_actions(&window, app, &access, {
            let owner = Rc::downgrade(ui);
            move || owner.upgrade().is_some()
        });
        window.on_load_fgd({
            let (window, app, ui) = (window.as_weak(), app.as_weak(), Rc::downgrade(ui));
            move || {
                let Some(_window) = window.upgrade() else {
                    return;
                };
                let (Some(app), Some(ui)) = (app.upgrade(), ui.upgrade()) else {
                    return;
                };
                load_fgd(&app, &ui);
            }
        });
        ui.borrow_mut().entity_window = Some(window);
    }
    let shared = session_of(ui);
    let session = lock(&shared);
    let Some(window) = ui
        .borrow()
        .entity_window
        .as_ref()
        .map(ComponentHandle::clone_strong)
    else {
        return;
    };
    window.set_filter("".into());
    let selected = single_selected_entity(&session)
        .and_then(|id| session.document().entity(id))
        .and_then(|entity| entity.classname())
        .filter(|name| {
            session
                .definitions()
                .class(name)
                .is_some_and(|class| class.kind == ClassKind::Solid)
        });
    window.set_classname(selected.unwrap_or("func_detail").into());
    window.set_message("".into());
    refresh_entity_window(&window, &session);
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}

pub(super) fn show_player_current_window(app: &AppWindow, ui: &SharedUi) {
    let shared = session_of(ui);
    let Some(session) = inspector_session(app, &shared) else {
        return;
    };
    let stamp = inspector_stamp(&session);
    let revision = session.document().revision();
    let ids = session.selected_ids();
    drop(session);
    if ui.borrow().player_current_window.is_none() {
        let window = match PlayerCurrentWindow::new() {
            Ok(window) => window,
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        };
        window.on_cancel({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade()
                    && let Err(error) = window.hide()
                {
                    window.set_message(error.to_string().into());
                }
            }
        });
        ui.borrow_mut().player_current_window = Some(window);
    }
    let window = ui
        .borrow()
        .player_current_window
        .as_ref()
        .unwrap()
        .clone_strong();
    window.set_summary(crate::count::count(ids.len(), "selected brush", "selected brushes").into());
    window.set_message("".into());
    window.on_create({
        let access = file_access(ui).downgrade();
        let window = window.as_weak();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let result = access.upgrade().and_then(|access| {
                access.with_session(|session| {
                    if revision != session.document().revision()
                        || stamp != inspector_stamp(session)
                    {
                        return Err(
                            "The map or selection changed. Open Create player current again."
                                .into(),
                        );
                    }
                    let speed = window
                        .get_speed()
                        .trim()
                        .parse()
                        .map_err(|_| "Enter a whole speed in HU/s.")?;
                    let yaw = window
                        .get_yaw()
                        .trim()
                        .parse()
                        .map_err(|_| "Enter a yaw in degrees.")?;
                    session.create_player_current(Actor::User, &ids, speed, yaw)
                })
            });
            if let Err(error) = result {
                window.set_message(error.into());
            } else if let Err(error) = window.hide() {
                window.set_message(
                    format!("Current created. Cannot close the window: {error}").into(),
                );
            }
        }
    });
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}

pub(super) fn show_connection_window(app: &AppWindow, ui: &SharedUi) {
    let shared = session_of(ui);
    let mut session = lock(&shared);
    let Some(source) = inspected_entity(app, &mut session) else {
        return;
    };
    if ui.borrow().connection_window.is_none() {
        let window = match ConnectionWindow::new() {
            Ok(window) => window,
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        };
        connection_ui::bind_with_access(&window, &file_access(ui));
        ui.borrow_mut().connection_window = Some(window);
    }
    let window = ui
        .borrow()
        .connection_window
        .as_ref()
        .unwrap()
        .clone_strong();
    window.set_source_id(id_string(ObjectId::Entity(source)).into());
    connection_ui::refresh(&window, &session);
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}

pub(super) fn show_properties_window(app: &AppWindow, ui: &SharedUi, world: bool) {
    let shared = session_of(ui);
    let mut session = lock(&shared);
    let target = if world {
        session::PropertyTarget::World
    } else {
        match session::PropertyTarget::for_objects(&session.selected_ids()) {
            Ok(target) => target,
            Err(error) => {
                app.set_message(error.into());
                return;
            }
        }
    };
    if ui.borrow().properties_window.is_none() {
        let result = PropertiesWindow::new().and_then(|window| {
            let pickers = management_ui::bind_properties_with_access(&window, &file_access(ui))?;
            Ok((window, pickers))
        });
        match result {
            Ok((window, pickers)) => {
                let mut ui = ui.borrow_mut();
                ui.properties_window = Some(window);
                ui.property_pickers = Some(pickers);
            }
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        }
    }
    if session
        .property_draft()
        .is_none_or(|draft| draft.target != target)
        && let Err(error) = session.begin_property_edit(target)
    {
        app.set_message(error.into());
        return;
    }
    let window = ui
        .borrow()
        .properties_window
        .as_ref()
        .unwrap()
        .clone_strong();
    if !window.window().is_visible() {
        window.set_filter("".into());
    }
    management_ui::refresh_properties(&window, &session);
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}

pub(super) fn show_report_window(app: &AppWindow, ui: &SharedUi) {
    let shared = session_of(ui);
    if ui.borrow().report_window.is_none() {
        match ReportWindow::new() {
            Ok(window) => {
                management_ui::bind_report_with_access(&window, &file_access(ui));
                ui.borrow_mut().report_window = Some(window);
            }
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        }
    }
    let window = ui.borrow().report_window.as_ref().unwrap().clone_strong();
    window.set_aspect((app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01));
    management_ui::refresh_report(&window, &lock(&shared));
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}

pub(super) fn show_rename_window(app: &AppWindow, ui: &SharedUi) {
    let entity = inspected_entity(app, &mut lock(&session_of(ui)));
    if let Some(entity) = entity
        && super::typed_property::rename_decided(app, ui)
    {
        show_entity_rename_window(app, ui, entity);
    }
}

pub(super) fn show_entity_rename_window(app: &AppWindow, ui: &SharedUi, entity: u32) {
    let shared = session_of(ui);
    let mut session = lock(&shared);
    if ui.borrow().rename_window.is_none() {
        let window = match RenameWindow::new() {
            Ok(window) => window,
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        };
        rename_ui::bind_with_access(&window, &file_access(ui));
        ui.borrow_mut().rename_window = Some(window);
    }
    let already_open = session
        .rename_draft()
        .is_some_and(|draft| draft.batch.is_none() && draft.entity == entity);
    let result = if already_open {
        Ok(())
    } else {
        session.begin_entity_rename(entity)
    };
    if let Err(error) = result {
        app.set_message(error.into());
        return;
    }
    let window = ui.borrow().rename_window.as_ref().unwrap().clone_strong();
    rename_ui::refresh(&window, &mut session);
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
    pointer_lock::check_presses_of(&window, &shared);
}

fn with_color<R>(
    window: &slint::Weak<ColorWindow>,
    access: &DocumentContinuation,
    body: impl FnOnce(&ColorWindow, &mut Session) -> R,
) -> Option<R> {
    let window = window.upgrade()?;
    match access
        .upgrade()
        .and_then(|access| access.with_session(|session| Ok(body(&window, session))))
    {
        Ok(result) => Some(result),
        Err(error) => {
            window.set_message(error.into());
            None
        }
    }
}

pub(super) struct ColorTarget {
    id: u32,
    generation: u64,
    field: inspector::Field,
}

fn bind_color_actions(
    window: &ColorWindow,
    access: &DocumentAccess,
    target: impl Fn() -> Option<Rc<ColorTarget>> + 'static,
) {
    crate::color_ui::bind(window);
    crate::color_ui::bind_palette(window, access);
    window.on_cancel({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                let _ = window.hide();
            }
        }
    });
    window.on_apply({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            with_color(&window, &access, |window, session| {
                let Some(target) = target() else {
                    return;
                };
                let intensity = if window.get_has_intensity() {
                    match window.get_intensity().parse::<f64>() {
                        Ok(value) => Some(value),
                        Err(_) => {
                            window.set_message("Enter a valid brightness.".into());
                            return;
                        }
                    }
                } else {
                    None
                };
                if session.document_generation() != target.generation {
                    window.set_message("Map changed. Open this picker again.".into());
                    return;
                }
                let result = crate::color_ui::read(window).and_then(|color| {
                    session.apply_entity_color(
                        Actor::User,
                        target.id,
                        &target.field.key,
                        editor_core::color::Input {
                            space: editor_core::color::Space::Rgb1,
                            channels: color.rgb1,
                        },
                        intensity,
                        Some(&target.field),
                    )
                });
                match result {
                    Ok(()) => {
                        let _ = window.hide();
                    }
                    Err(error) => window.set_message(error.into()),
                }
            });
        }
    });
}

pub(super) fn show_color_window(app: &AppWindow, ui: &SharedUi, key: &str) {
    if ui.borrow().color_window.is_none() {
        let window = match ColorWindow::new() {
            Ok(window) => window,
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        };
        bind_color_actions(&window, &file_access(ui), {
            let ui = Rc::downgrade(ui);
            move || ui.upgrade().and_then(|ui| ui.borrow().color_target.clone())
        });
        ui.borrow_mut().color_window = Some(window);
    }
    let shared = session_of(ui);
    let mut session = lock(&shared);
    let Some(id) = inspected_entity(app, &mut session) else {
        return;
    };
    let Ok(inspector) = session.entity_inspector(id) else {
        return;
    };
    let Some(field) = inspector
        .properties
        .into_iter()
        .find(|field| field.key == key)
    else {
        return;
    };
    if field.color.is_none() || field.read_only {
        return;
    }
    let generation = session.document_generation();
    drop(session);
    let window = ui.borrow().color_window.as_ref().unwrap().clone_strong();
    if let Err(error) = crate::color_ui::load(&window, &field.kind, &field.value) {
        app.set_message(error.into());
        return;
    }
    crate::color_ui::refresh_palette(&window, &lock(&shared));
    window.set_field_label(field.label.clone().into());
    window.set_has_intensity(field.intensity.is_some());
    window.set_intensity(field.intensity.unwrap_or_default().to_string().into());
    window.set_brightness(widget_number(field.intensity.unwrap_or_default()));
    window.set_message("".into());
    ui.borrow_mut().color_target = Some(Rc::new(ColorTarget {
        id,
        generation,
        field,
    }));
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}

pub(super) fn single_selected_entity(session: &Session) -> Option<u32> {
    match session.selection().first() {
        Some(ObjectId::Entity(n)) if session.selection().len() == 1 => Some(*n),
        _ => None,
    }
}

pub(super) fn show_bulk_entities_window(app: &AppWindow, ui: &SharedUi, move_to_world: bool) {
    if ui.borrow().bulk_entities.is_none() {
        match bulk_entities_ui::Controller::new(&file_access(ui)) {
            Ok(controller) => ui.borrow_mut().bulk_entities = Some(controller),
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        }
    }
    let shared = session_of(ui);
    let Some(mut session) = inspector_session(app, &shared) else {
        return;
    };
    let ids = session.selected_ids();
    if let Err(error) =
        ui.borrow()
            .bulk_entities
            .as_ref()
            .unwrap()
            .show(&mut session, &ids, move_to_world)
    {
        app.set_message(error.into());
    }
}

pub(super) fn show_connection_batch_window(app: &AppWindow, ui: &SharedUi) {
    if ui.borrow().connection_batch_window.is_none() {
        match ConnectionBatchWindow::new() {
            Ok(window) => {
                connection_ui::bind_batch_with_access(&window, &file_access(ui));
                ui.borrow_mut().connection_batch_window = Some(window);
            }
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        }
    }
    let window = ui
        .borrow()
        .connection_batch_window
        .as_ref()
        .unwrap()
        .clone_strong();
    let shared = session_of(ui);
    connection_ui::load_batch_selection(&window, &lock(&shared));
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}

pub(super) fn show_bulk_rename_window(app: &AppWindow, ui: &SharedUi) {
    if !super::typed_property::rename_decided(app, ui) {
        return;
    }
    if ui.borrow().bulk_rename.is_none() {
        match bulk_rename_ui::Controller::new_with_access(&file_access(ui)) {
            Ok(controller) => ui.borrow_mut().bulk_rename = Some(controller),
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        }
    }
    let shared = session_of(ui);
    let mut session = lock(&shared);
    if let Err(error) = ui
        .borrow()
        .bulk_rename
        .as_ref()
        .unwrap()
        .initialize(&mut session)
    {
        app.set_message(error.into());
        return;
    }
    let window = ui
        .borrow()
        .bulk_rename
        .as_ref()
        .unwrap()
        .window
        .clone_strong();
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}
