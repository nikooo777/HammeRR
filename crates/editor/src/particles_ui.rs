use crate::{
    ParticleBrowserWindow, ParticleChoiceRow,
    asset_catalog::{self, ALL, PAGE_SIZE},
    runtime::{DocumentAccess, DocumentContinuation, SharedSession, lock},
    session::{Actor, Session},
};
use editor_core::session::outside_changes::CHANGED_JUST_NOW;
use slint::{ComponentHandle, Model};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type Choice = (u64, String);

pub struct Controller {
    pub window: ParticleBrowserWindow,
    token: Rc<Cell<Option<u64>>>,
    seen: Rc<RefCell<Option<Choice>>>,
}

fn admitted(
    window: &slint::Weak<ParticleBrowserWindow>,
    target: &DocumentContinuation,
    body: impl FnOnce(ParticleBrowserWindow, &SharedSession),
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
    (!report["particle"].is_null()).then(|| {
        (
            report["token"].as_u64().unwrap(),
            report["particle"]["name"].as_str().unwrap().into(),
        )
    })
}

fn present_targets(window: &ParticleBrowserWindow, report: &serde_json::Value) {
    let count = report["count"].as_u64().unwrap();
    window.set_target(
        format!(
            "{count} {} · {}{}",
            if count == 1 { "entity" } else { "entities" },
            report["label"].as_str().unwrap(),
            if report["mixed"]["effect_name"] == true {
                " · They differ now. Your choice applies to all of them"
            } else {
                ""
            }
        )
        .into(),
    );
    let values = report["source_fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| {
            let value = match source["value"].as_str() {
                None => "Not set".to_owned(),
                Some("") => "Empty".to_owned(),
                Some(value) => value.to_owned(),
            };
            format!(
                "{} · {value}{}",
                source["entity"].as_str().unwrap(),
                if source["hidden"] == true {
                    " · hidden in map"
                } else if source["editor_hidden"] == true {
                    " · hidden in editor"
                } else {
                    ""
                }
            )
            .into()
        })
        .collect::<Vec<slint::SharedString>>();
    window.set_source_values(slint::ModelRc::new(slint::VecModel::from(values)));
}

fn present(
    window: &ParticleBrowserWindow,
    report: &serde_json::Value,
    seen: &RefCell<Option<Choice>>,
) {
    present_targets(window, report);
    let Some(key) = choice(report) else {
        return;
    };
    let particle = &report["particle"];
    window.set_value(key.1.clone().into());
    let mut details = vec![
        format!("File: {}", particle["source"].as_str().unwrap()),
        format!(
            "Material: {}",
            particle["material"].as_str().unwrap_or("Unspecified")
        ),
        format!("Maximum particles: {}", particle["max_particles"]),
        format!(
            "Precached: {}",
            if particle["precache"] == true {
                "Yes"
            } else {
                "No"
            }
        ),
    ];
    for (field, label) in [
        ("renderers", "Renderers"),
        ("emitters", "Emitters"),
        ("initializers", "Initializers"),
        ("operators", "Operators"),
        ("forces", "Forces"),
        ("constraints", "Constraints"),
    ] {
        let names = particle["functions"][field]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect::<Vec<_>>();
        if !names.is_empty() {
            details.push(format!("{label} ({})\n{}", names.len(), names.join("\n")));
        }
    }
    let children = particle["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect::<Vec<_>>();
    if !children.is_empty() {
        details.push(format!(
            "Child systems ({})\n{}",
            children.len(),
            children.join("\n")
        ));
    }
    details.push(format!(
        "{} elements · {:.1} KiB",
        particle["elements"],
        particle["encoded_bytes"].as_u64().unwrap() as f64 / 1024.0
    ));
    window.set_details(details.join("\n\n").into());
    window.set_can_apply(true);
    window.set_message("".into());
    window.set_hint("Set Overlays → Particles to see effects in the viewport".into());
    *seen.borrow_mut() = Some(key);
}

fn load_catalog(window: &ParticleBrowserWindow, session: &mut Session, start: usize) {
    let group = window.get_group().to_string();
    let report = match session.browse_particles(&window.get_query(), &group, start, PAGE_SIZE) {
        Ok(report) => report,
        Err(error) => {
            window.set_rows(Default::default());
            window.set_total(0);
            window.set_catalog_label("The effect list is unavailable".into());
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
        .map(|row| ParticleChoiceRow {
            name: row["name"].as_str().unwrap().into(),
            detail: format!(
                "{}{}",
                row["source"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("particles/"),
                if row["ambiguous"] == true {
                    " · duplicate name"
                } else {
                    ""
                }
            )
            .into(),
        })
        .collect();
    window.set_rows(asset_catalog::extend_rows(window.get_rows(), start, rows));
    let total = asset_catalog::total(&report);
    window.set_total(total as i32);
    window.set_catalog_label(asset_catalog::count_label(total, "effect", "effects"));
}

impl Controller {
    pub fn new_with_access(access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let target = access.downgrade();
        let window = ParticleBrowserWindow::new()?;
        let token = Rc::new(Cell::new(None));
        let seen = Rc::new(RefCell::new(None));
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
        window.on_choose({
            let (window, target, token, seen) = (
                window.as_weak(),
                target.clone(),
                token.clone(),
                seen.clone(),
            );
            move |name| {
                admitted(&window, &target, |window, shared| {
                    let result = token
                        .get()
                        .ok_or("Reopen the particle browser".to_owned())
                        .and_then(|token| lock(shared).choose_particle(token, &name));
                    match result {
                        Ok(report) => present(&window, &report, &seen),
                        Err(error) => {
                            window.set_can_apply(false);
                            window.set_message(error.into());
                        }
                    }
                })
            }
        });
        window.on_reload({
            let (window, target) = (window.as_weak(), target.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    lock(shared).reload_particle_assets();
                    window.set_can_apply(false);
                    window.set_message("Particles reloaded. Cancel and reopen this choice.".into());
                })
            }
        });
        window.on_apply({
            let (window, target, token, seen) = (
                window.as_weak(),
                target.clone(),
                token.clone(),
                seen.clone(),
            );
            move || {
                admitted(&window, &target, |window, shared| {
                    let result = token
                        .get()
                        .ok_or("Reopen the particle browser".to_owned())
                        .and_then(|token| {
                            let mut session = lock(shared);
                            let report = session.particle_choice(token)?;
                            if *seen.borrow() != choice(&report) {
                                present(&window, &report, &seen);
                                return Ok(false);
                            }
                            session.apply_particle_choice(Actor::User, token)?;
                            Ok(true)
                        });
                    match result {
                        Ok(true) => {
                            token.set(None);
                            window.set_can_apply(false);
                            if let Err(error) = window.hide() {
                                window.set_message(format!("The particle choice is applied, but the window could not be hidden: {error}").into());
                            }
                        }
                        Ok(false) => window
                            .set_message("Particle choice changed. Review it before Apply.".into()),
                        Err(error) => {
                            window.set_can_apply(error == CHANGED_JUST_NOW);
                            window.set_message(error.into());
                        }
                    }
                })
            }
        });
        window.on_cancel({
            let (window, target, token) = (window.as_weak(), target.clone(), token.clone());
            move || {
                let Some(local_window) = window.upgrade() else {
                    return;
                };
                let result = target.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        if let Some(current) = token.get() {
                            session.cancel_particle_choice(current)?;
                            token.set(None);
                        }
                        local_window.hide().map_err(|error| {
                            format!("The particle choice is closed, but the window could not be hidden: {error}")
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
        })
    }

    pub fn initialize_selected(&self, session: &mut Session) -> Result<(), String> {
        let ids = session.whole_entity_targets(&session.selected_ids())?;
        self.initialize_many(session, &ids)
    }

    pub fn initialize_many(&self, session: &mut Session, ids: &[u32]) -> Result<(), String> {
        let report = session.begin_particle_choices(ids, true)?;
        self.token.set(report["token"].as_u64());
        *self.seen.borrow_mut() = None;
        present_targets(&self.window, &report);
        self.window.set_query("".into());
        self.window.set_group(ALL.into());
        self.window
            .set_value(report["value"].as_str().unwrap_or("").into());
        self.window.set_details("".into());
        self.window.set_can_apply(false);
        self.window.set_message("".into());
        self.window.set_hint("".into());
        load_catalog(&self.window, session, 0);
        if !report["particle"].is_null() {
            present(&self.window, &report, &self.seen);
        } else if report["mixed"]["effect_name"] != true && !self.window.get_value().is_empty() {
            match session
                .choose_particle(report["token"].as_u64().unwrap(), &self.window.get_value())
            {
                Ok(report) => present(&self.window, &report, &self.seen),
                Err(error) => self.window.set_message(error.into()),
            }
        }
        Ok(())
    }

    pub fn refresh(&self, session: &Session) {
        if let Some(token) = self.token.get() {
            match session.particle_choice(token) {
                Ok(report) => {
                    if *self.seen.borrow() != choice(&report) {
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
}
