use std::{cell::RefCell, rc::Rc};

use editor_core::shortcuts::{
    Binding, Bindings, Chord, Command, CommandRow, LOGICAL_KEYS, PHYSICAL_KEYS, Snapshot,
    canonical_key,
};
use slint::{ComponentHandle, Model, VecModel};

use crate::{
    AppWindow, PreferencesWindow, ShortcutBinding, ShortcutLabels, ShortcutPrefs, ShortcutRow,
    ShortcutStroke,
    runtime::DocumentAccess,
    session::{Actor, Session},
};

struct Form {
    bindings: Bindings,
    rows: Rc<VecModel<ShortcutRow>>,
    selected: Command,
    snapshot: String,
    dirty: bool,
    edit_error: Option<String>,
}

pub struct Controller {
    window: PreferencesWindow,
    form: Rc<RefCell<Form>>,
}

fn key_model(keys: &[&str]) -> slint::ModelRc<slint::SharedString> {
    Rc::new(VecModel::from(
        std::iter::once("Choose key")
            .chain(keys.iter().copied())
            .map(Into::into)
            .collect::<Vec<_>>(),
    ))
    .into()
}

fn load_stroke(chord: Option<&Chord>) -> ShortcutStroke {
    chord.map_or_else(ShortcutStroke::default, |chord| ShortcutStroke {
        key: chord.key.as_str().into(),
        physical: chord.physical,
        control: chord.control,
        shift: chord.shift,
        alt: chord.alt,
        meta: chord.meta,
    })
}

fn load_slot(binding: Option<&Binding>) -> ShortcutBinding {
    let strokes = binding.map(Binding::strokes).unwrap_or_default();
    ShortcutBinding {
        count: strokes.len() as i32,
        first: load_stroke(strokes.first()),
        second: load_stroke(strokes.get(1)),
    }
}

fn load_selected(window: &PreferencesWindow, form: &Form) {
    window.global::<ShortcutPrefs>().set_selected(
        serde_json::to_value(form.selected)
            .unwrap()
            .as_str()
            .unwrap()
            .into(),
    );
    window
        .global::<ShortcutPrefs>()
        .set_selected_label(form.selected.label().into());
    window
        .global::<ShortcutPrefs>()
        .set_selected_camera(form.selected.is_camera());
    show_keys(window, form);
    let slots = form.bindings.slots(form.selected);
    window
        .global::<ShortcutPrefs>()
        .set_primary(load_slot(slots[0].as_ref()));
    window
        .global::<ShortcutPrefs>()
        .set_alternate(load_slot(slots[1].as_ref()));
}

fn show_keys(window: &PreferencesWindow, form: &Form) {
    let slots = form.bindings.slots(form.selected);
    let prefs = window.global::<ShortcutPrefs>();
    prefs.set_primary_text(keys_text(slots[0].as_ref()));
    prefs.set_alternate_text(keys_text(slots[1].as_ref()));
}

fn keys_text(binding: Option<&Binding>) -> slint::SharedString {
    binding.map(Binding::label).unwrap_or_default().into()
}

fn key_name(text: &str) -> slint::SharedString {
    use slint::platform::Key;
    let named = [
        (Key::Backspace, "Backspace"),
        (Key::Tab, "Tab"),
        (Key::Return, "Enter"),
        (Key::Delete, "Delete"),
        (Key::Insert, "Insert"),
        (Key::Home, "Home"),
        (Key::End, "End"),
        (Key::PageUp, "PageUp"),
        (Key::PageDown, "PageDown"),
        (Key::UpArrow, "ArrowUp"),
        (Key::DownArrow, "ArrowDown"),
        (Key::LeftArrow, "ArrowLeft"),
        (Key::RightArrow, "ArrowRight"),
        (Key::F1, "F1"),
        (Key::F2, "F2"),
        (Key::F3, "F3"),
        (Key::F4, "F4"),
        (Key::F5, "F5"),
        (Key::F6, "F6"),
        (Key::F7, "F7"),
        (Key::F8, "F8"),
        (Key::F9, "F9"),
        (Key::F10, "F10"),
        (Key::F11, "F11"),
        (Key::F12, "F12"),
    ]
    .into_iter()
    .find(|(key, _)| slint::SharedString::from(*key) == text)
    .map(|(_, name)| name);
    canonical_key(named.unwrap_or(text))
        .unwrap_or_default()
        .into()
}

fn refresh(window: &PreferencesWindow, session: &Session, form: &RefCell<Form>) {
    refresh_with_snapshot(
        window,
        session,
        &session.keyboard_shortcuts_snapshot(),
        form,
    );
}

fn command_rows(rows: Vec<CommandRow>) -> Vec<ShortcutRow> {
    rows.into_iter()
        .map(|row| ShortcutRow {
            command: serde_json::to_value(row.command)
                .unwrap()
                .as_str()
                .unwrap()
                .into(),
            label: row.label.into(),
            current: row.display.into(),
            factory: row.factory_display.into(),
        })
        .collect()
}

fn refresh_with_snapshot(
    window: &PreferencesWindow,
    session: &Session,
    snapshot: &Snapshot,
    form: &RefCell<Form>,
) {
    let mut current = form.borrow_mut();
    if !current.dirty && current.snapshot != snapshot.stamp() {
        current.bindings = snapshot.current.clone();
        current.snapshot = snapshot.stamp();
        current.edit_error = None;
        load_selected(window, &current);
    }
    match session.find_editor_commands(
        &window.global::<ShortcutPrefs>().get_search(),
        Some(&current.bindings),
    ) {
        Ok(result) => {
            window.global::<ShortcutPrefs>().set_search_error("".into());
            window.global::<ShortcutPrefs>().set_result_count(
                format!("{} of {} commands", result.matched, result.total).into(),
            );
            window
                .global::<ShortcutPrefs>()
                .set_has_matches(!result.commands.is_empty());
            window.global::<ShortcutPrefs>().set_selected_visible(
                result
                    .commands
                    .iter()
                    .any(|row| row.command == current.selected),
            );
            let rows = command_rows(result.commands);
            if rows.len() != current.rows.row_count() {
                current.rows.set_vec(rows);
            } else {
                for (index, row) in rows.into_iter().enumerate() {
                    if current.rows.row_data(index).as_ref() != Some(&row) {
                        current.rows.set_row_data(index, row);
                    }
                }
            }
        }
        Err(error) => window
            .global::<ShortcutPrefs>()
            .set_search_error(error.into()),
    }
    let state = snapshot.report();
    let stale = current.snapshot != snapshot.stamp();
    let validation = current.bindings.clone().validated();
    window.global::<ShortcutPrefs>().set_problem(
        snapshot.error.is_some() || stale || current.edit_error.is_some() || validation.is_err(),
    );
    window.global::<ShortcutPrefs>().set_can_save(
        current.dirty
            && !stale
            && state["ready"] == true
            && validation.is_ok()
            && current.edit_error.is_none(),
    );
    window.global::<ShortcutPrefs>().set_storage(
        format!(
            "Saved in {}",
            state["path"].as_str().unwrap_or("unavailable")
        )
        .into(),
    );
    window.global::<ShortcutPrefs>().set_status(if let Some(error) = &snapshot.error {
        format!("Saved shortcuts unavailable: {error}. The current shortcuts stay active. Click Reload saved, or Restore defaults, before you save.")
    } else if stale {
        "Another window changed the shortcuts. Click Reload saved to load them. This discards your changes here.".into()
    } else if let Some(error) = &current.edit_error {
        error.clone()
    } else if let Err(error) = validation {
        error
    } else if current.dirty {
        "You have unsaved changes.".into()
    } else {
        String::new()
    }.into());
}

fn adopt(window: &PreferencesWindow, session: &Session, form: &RefCell<Form>) {
    let snapshot = session.keyboard_shortcuts_snapshot();
    let mut current = form.borrow_mut();
    current.bindings = snapshot.current.clone();
    current.snapshot = snapshot.stamp();
    current.dirty = false;
    current.edit_error = None;
    load_selected(window, &current);
    drop(current);
    refresh_with_snapshot(window, session, &snapshot, form);
}

fn read_stroke(stroke: ShortcutStroke) -> Chord {
    Chord {
        key: stroke.key.to_string(),
        physical: stroke.physical,
        control: stroke.control,
        shift: stroke.shift,
        alt: stroke.alt,
        meta: stroke.meta,
    }
}

fn read_slot(binding: ShortcutBinding) -> Result<Option<Binding>, String> {
    match binding.count {
        0 => Ok(None),
        1 => Ok(Some(Binding::Single(read_stroke(binding.first)))),
        2 => Ok(Some(Binding::Sequence {
            sequence: [read_stroke(binding.first), read_stroke(binding.second)],
        })),
        _ => Err("Choose one or two key combinations".into()),
    }
}

impl Controller {
    pub fn new(window: &PreferencesWindow, access: &DocumentAccess) -> Self {
        let window = window.clone_strong();
        let bindings = Bindings::default();
        let rows = Rc::new(VecModel::from(command_rows(bindings.command_rows())));
        window
            .global::<ShortcutPrefs>()
            .set_commands(rows.clone().into());
        let form = Rc::new(RefCell::new(Form {
            bindings,
            rows,
            selected: Command::Undo,
            snapshot: String::new(),
            dirty: false,
            edit_error: None,
        }));
        window
            .global::<ShortcutPrefs>()
            .set_logical_keys(key_model(LOGICAL_KEYS));
        window
            .global::<ShortcutPrefs>()
            .set_physical_keys(key_model(PHYSICAL_KEYS));
        window.global::<ShortcutPrefs>().on_filter_commands({
            let (window, target, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                let Some(window) = window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        refresh(&window, session, &form);
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    window.global::<ShortcutPrefs>().set_message(error.into());
                }
            }
        });
        window
            .global::<ShortcutPrefs>()
            .on_name_key(|text| key_name(&text));
        window.global::<ShortcutPrefs>().on_choose({
            let (window, target, form) = (window.as_weak(), access.downgrade(), form.clone());
            move |command| {
                let Some(window) = window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        let command = serde_json::from_value::<Command>(serde_json::Value::String(
                            command.to_string(),
                        ))
                        .map_err(|_| "Choose an available shortcut command")?;
                        form.borrow_mut().selected = command;
                        load_selected(&window, &form.borrow());
                        refresh(&window, session, &form);
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    window.global::<ShortcutPrefs>().set_message(error.into());
                }
            }
        });
        window.global::<ShortcutPrefs>().on_edited({
            let (window, target, form) = (window.as_weak(), access.downgrade(), form.clone());
            move || {
                let Some(window) = window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        let mut current = form.borrow_mut();
                        let command = current.selected;
                        let bindings = read_slot(window.global::<ShortcutPrefs>().get_primary())
                            .and_then(|primary| {
                                read_slot(window.global::<ShortcutPrefs>().get_alternate())
                                    .map(|alternate| [primary, alternate])
                            });
                        match bindings {
                            Ok(bindings) => {
                                *current.bindings.slots_mut(command) = bindings;
                                current.edit_error = None;
                            }
                            Err(error) => current.edit_error = Some(error),
                        }
                        current.dirty = true;
                        show_keys(&window, &current);
                        drop(current);
                        refresh(&window, session, &form);
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    window.global::<ShortcutPrefs>().set_message(error.into());
                }
            }
        });
        for action in ["save", "reload", "reset"] {
            let (callback_window, target, form) =
                (window.as_weak(), access.downgrade(), form.clone());
            let callback = move || {
                let Some(window) = callback_window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        let (snapshot, bindings) = if action == "save" {
                            let current = form.borrow();
                            (current.snapshot.clone(), Some(current.bindings.clone()))
                        } else {
                            (session.shortcuts_stamp(), None)
                        };
                        match session.change_keyboard_shortcuts(Actor::User, &snapshot, action, bindings) {
                            Ok(state) => {
                                adopt(&window, session, &form);
                                window.global::<ShortcutPrefs>().set_message(if state["write_committed"] == true && state["ready"] != true { "Shortcuts were written and activated, but saved storage could not reload. Review its error." } else if action == "reload" && state["stored"] != true { "The default shortcuts are in use." } else if action == "reload" { "Saved shortcuts loaded." } else { "Shortcuts saved." }.into());
                            }
                            Err(error) => {
                                window.global::<ShortcutPrefs>().set_message(error.into());
                                refresh(&window, session, &form);
                            }
                        }
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    window.global::<ShortcutPrefs>().set_message(error.into());
                }
            };
            match action {
                "save" => window.global::<ShortcutPrefs>().on_save(callback),
                "reload" => window.global::<ShortcutPrefs>().on_reload(callback),
                _ => window.global::<ShortcutPrefs>().on_reset(callback),
            }
        }
        Self { window, form }
    }

    pub fn open(&self, session: &Session) {
        if self.window.window().is_visible() {
            refresh(&self.window, session, &self.form);
        } else {
            self.window.global::<ShortcutPrefs>().set_message("".into());
            self.window.global::<ShortcutPrefs>().set_search("".into());
            adopt(&self.window, session, &self.form);
        }
    }

    pub fn refresh(&self, session: &Session) {
        refresh(&self.window, session, &self.form);
    }
}

pub fn refresh_hint(app: &AppWindow, session: &Session) {
    let snapshot = session.keyboard_shortcuts_snapshot();
    app.set_shortcuts_error(snapshot.error.is_some());
    let key = |command| {
        snapshot
            .current
            .slots(command)
            .iter()
            .flatten()
            .next()
            .map(Binding::label)
            .unwrap_or_default()
            .into()
    };
    app.set_keys(ShortcutLabels {
        new_map: key(Command::NewMap),
        open_map: key(Command::OpenMap),
        save_map: key(Command::SaveMap),
        save_map_as: key(Command::SaveMapAs),
        copy: key(Command::Copy),
        cut: key(Command::Cut),
        paste: key(Command::Paste),
        undo: key(Command::Undo),
        redo: key(Command::Redo),
        frame_selection: key(Command::FrameSelection),
        delete: key(Command::DeleteSelection),
        duplicate: key(Command::DuplicateSelection),
        perspective: key(Command::Perspective),
        top: key(Command::Top),
        front: key(Command::Front),
        side: key(Command::Side),
        objects: key(Command::Objects),
        faces: key(Command::Faces),
        show_grid: key(Command::ShowGrid),
        asset_panel: key(Command::AssetPanel),
        snap: key(Command::SnapToGrid),
        tool_textures: key(Command::ToolTextures),
        selection_outlines: key(Command::SelectionOutlines),
        select_tool: key(Command::SelectTool),
        move_tool: key(Command::MoveTool),
        rotate_tool: key(Command::RotateTool),
        scale_tool: key(Command::ScaleTool),
        draw_brush: key(Command::DrawBrush),
        clip: key(Command::ClipMode),
        hide_editor: key(Command::HideSelectionInEditor),
        show_editor_hidden: key(Command::ShowAllEditorHidden),
    });
}
