use map_core::references::{BulkRenamePlan, Location, Reach, Reference};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::collections::BTreeMap;

use crate::runtime::{DocumentAccess, DocumentContinuation};
use crate::session::{Actor, Session};
use crate::{BulkRenameNameRow, BulkRenameReferenceRow, BulkRenameWindow};

pub struct Controller {
    pub window: BulkRenameWindow,
}

fn token(window: &BulkRenameWindow) -> Result<u64, String> {
    window
        .get_draft_token()
        .parse()
        .map_err(|_| "Close this window and select the entities again".into())
}

fn failed(window: &BulkRenameWindow, error: String) {
    window.set_can_apply(false);
    window.set_status(error.into());
}

fn reference_field(session: &Session, reference: &Reference) -> String {
    match &reference.location {
        Location::Property { key, .. } => key.clone(),
        Location::Connection {
            index,
            output,
            field,
        } => {
            let input = session
                .document()
                .entity(reference.source)
                .and_then(|entity| entity.connections.as_ref()?.get(*index))
                .and_then(|connection| connection.fields().nth(1))
                .unwrap_or_default();
            if *field == 0 {
                format!("{output} → {input}")
            } else {
                format!("{output} → {input} parameter")
            }
        }
    }
}

fn fill_names(window: &BulkRenameWindow, name: impl Fn(usize) -> String) {
    let names = window.get_names();
    for (index, mut row) in names.iter().enumerate() {
        row.new_name = name(index).into();
        names.set_row_data(index, row);
    }
    window.invoke_names_edited();
    window.invoke_preview();
}

fn shared_names(plan: &BulkRenamePlan, session: &Session) -> String {
    let renamed = plan
        .names
        .iter()
        .map(|name| (name.entity, name.new_name.as_str()))
        .collect::<BTreeMap<_, _>>();
    let mut holders = BTreeMap::<String, usize>::new();
    for entity in &session.document().vmf().entities {
        let name = renamed
            .get(&entity.id)
            .copied()
            .or_else(|| entity.properties.get("targetname"))
            .unwrap_or_default();
        *holders.entry(name.to_ascii_lowercase()).or_default() += 1;
    }
    let shared = plan
        .names
        .iter()
        .map(|name| (name.new_name.to_ascii_lowercase(), name.new_name.as_str()))
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .filter(|(key, _)| holders[key] > 1)
        .collect::<Vec<_>>();
    match &shared[..] {
        [] => String::new(),
        [(key, name)] => format!(" · {} entities named {name}", holders[key]),
        _ => format!(" · {} shared names", shared.len()),
    }
}

fn show_plan(window: &BulkRenameWindow, session: &Session, reset_names: bool) {
    window.set_can_apply(false);
    let plan = match token(window).and_then(|token| session.entity_rename_batch_preview(token)) {
        Ok(plan) => plan,
        Err(error) => {
            window.set_ready(false);
            window.set_references(ModelRc::default());
            failed(window, error);
            return;
        }
    };
    window.set_ready(true);
    if reset_names {
        window.set_names(ModelRc::new(VecModel::from(
            plan.names
                .iter()
                .map(|name| BulkRenameNameRow {
                    entity: format!("entity:{}", name.entity).into(),
                    label: session
                        .document()
                        .entity(name.entity)
                        .and_then(|entity| entity.classname())
                        .unwrap_or("unknown class")
                        .into(),
                    old_name: name.old_name.clone().unwrap_or_default().into(),
                    new_name: name.new_name.clone().into(),
                })
                .collect::<Vec<_>>(),
        )));
        window.set_dirty(false);
    }
    let renamed = plan
        .names
        .iter()
        .filter(|name| name.old_name.as_deref() != Some(name.new_name.as_str()))
        .count();
    let rewrites = plan
        .references
        .iter()
        .filter(|change| change.changed)
        .count();
    let review = if plan.error.is_some() {
        String::new()
    } else {
        format!(
            " · {}{}",
            crate::count::count(rewrites, "link to update", "links to update"),
            shared_names(&plan, session)
        )
    };
    window.set_summary(
        format!(
            "{}{review}",
            crate::count::count(renamed, "new name", "new names")
        )
        .into(),
    );
    window.set_references(ModelRc::new(VecModel::from(
        plan.references
            .iter()
            .filter(|change| change.changed || change.reach != Reach::Same)
            .map(|change| {
                let after = plan
                    .names
                    .iter()
                    .filter(|_| change.changed)
                    .find(|name| {
                        name.old_name
                            .as_deref()
                            .is_some_and(|old| old.eq_ignore_ascii_case(&change.reference.target))
                    })
                    .map_or("", |name| name.new_name.as_str());
                BulkRenameReferenceRow {
                    label: format!(
                        "{} · {}",
                        session.rename_entity_label(change.reference.source),
                        reference_field(session, &change.reference)
                    )
                    .into(),
                    before: change.reference.target.clone().into(),
                    after: after.into(),
                    note: if change.reach == Reach::Same {
                        Default::default()
                    } else {
                        change.reason.clone().into()
                    },
                }
            })
            .collect::<Vec<_>>(),
    )));
    window.set_can_apply(plan.error.is_none() && renamed > 0 && !window.get_dirty());
    window.set_status(plan.error.unwrap_or_default().into());
}

fn with_session(
    window: &slint::Weak<BulkRenameWindow>,
    access: &DocumentContinuation,
    action: impl FnOnce(&BulkRenameWindow, &mut Session) -> Result<(), String>,
) {
    let Some(window) = window.upgrade() else {
        return;
    };
    let result = access
        .upgrade()
        .and_then(|access| access.with_session(|session| action(&window, session)));
    if let Err(error) = result {
        failed(&window, error);
    }
}

impl Controller {
    pub fn new_with_access(access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let window = BulkRenameWindow::new()?;
        window.on_names_edited({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    window.set_dirty(true);
                    window.set_can_apply(false);
                    window.set_references(ModelRc::default());
                    window.set_status("".into());
                }
            }
        });
        window.on_number_names({
            let window = window.as_weak();
            move |base| {
                let base = base.trim().trim_end_matches('_');
                if let Some(window) = window.upgrade().filter(|_| !base.is_empty()) {
                    fill_names(&window, |index| format!("{base}_{}", index + 1));
                }
            }
        });
        window.on_same_name({
            let window = window.as_weak();
            move |name| {
                let name = name.trim();
                if let Some(window) = window.upgrade().filter(|_| !name.is_empty()) {
                    fill_names(&window, |_| name.to_owned());
                }
            }
        });
        window.on_preview({
            let (window, access) = (window.as_weak(), access.downgrade());
            move || {
                with_session(&window, &access, |window, session| {
                    let names = window
                        .get_names()
                        .iter()
                        .map(|row| {
                            let id = row
                                .entity
                                .strip_prefix("entity:")
                                .ok_or("Close this window and select the entities again")?
                                .parse()
                                .map_err(|_| "Close this window and select the entities again")?;
                            Ok((id, row.new_name.to_string()))
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    let token = session.update_entity_rename_batch(token(window)?, &names)?;
                    window.set_draft_token(token.to_string().into());
                    show_plan(window, session, true);
                    Ok(())
                })
            }
        });
        window.on_apply({
            let (window, access) = (window.as_weak(), access.downgrade());
            move || {
                with_session(&window, &access, |window, session| {
                    if window.get_dirty() {
                        return Err("Preview before Apply renames".into());
                    }
                    session.commit_entity_rename_batch(Actor::User, token(window)?)?;
                    window.set_draft_token("".into());
                    window.hide().map_err(|error| error.to_string())
                })
            }
        });
        window.on_cancel({
            let (window, access) = (window.as_weak(), access.downgrade());
            move || {
                with_session(&window, &access, |window, session| {
                    if !window.get_draft_token().is_empty() {
                        session.cancel_entity_rename_batch(token(window)?)?;
                        window.set_draft_token("".into());
                    }
                    window
                        .hide()
                        .map_err(|error| format!("The window could not be closed: {error}"))
                });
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
        Ok(Self { window })
    }

    pub fn initialize(&self, session: &mut Session) -> Result<(), String> {
        let token = session.begin_entity_rename_batch(&[])?;
        self.window.set_draft_token(token.to_string().into());
        self.window.set_common_name("".into());
        show_plan(&self.window, session, true);
        Ok(())
    }

    pub fn refresh(&self, session: &Session) {
        show_plan(&self.window, session, false);
    }
}
