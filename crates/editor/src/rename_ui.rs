use map_core::references::{Lookup, Reach};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::runtime::{DocumentAccess, DocumentContinuation};
use crate::session::{Actor, Session};
use crate::{RenameRow, RenameWindow};

fn guard(window: &RenameWindow, session: &Session) -> Result<(), String> {
    session.check_rename_draft(
        window
            .get_draft_token()
            .parse()
            .map_err(|_| "Reopen References and rename")?,
    )
}

pub fn refresh(window: &RenameWindow, session: &mut Session) {
    window.set_can_apply(false);
    let _look = session.one_look();
    let shown = session.show_rename_preview(Actor::User);
    window.set_instances_notice(session.instances_notice().unwrap_or_default().into());
    let Some(draft) = session.rename_draft() else {
        window.set_summary("No active rename preview".into());
        clear_rows(window);
        window.set_requires_review(false);
        window.set_message(
            "Rename preview closed. Reopen References and rename to start again.".into(),
        );
        return;
    };
    if draft.batch.is_some() {
        clear_rows(window);
        window.set_message("A selected-entity rename replaced this preview. Cancel and reopen References and rename.".into());
        return;
    }
    window.set_draft_token(draft.token.to_string().into());
    window.set_new_name(draft.new_name.clone().into());
    window.set_rename_group(draft.rename_group);
    window.set_show_details(draft.show_details);
    let plan = match shown {
        Ok(plan) => plan,
        Err(error) => {
            window.set_message(error.into());
            window.set_summary("This preview is stale. Cancel and reopen it.".into());
            clear_rows(window);
            window.set_requires_review(false);
            return;
        }
    };
    let review_is_accepted = session.review_is_accepted(&plan);
    window.set_accept_review(review_is_accepted);
    let entity = session.document().entity(draft.entity).unwrap();
    window.set_entity_label(
        format!(
            "{} · {}",
            session.rename_entity_label(entity.id),
            entity.classname().unwrap_or("unknown class"),
        )
        .into(),
    );
    window.set_old_name(plan.old_name.clone().into());
    window.set_shared_count(session.entities_named(&plan.old_name) as i32);
    window.set_members(
        plan.entities
            .iter()
            .map(|id| {
                let entity = session.document().entity(*id).unwrap();
                let label = format!(
                    "{} · {}",
                    session.rename_entity_label(*id),
                    crate::inspector::title(entity.classname().unwrap_or("Custom entity"))
                );
                if draft.show_details {
                    format!("{label} · entity:{id}")
                } else {
                    label
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
            .into(),
    );
    let changes = plan
        .references
        .iter()
        .filter(|change| change.changed)
        .count();
    let review = plan
        .references
        .iter()
        .filter(|change| change.review)
        .count();
    let widened = plan
        .references
        .iter()
        .filter(|change| change.review && change.changed)
        .count();
    let asks_about_the_build = plan
        .references
        .iter()
        .any(|change| change.review && change.reference.lookup != Lookup::Game);
    window.set_requires_review(review > 0);
    window.set_review_label(
        if widened == 0 {
            "I checked these; leave the highlighted fields as they are".into()
        } else if widened == review && !asks_about_the_build {
            format!(
                "I checked these; let them reach every entity named “{}”",
                plan.new_name
            )
        } else {
            "I checked the highlighted fields".into()
        }
        .into(),
    );
    let proposal = plan.new_name != plan.old_name
        || plan.entities.iter().any(|id| {
            session.document().entity(*id).is_some_and(|entity| {
                entity.properties.get("targetname").unwrap_or_default() != plan.new_name
            })
        });
    window.set_has_proposal(proposal);
    let mut summary = format!(
        "Rename {} {} and update {changes} {}.",
        plan.entities.len(),
        if plan.entities.len() == 1 {
            "entity"
        } else {
            "entities"
        },
        if changes == 1 { "link" } else { "links" },
    );
    if review > 0 {
        summary.push_str(&format!(
            " {review} {} need{} your attention.",
            match (widened == review, review) {
                (true, 1) => "link",
                (true, _) => "links",
                (false, 1) => "field",
                (false, _) => "fields",
            },
            if review == 1 { "s" } else { "" }
        ));
    }
    window.set_summary(summary.into());
    if !proposal {
        window.set_summary(
            format!(
                "{} found.",
                crate::count::count(
                    plan.references.len(),
                    "reference or text match",
                    "references and text matches"
                )
            )
            .into(),
        );
    }
    window.set_can_apply(session.rename_can_apply(&plan));
    window.set_message(
        plan.error
            .clone()
            .unwrap_or_else(|| {
                if plan.new_name == plan.old_name && !window.get_can_apply() && review == 0 {
                    String::new()
                } else if widened > 0 && !review_is_accepted {
                    format!(
                        "{} already named {}. Check the highlighted links before you add this one.",
                        crate::count::count(plan.count_joined(), "entity is", "entities are"),
                        plan.new_name
                    )
                } else if review > 0 && !review_is_accepted {
                    "Check the fields above, then choose whether to keep them unchanged.".into()
                } else if plan.new_name.is_empty() && proposal {
                    "This entity will have no name.".into()
                } else if plan.count_left() > 0 {
                    format!(
                        "Only this entity gets the new name. {} {}.",
                        crate::count::count(plan.count_left(), "other keeps", "others keep"),
                        plan.old_name
                    )
                } else if plan.count_joined() > 0 {
                    format!(
                        "{} entities will be named {}.",
                        plan.entities.len() + plan.count_joined(),
                        plan.new_name
                    )
                } else {
                    "You can undo this rename and its link updates in one step.".into()
                }
            })
            .into(),
    );
    let rows = plan
        .references
        .iter()
        .map(|change| {
            let view = session.rename_reference_view(change, &plan.new_name);
            RenameRow {
                section: Default::default(),
                section_note: Default::default(),
                label: view.label.into(),
                change: view.change.into(),
                reason: view.explanation.into(),
                review: change.review,
                changed: change.changed,
                details: view.details.into(),
            }
        })
        .collect::<Vec<_>>();
    window.set_changes(ModelRc::new(VecModel::from(
        rows.iter()
            .filter(|row| row.changed)
            .cloned()
            .collect::<Vec<_>>(),
    )));
    window.set_attention(ModelRc::new(VecModel::from(
        rows.iter()
            .filter(|row| row.review && !row.changed)
            .cloned()
            .collect::<Vec<_>>(),
    )));
    window.set_other(ModelRc::new(VecModel::from(
        rows.iter()
            .zip(&plan.references)
            .filter(|(row, change)| {
                !row.changed && !row.review && (draft.show_details || change.reach != Reach::Same)
            })
            .map(|(row, _)| row.clone())
            .collect::<Vec<_>>(),
    )));
    let mut visible = Vec::new();
    if proposal {
        for (section, note, group) in [
            ("What will change", "", window.get_changes()),
            (
                "Needs your attention",
                "These fields will stay as they are. Check their effects before applying.",
                window.get_attention(),
            ),
            ("Other references · unchanged", "", window.get_other()),
        ] {
            for (index, mut row) in group.iter().enumerate() {
                if index == 0 {
                    row.section = section.into();
                    row.section_note = note.into();
                }
                visible.push(row);
            }
        }
    } else {
        visible = rows;
        if let Some(row) = visible.first_mut() {
            row.section = "References to this entity".into();
        }
    }
    window.set_references(ModelRc::new(VecModel::from(visible)));
}

fn clear_rows(window: &RenameWindow) {
    window.set_references(ModelRc::default());
    window.set_changes(ModelRc::default());
    window.set_attention(ModelRc::default());
    window.set_other(ModelRc::default());
}

fn with_rename<R>(
    window: &slint::Weak<RenameWindow>,
    access: &DocumentContinuation,
    body: impl FnOnce(&RenameWindow, &mut Session) -> R,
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

pub fn bind_with_access(window: &RenameWindow, access: &DocumentAccess) {
    let access = access.downgrade();
    window.on_fields_changed({
        let (window, access) = (window.as_weak(), access.clone());
        move || {
            with_rename(&window, &access, |window, session| {
                let (token, accepts) = (window.get_draft_token(), window.get_accept_review());
                let result = guard(window, session).and_then(|()| {
                    session.update_entity_rename(
                        Actor::User,
                        window.get_new_name().into(),
                        window.get_rename_group(),
                        Some(accepts),
                    )?;
                    session.set_rename_details(window.get_show_details())
                });
                refresh(window, session);
                if let Err(error) = result {
                    window.set_message(error.into());
                } else if accepts
                    && !window.get_accept_review()
                    && token == window.get_draft_token()
                {
                    window.set_message("The links just changed. Check the list again.".into());
                }
            });
        }
    });
    window.on_apply({
        let (window, access) = (window.as_weak(), access.clone());
        move || {
            with_rename(&window, &access, |window, session| {
                let result =
                    guard(window, session).and_then(|()| session.commit_entity_rename(Actor::User));
                refresh(window, session);
                match result {
                    Ok(_) => {
                        let _ = window.hide();
                    }
                    Err(error) => window.set_message(error.into()),
                }
            });
        }
    });
    window.on_cancel({
        let (window, access) = (window.as_weak(), access.clone());
        move || {
            let Some(origin) = window.upgrade() else {
                return;
            };
            with_rename(&window, &access, |window, session| {
                if guard(window, session).is_ok() {
                    session.cancel_entity_rename();
                }
            });
            let _ = origin.hide();
        }
    });
    window.window().on_close_requested({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                window.invoke_cancel();
            }
            slint::CloseRequestResponse::HideWindow
        }
    });
}
