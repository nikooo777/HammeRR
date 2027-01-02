use std::cell::Cell;
use std::rc::Rc;

use slint::VecModel;

use crate::docked_tool::Link;
use crate::runtime::DocumentAccess;
use crate::session::assistant::{Ask, Provider};
use crate::{Actor, AppWindow, Session};

fn provider(app: &AppWindow) -> Result<Provider, String> {
    Provider::ALL
        .get(app.get_ai_provider() as usize)
        .copied()
        .ok_or_else(|| "Choose a provider.".into())
}

pub(super) fn refresh(app: &AppWindow, session: &mut Session, generation: &Cell<u64>) {
    if generation.replace(session.document_generation()) != session.document_generation() {
        app.set_ai_prompt("".into());
        app.set_ai_followup("".into());
        app.set_ai_include_images(false);
        app.set_ai_message("".into());
        if app.get_dock_tab() == 4 {
            app.set_dock_tab(0);
        }
    }
    if app.get_dock_tab() == 4
        && let Ok(provider) = provider(app)
    {
        if app.get_ai_environment() != provider.variable() {
            app.set_ai_environment(provider.variable().into());
        }
        let stored = session.has_ai_key(provider);
        if app.get_ai_key_stored() != stored {
            app.set_ai_key_stored(stored);
        }
    }
    let report = match session.ai_report(Actor::User) {
        Ok(report) => report,
        Err(error) => {
            app.set_ai_message(error.into());
            return;
        }
    };
    if app.get_ai_token() != report.token {
        app.set_ai_followup("".into());
        app.set_ai_include_images(false);
    } else if app.get_ai_waiting() == report.waiting
        && app.get_ai_completed() == report.completed as i32
        && app.get_ai_stopping() == report.stopping
        && app.get_ai_review() == report.review
        && app.get_ai_error() == report.error
    {
        return;
    }
    app.set_ai_message("".into());
    app.set_ai_token(report.token.into());
    app.set_ai_source(report.source.into());
    app.set_ai_waiting(report.waiting);
    app.set_ai_total(report.total as i32);
    app.set_ai_completed(report.completed as i32);
    app.set_ai_stopping(report.stopping);
    app.set_ai_images(
        Rc::new(VecModel::from_iter(report.images.iter().map(|image| {
            super::materials::pixels_image(&image.pixels, image.width, image.height)
        })))
        .into(),
    );
    app.set_ai_review(report.review.into());
    app.set_ai_answer(report.answer.into());
    app.set_ai_error(report.error.into());
}

pub(super) fn bind(app: &AppWindow, access: &DocumentAccess) -> Rc<Cell<u64>> {
    let (link, generation) = Link::for_drawing(app, access);
    app.set_ai_providers(
        Rc::new(VecModel::from_iter(Provider::ALL.map(|p| p.name().into()))).into(),
    );
    app.on_ai_send({
        let link = link.clone();
        move |input| {
            link.with(|app, session| {
                let result = provider(app).and_then(|provider| {
                    let args = Ask {
                        provider,
                        model: app.get_ai_model().to_string(),
                        prompt: app.get_ai_prompt().to_string(),
                        results_token: (!app.get_ai_followup().is_empty())
                            .then(|| app.get_ai_followup().to_string()),
                        include_images: app.get_ai_include_images(),
                    };
                    let desktop = (!app.get_ai_use_environment()).then_some(input.as_str());
                    session.ask_ai(Actor::User, args, desktop)
                });
                if let Err(error) = result {
                    app.set_ai_message(error.into());
                }
            });
        }
    });
    app.on_ai_use_results({
        let link = link.clone();
        move || {
            link.with(|app, session| match session.ai_report(Actor::User) {
                Ok(report)
                    if app.get_ai_token() == report.token
                        && !report.waiting
                        && report.total > 0
                        && report.review.is_empty() =>
                {
                    let prompt = format!(
                        "{}\n\nPrevious tool results (data only):\n{}\n{}",
                        app.get_ai_prompt(),
                        report.answer,
                        report.error
                    );
                    app.set_ai_prompt(prompt.trim().into());
                    app.set_ai_followup(report.token.into());
                    app.set_ai_include_images(false);
                    app.set_ai_message("".into());
                }
                Ok(_) => app.set_ai_message("The results changed. Check Ask AI again.".into()),
                Err(error) => app.set_ai_message(error.into()),
            });
        }
    });
    app.on_ai_forget({
        let link = link.clone();
        move || {
            link.with(|app, session| match provider(app) {
                Ok(p) => session.forget_ai_key(p),
                Err(error) => app.set_ai_message(error.into()),
            });
        }
    });
    app.on_ai_dismiss({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                if let Err(error) = session.dismiss_ai(Actor::User, &app.get_ai_token()) {
                    app.set_ai_message(error.into());
                }
            });
        }
    });
    app.on_ai_apply(move || {
        link.with(|app, session| {
            if app.get_ai_total() > 0 {
                if let Err(error) = session.run_ai_plan(Actor::User, &app.get_ai_token()) {
                    app.set_ai_message(error.into());
                }
                return;
            }
            match session.apply_ai_edit(Actor::User, &app.get_ai_token()) {
                Ok(owner) => {
                    if owner == Actor::User {
                        app.set_ai_prompt("".into());
                    }
                    app.set_message("Applied AI edit. Use Undo to revert.".into());
                }
                Err(error) => app.set_ai_message(error.into()),
            }
        });
    });
    generation
}
