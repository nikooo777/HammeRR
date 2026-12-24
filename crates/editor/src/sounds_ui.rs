use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use slint::{ComponentHandle, Model};

use crate::{
    SoundBrowserWindow, SoundChoiceRow,
    asset_catalog::{self, ALL, PAGE_SIZE},
    runtime::{DocumentAccess, DocumentContinuation, SharedSession, lock},
    session::{Actor, Session},
};
use editor_core::session::outside_changes::CHANGED_JUST_NOW;

type Choice = (u64, String, usize, u64);

pub struct Controller {
    pub window: SoundBrowserWindow,
    token: Rc<Cell<Option<u64>>>,
    seen: Rc<RefCell<Option<Choice>>>,
    dirty: Rc<Cell<bool>>,
    fields: Rc<RefCell<Vec<String>>>,
    owned_playback: Rc<Cell<Option<u64>>>,
    displayed_playback: Rc<Cell<Option<u64>>>,
}

fn admitted(
    window: &slint::Weak<SoundBrowserWindow>,
    target: &DocumentContinuation,
    body: impl FnOnce(SoundBrowserWindow, &SharedSession),
) {
    let Some(window) = window.upgrade() else {
        return;
    };
    let result = target.upgrade().and_then(|target| {
        target.with_shared(|shared| {
            body(window.clone_strong(), shared);
            Ok(())
        })
    });
    if let Err(error) = result {
        window.set_can_apply(false);
        window.set_message(error.into());
    }
}

fn choice(report: &serde_json::Value) -> Option<Choice> {
    let sound = &report["sound"];
    (!sound.is_null()).then(|| {
        (
            report["token"].as_u64().unwrap(),
            sound["value"].as_str().unwrap().into(),
            sound["variant"].as_u64().unwrap() as usize,
            report["choice_sequence"].as_u64().unwrap(),
        )
    })
}

fn stop_owned_preview(session: &mut Session, owned: &Cell<Option<u64>>) -> Result<(), String> {
    if let Some(token) = owned.get() {
        if session.sound_preview_status()["token"].as_u64() == Some(token) {
            session.stop_sound_preview(token)?;
        }
        owned.set(None);
    }
    Ok(())
}

fn present_target(window: &SoundBrowserWindow, report: &serde_json::Value) {
    let count = report["count"].as_u64().unwrap();
    let label = report["label"]
        .as_str()
        .filter(|label| !label.is_empty())
        .or_else(|| report["key"].as_str())
        .unwrap_or("Choose a sound field");
    window.set_target(
        format!(
            "{count} {} · {label}",
            if count == 1 { "entity" } else { "entities" }
        )
        .into(),
    );
    window.set_field_selected(report["key"].is_string());
    window.set_source_summary(if report["key"].is_null() {
        "Choose the sound field to change first".into()
    } else if report["mixed"] == true {
        "They differ now. Your choice applies to all of them".into()
    } else if let Some(value) = report["source_fields"][0]["value"].as_str() {
        if value.is_empty() {
            "Now empty".into()
        } else {
            format!("Now {value}").into()
        }
    } else {
        "Not set now".into()
    });
}

fn reset_choice(
    window: &SoundBrowserWindow,
    report: &serde_json::Value,
    fields: &RefCell<Vec<String>>,
    seen: &RefCell<Option<Choice>>,
) {
    present_target(window, report);
    let mut keys = Vec::new();
    let mut labels = Vec::new();
    if report["key"].is_null() {
        keys.push(String::new());
        labels.push("Choose a sound field…".into());
    }
    for field in report["available_fields"].as_array().unwrap() {
        let key = field["key"].as_str().unwrap();
        let label = field["label"]
            .as_str()
            .filter(|label| !label.is_empty())
            .unwrap_or(key);
        keys.push(key.to_owned());
        labels.push(format!("{label} ({key})").into());
    }
    let index = report["key"]
        .as_str()
        .and_then(|key| keys.iter().position(|candidate| candidate == key))
        .unwrap_or(0);
    *fields.borrow_mut() = keys;
    window.set_field_labels(slint::ModelRc::new(slint::VecModel::from(labels)));
    window.set_field_index(index as i32);
    window.set_value(report["value"].as_str().unwrap_or("").into());
    window.set_variant(0);
    window.set_waves(Default::default());
    window.set_details("".into());
    window.set_script_info("".into());
    window.set_can_apply(false);
    *seen.borrow_mut() = None;
    window.set_message("".into());
    window.set_hint("".into());
}

fn present(
    window: &SoundBrowserWindow,
    report: &serde_json::Value,
    seen: &RefCell<Option<Choice>>,
) {
    present_target(window, report);
    let Some(key) = choice(report) else {
        return;
    };
    let sound = &report["sound"];
    window.set_value(key.1.clone().into());
    window.set_variant(key.2 as i32);
    window.set_waves(slint::ModelRc::new(slint::VecModel::from(
        sound["waves"]
            .as_array()
            .unwrap()
            .iter()
            .map(|wave| wave.as_str().unwrap().into())
            .collect::<Vec<slint::SharedString>>(),
    )));
    let mut details = vec![sound["codec"].as_str().unwrap().to_owned()];
    if let Some(channels) = sound["channels"].as_u64() {
        details.push(match channels {
            1 => "Mono".into(),
            2 => "Stereo".into(),
            _ => format!("{channels} channels"),
        });
    }
    if let Some(rate) = sound["sample_rate"].as_u64() {
        details.push(format!("{:.1} kHz", rate as f64 / 1000.0));
    }
    if let Some(duration) = sound["duration"].as_f64() {
        details.push(format!("{duration:.2} s"));
    }
    details.push(format!(
        "{:.1} KiB",
        sound["encoded_bytes"].as_u64().unwrap() as f64 / 1024.0
    ));
    window.set_details(details.join(" · ").into());
    let script = [
        ("source", "Script"),
        ("channel", "Game channel"),
        ("volume", "Game volume"),
        ("pitch", "Game pitch"),
        ("sound_level", "Game level"),
    ]
    .into_iter()
    .filter_map(|(key, label)| sound[key].as_str().map(|value| format!("{label}: {value}")))
    .collect::<Vec<_>>()
    .join("\n");
    let audio_source = &sound["audio_source"];
    let source = audio_source["mount"].as_str().map(|mount| {
        format!(
            "Found in: {} · {mount}",
            audio_source["kind"].as_str().unwrap_or("unknown")
        )
    });
    window.set_script_info(
        [Some(script).filter(|text| !text.is_empty()), source]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n")
            .into(),
    );
    window.set_can_apply(true);
    window.set_message("".into());
    window.set_hint(
        if sound["kind"] == "script" && window.get_waves().row_count() > 1 {
            "The game picks a random variant"
        } else {
            ""
        }
        .into(),
    );
    *seen.borrow_mut() = Some(key);
}

fn inspect(
    window: &SoundBrowserWindow,
    session: &mut Session,
    token: Option<u64>,
    seen: &RefCell<Option<Choice>>,
    dirty: &Cell<bool>,
) {
    let result = token
        .ok_or("Reopen the sound browser".to_owned())
        .and_then(|token| {
            session.choose_sound(
                token,
                &window.get_value(),
                window.get_variant().max(0) as usize,
            )
        });
    match result {
        Ok(report) => {
            dirty.set(false);
            present(window, &report, seen);
        }
        Err(error) => {
            dirty.set(true);
            window.set_can_apply(false);
            window.set_details("".into());
            window.set_script_info("".into());
            window.set_waves(Default::default());
            window.set_message(error.into());
        }
    }
}

fn load_catalog(window: &SoundBrowserWindow, session: &mut Session, start: usize) {
    let group = window.get_group().to_string();
    let report = match session.browse_sounds(&window.get_query(), &group, start, PAGE_SIZE) {
        Ok(report) => report,
        Err(error) => {
            window.set_rows(Default::default());
            window.set_total(0);
            window.set_catalog_label("The sound list is unavailable".into());
            window.set_message(error.into());
            return;
        }
    };
    if !asset_catalog::has_group(&report, &group) {
        window.set_group(ALL.into());
        load_catalog(window, session, 0);
        return;
    }
    window.set_groups(asset_catalog::report_group_rows(&report));
    let rows = report["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let value = row["value"].as_str().unwrap();
            let is_file = row["kind"] == "file";
            let (folder, name) = value.rsplit_once('/').unwrap_or(("", value));
            SoundChoiceRow {
                value: value.into(),
                name: if is_file { name } else { value }.into(),
                detail: if is_file {
                    folder
                } else {
                    row["source"].as_str().unwrap_or_default()
                }
                .into(),
            }
        })
        .collect();
    window.set_rows(asset_catalog::extend_rows(window.get_rows(), start, rows));
    let total = asset_catalog::total(&report);
    window.set_total(total as i32);
    window.set_catalog_label(asset_catalog::count_label(total, "sound", "sounds"));
    if let Some(warning) = report["warnings"]
        .as_array()
        .unwrap()
        .first()
        .and_then(|warning| warning.as_str())
    {
        window.set_message(warning.into());
    }
}

impl Controller {
    pub fn new_with_access(access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let target = access.downgrade();
        let window = SoundBrowserWindow::new()?;
        let token = Rc::new(Cell::new(None));
        let seen = Rc::new(RefCell::new(None));
        let dirty = Rc::new(Cell::new(false));
        let fields = Rc::new(RefCell::new(Vec::<String>::new()));
        let owned_playback = Rc::new(Cell::new(None::<u64>));
        let displayed_playback = Rc::new(Cell::new(None::<u64>));
        window.on_search({
            let (window, target) = (window.as_weak(), target.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    load_catalog(&window, &mut lock(shared), 0);
                })
            }
        });
        window.on_load_more({
            let (window, target) = (window.as_weak(), target.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    let start = window.get_rows().row_count();
                    load_catalog(&window, &mut lock(shared), start);
                })
            }
        });
        window.on_field_changed({
            let (window, target, token, fields, seen, dirty) = (
                window.as_weak(),
                target.clone(),
                token.clone(),
                fields.clone(),
                seen.clone(),
                dirty.clone(),
            );
            move |index| {
                admitted(&window, &target, |window, shared| {
                    let result = token
                        .get()
                        .ok_or("Reopen the sound browser".to_owned())
                        .and_then(|current| {
                            let key = fields
                                .borrow()
                                .get(index.max(0) as usize)
                                .cloned()
                                .ok_or("Choose a sound field")?;
                            lock(shared).set_sound_choice_field(current, &key)
                        });
                    match result {
                        Ok(report) => {
                            let next = report["token"].as_u64();
                            if token.get() != next {
                                token.set(next);
                                dirty.set(false);
                                reset_choice(&window, &report, &fields, &seen);
                            }
                        }
                        Err(error) => {
                            dirty.set(true);
                            window.set_can_apply(false);
                            if let Some(current) = token.get()
                                && let Ok(report) = lock(shared).sound_choice(current)
                            {
                                let index = report["key"]
                                    .as_str()
                                    .and_then(|key| {
                                        fields
                                            .borrow()
                                            .iter()
                                            .position(|candidate| candidate == key)
                                    })
                                    .unwrap_or(0);
                                window.set_field_index(index as i32);
                            }
                            window.set_message(error.into());
                        }
                    }
                })
            }
        });
        window.on_inspect({
            let (window, target, token, seen, dirty) = (
                window.as_weak(),
                target.clone(),
                token.clone(),
                seen.clone(),
                dirty.clone(),
            );
            move || {
                admitted(&window, &target, |window, shared| {
                    inspect(&window, &mut lock(shared), token.get(), &seen, &dirty)
                })
            }
        });
        window.on_variant_changed({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    window.invoke_inspect();
                }
            }
        });
        window.on_choose({
            let window = window.as_weak();
            move |value| {
                let Some(window) = window.upgrade() else {
                    return;
                };
                window.set_value(value);
                window.set_variant(0);
                window.invoke_inspect();
            }
        });
        window.on_invalidate({
            let (window, dirty) = (window.as_weak(), dirty.clone());
            move || {
                let Some(window) = window.upgrade() else {
                    return;
                };
                dirty.set(true);
                window.set_can_apply(false);
                window.set_message("Press Check to look up this sound.".into());
            }
        });
        window.on_volume_changed({
            let (window, target) = (window.as_weak(), target.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    if let Err(error) =
                        lock(shared).set_sound_preview_volume(window.get_volume() / 100.0)
                    {
                        window.set_message(error.into());
                    }
                })
            }
        });
        window.on_play({
            let (window, target, owned) =
                (window.as_weak(), target.clone(), owned_playback.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    match lock(shared).play_sound_preview(
                        &window.get_value(),
                        window.get_variant().max(0) as usize,
                        None,
                    ) {
                        Ok(report) => owned.set(report["token"].as_u64()),
                        Err(error) => window.set_message(error.into()),
                    }
                })
            }
        });
        window.on_stop({
            let (window, target, displayed) =
                (window.as_weak(), target.clone(), displayed_playback.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    if let Some(token) = displayed.get() {
                        match lock(shared).stop_sound_preview(token) {
                            Ok(()) => displayed.set(None),
                            Err(error) => window.set_message(error.into()),
                        }
                    }
                });
            }
        });
        window.on_reload({
            let (window, target) = (window.as_weak(), target.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    lock(shared).reload_sound_assets();
                    window.set_message("Sounds reloaded. Cancel and reopen this choice.".into());
                })
            }
        });
        window.on_apply({
            let (window, target, token, seen, dirty, owned, fields) = (
                window.as_weak(), target.clone(), token.clone(), seen.clone(), dirty.clone(), owned_playback.clone(), fields.clone(),
            );
            move || {
                admitted(&window, &target, |window, shared| {
                    let result = token.get().ok_or("Reopen the sound browser".to_owned()).and_then(|current| {
                        if dirty.get() {
                            return Err("Inspect the sound value before Use sound".into());
                        }
                        let mut session = lock(shared);
                        let report = session.sound_choice(current)?;
                        if *seen.borrow() != choice(&report) {
                            present(&window, &report, &seen);
                            return Ok(false);
                        }
                        let selected_field = fields.borrow().get(window.get_field_index().max(0) as usize).cloned();
                        if selected_field.as_deref() != report["key"].as_str() {
                            return Err("Choose and inspect the sound field before Use sound".into());
                        }
                        let sound = &report["sound"];
                        if sound["value"].as_str() != Some(window.get_value().as_str())
                            || sound["variant"].as_u64() != Some(window.get_variant().max(0) as u64)
                        {
                            return Err("Inspect the sound value before Use sound".into());
                        }
                        session.apply_sound_choice(Actor::User, current)?;
                        token.set(None);
                        window.set_can_apply(false);
                        stop_owned_preview(&mut session, &owned).map_err(|error| format!("Sound assignment applied, but audition cleanup failed: {error}"))?;
                        window.hide().map_err(|error| format!("Sound assignment applied, but the window could not be hidden: {error}"))?;
                        Ok(true)
                    });
                    match result {
                        Ok(true) => (),
                        Ok(false) => window.set_message("Sound choice changed. Review it before Use sound.".into()),
                        Err(error) => {
                            window.set_can_apply(error == CHANGED_JUST_NOW);
                            window.set_message(error.into());
                        }
                    }
                })
            }
        });
        window.on_cancel({
            let (window, target, token, owned) = (
                window.as_weak(),
                target.clone(),
                token.clone(),
                owned_playback.clone(),
            );
            move || {
                let Some(local_window) = window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        if let Some(current) = token.get() {
                            session.cancel_sound_choice(current)?;
                            token.set(None);
                        }
                        stop_owned_preview(session, &owned).map_err(|error| {
                            format!("Sound choice closed, but audition cleanup failed: {error}")
                        })?;
                        local_window.hide().map_err(|error| {
                            format!(
                                "Sound choice closed, but the window could not be hidden: {error}"
                            )
                        })
                    })
                });
                if let Err(error) = result {
                    local_window.set_can_apply(false);
                    local_window.set_message(error.into());
                }
            }
        });
        window.window().on_close_requested({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    window.invoke_cancel();
                }
                slint::CloseRequestResponse::KeepWindowShown
            }
        });
        Ok(Self {
            window,
            token,
            seen,
            dirty,
            fields,
            owned_playback,
            displayed_playback,
        })
    }

    pub fn initialize_selected(&self, session: &mut Session, key: &str) -> Result<(), String> {
        let ids = session.whole_entity_targets(&session.selected_ids())?;
        if ids.len() == 1 && !key.is_empty() {
            self.initialize(session, ids[0], key)
        } else {
            self.initialize_many(session, &ids, (!key.is_empty()).then_some(key))
        }
    }

    pub fn initialize(&self, session: &mut Session, id: u32, key: &str) -> Result<(), String> {
        self.initialize_many(session, &[id], Some(key))
    }

    pub fn initialize_many(
        &self,
        session: &mut Session,
        ids: &[u32],
        key: Option<&str>,
    ) -> Result<(), String> {
        stop_owned_preview(session, &self.owned_playback)?;
        let report = session.begin_sound_choices(ids, key, true)?;
        self.token.set(report["token"].as_u64());
        self.dirty.set(false);
        reset_choice(&self.window, &report, &self.fields, &self.seen);
        self.window.set_query("".into());
        self.window.set_group(ALL.into());
        load_catalog(&self.window, session, 0);
        if !report["sound"].is_null() {
            present(&self.window, &report, &self.seen);
        } else if report["key"].is_string() && !self.window.get_value().is_empty() {
            inspect(
                &self.window,
                session,
                self.token.get(),
                &self.seen,
                &self.dirty,
            );
        }
        self.refresh_playback(session);
        Ok(())
    }

    pub fn refresh(&self, session: &mut Session) {
        self.window
            .set_volume(session.sound_preview_volume() * 100.0);
        if let Some(token) = self.token.get() {
            match session.sound_choice(token) {
                Ok(report) => {
                    if self.dirty.get() {
                        self.window.set_can_apply(false);
                    } else if *self.seen.borrow() != choice(&report) {
                        present(&self.window, &report, &self.seen);
                    }
                }
                Err(error) => {
                    self.window.set_can_apply(false);
                    self.window.set_message(error.into());
                }
            }
        }
    }

    pub fn refresh_playback(&self, session: &mut Session) {
        let report = session.sound_preview_status();
        self.displayed_playback.set(report["token"].as_u64());
        self.window.set_can_stop(!report["token"].is_null());
        self.window
            .set_playback(match report["state"].as_str().unwrap() {
                "idle" => "".into(),
                "failed" if report["error"].is_string() => {
                    format!("Preview failed: {}", report["error"].as_str().unwrap()).into()
                }
                state => format!(
                    "{} · {}",
                    state,
                    report["sound"]["value"].as_str().unwrap_or("")
                )
                .into(),
            });
        self.window
            .set_volume(session.sound_preview_volume() * 100.0);
    }
}
